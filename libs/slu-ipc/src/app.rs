use std::{future::Future, time::Duration};
#[cfg(windows)]
use std::sync::Arc;

#[cfg(windows)]
use interprocess::os::windows::named_pipe::{
    DuplexPipeStream, PipeListenerOptions, pipe_mode::Bytes,
    tokio::DuplexPipeStream as AsyncDuplexPipeStream,
};
#[cfg(windows)]
use tokio::sync::mpsc;
#[cfg(windows)]
use windows::{
    Win32::System::{
        RemoteDesktop::{
            ProcessIdToSessionId, WTS_CONNECTSTATE_CLASS, WTS_CURRENT_SERVER_HANDLE, WTSActive,
            WTSConnectState, WTSDisconnected, WTSFreeMemory, WTSGetActiveConsoleSessionId,
            WTSQuerySessionInformationW,
        },
        Threading::GetCurrentProcessId,
    },
    core::PWSTR,
};

#[cfg(windows)]
use crate::common::{
    create_security_descriptor, read_from_ipc_stream, send_to_ipc_stream,
    send_to_ipc_stream_blocking, send_to_ipc_stream_blocking_with_timeout, write_to_ipc_stream,
};
use crate::{
    common::IPC,
    error::{Error, Result},
    messages::{AppMessage, IpcResponse},
};

/// Connection state of the OS session the process runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectState {
    /// A user is attached to the session, on the physical console or through Remote Desktop.
    Active,
    /// No user is attached: another session took the console (fast user switching) or the
    /// Remote Desktop client disconnected.
    Disconnected,
    /// Any other, transitional, state (connecting, resetting, etc.).
    Other,
}

pub struct AppIpc {
    _priv: (),
}

impl IPC for AppIpc {
    fn path() -> String {
        let session_id = current_session_id().unwrap_or(0);
        Self::path_with_session(session_id)
    }
}

impl AppIpc {
    /// Constructs the pipe/socket path for a specific session ID
    pub fn path_with_session(session_id: u32) -> String {
        #[cfg(windows)]
        {
            format!(r"\\.\pipe\nai-os-{}", session_id)
        }
        #[cfg(not(windows))]
        {
            format!("/tmp/nai-os-{}.sock", session_id)
        }
    }

    /// Starts the IPC listener on its own thread and runtime, fully independent from the caller's
    /// runtime, so connection probes (empty messages) are always answered even if the main
    /// runtime is saturated by blocking work. Real messages are handed to the caller's runtime,
    /// which must be the current one when this function is called.
    #[cfg(windows)]
    pub fn start<R, F>(cb: F) -> Result<()>
    where
        R: Future<Output = IpcResponse> + Send + Sync + 'static,
        F: Fn(AppMessage) -> R + Send + Sync + 'static,
    {
        let main_runtime = tokio::runtime::Handle::try_current()
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        let path = Self::path();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();

        std::thread::Builder::new()
            .name("AppIpc".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err.into()));
                        return;
                    }
                };

                runtime.block_on(async move {
                    // the listener has to be created inside the runtime that will drive it
                    let listener = create_security_descriptor().and_then(|sd| {
                        Ok(PipeListenerOptions::new()
                            .path(path)
                            .security_descriptor(Some(sd))
                            .create_tokio_duplex::<Bytes>()?)
                    });
                    let listener = match listener {
                        Ok(listener) => listener,
                        Err(err) => {
                            let _ = ready_tx.send(Err(err));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));

                    let callback = Arc::new(cb);
                    // Fire-and-forget notifications (such as tray updates from sluhk.dll inside
                    // explorer.exe) are acknowledged immediately and processed sequentially on a
                    // dedicated task so they never block the sender or reorder bursts.
                    let (notifications_tx, mut notifications_rx) =
                        mpsc::unbounded_channel::<AppMessage>();
                    let notif_callback = callback.clone();
                    main_runtime.spawn(async move {
                        while let Some(message) = notifications_rx.recv().await {
                            let _ = notif_callback(message).await;
                        }
                    });

                    while let Ok(stream) = listener.accept().await {
                        let callback = callback.clone();
                        let main_runtime = main_runtime.clone();
                        let notifications_tx = notifications_tx.clone();
                        tokio::spawn(async move {
                            if let Err(err) = Self::process_connection(
                                &stream,
                                callback,
                                &main_runtime,
                                &notifications_tx,
                            )
                            .await
                                && let Err(send_err) = Self::response_to_client(
                                    &stream,
                                    IpcResponse::Err(err.to_string()),
                                )
                                .await
                            {
                                log::error!(
                                    "Failed to send error response: {send_err} || Original error: {err}"
                                );
                            }
                        });
                    }
                    log::error!("AppIpc listener stopped accepting connections");
                });
            })?;

        ready_rx
            .recv()
            .map_err(|_| std::io::Error::other("AppIpc thread exited before being ready"))?
    }

    #[cfg(windows)]
    async fn process_connection<R, F>(
        stream: &AsyncDuplexPipeStream<Bytes>,
        cb: Arc<F>,
        main_runtime: &tokio::runtime::Handle,
        notifications_tx: &mpsc::UnboundedSender<AppMessage>,
    ) -> Result<()>
    where
        R: Future<Output = IpcResponse> + Send + Sync + 'static,
        F: Fn(AppMessage) -> R + Send + Sync + 'static,
    {
        let data = read_from_ipc_stream(stream).await?;
        if data.is_empty() {
            return Self::response_to_client(stream, IpcResponse::Success).await;
        }

        let message = AppMessage::from_bytes(&data)?;
        log::trace!("IPC command received: {message:?}");

        if message.is_notification() {
            Self::response_to_client(stream, IpcResponse::Success).await?;
            let _ = notifications_tx.send(message);
            return Ok(());
        }

        // the handler runs on the main runtime, this one must never block on it
        let response = main_runtime
            .spawn(async move { cb(message).await })
            .await
            .unwrap_or_else(|err| IpcResponse::Err(format!("IPC handler failed: {err}")));
        Self::response_to_client(stream, response).await?;
        Ok(())
    }

    #[cfg(windows)]
    async fn response_to_client(
        stream: &AsyncDuplexPipeStream<Bytes>,
        res: IpcResponse,
    ) -> Result<()> {
        write_to_ipc_stream(stream, &res.to_bytes()?).await
    }

    /// Sends a message to the current session asynchronously
    pub async fn send(message: AppMessage) -> Result<()> {
        #[cfg(windows)]
        {
            let stream = AsyncDuplexPipeStream::connect_by_path(Self::path()).await?;
            send_to_ipc_stream(&stream, &message.to_bytes()?)
                .await?
                .ok()
        }
        #[cfg(not(windows))]
        {
            Self::send_sync(&message)
        }
    }

    /// Sends a message and returns the data payload of the response, when present.
    pub async fn send_for_payload(message: AppMessage) -> Result<Option<String>> {
        #[cfg(windows)]
        {
            let stream = AsyncDuplexPipeStream::connect_by_path(Self::path()).await?;
            match send_to_ipc_stream(&stream, &message.to_bytes()?).await? {
                IpcResponse::Success => Ok(None),
                IpcResponse::Data(data) => Ok(Some(data)),
                IpcResponse::Err(err) => Err(Error::IpcResponse(err)),
            }
        }
        #[cfg(not(windows))]
        {
            Self::send_sync_for_payload(&message, crate::common::IPC_TIMEOUT)
        }
    }

    /// Sends a message to the current session synchronously
    pub fn send_sync(message: &AppMessage) -> Result<()> {
        #[cfg(windows)]
        {
            let stream = DuplexPipeStream::connect_by_path(Self::path())?;
            let data = message.to_bytes()?;
            send_to_ipc_stream_blocking(&stream, &data)?;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Self::send_sync_with_timeout(message, crate::common::IPC_TIMEOUT)
        }
    }

    /// Sends a message to the current session synchronously with an explicit I/O timeout
    pub fn send_sync_with_timeout(message: &AppMessage, timeout: Duration) -> Result<()> {
        #[cfg(windows)]
        {
            let stream = DuplexPipeStream::connect_by_path(Self::path())?;
            let data = message.to_bytes()?;
            send_to_ipc_stream_blocking_with_timeout(&stream, &data, timeout)?;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = Self::send_sync_for_payload(message, timeout)?;
            Ok(())
        }
    }

    /// Sends a message synchronously and returns the response payload, when present.
    ///
    /// Uses `CancelSynchronousIo` after `timeout` so a hung or unresponsive app
    /// can never block the caller (e.g. the service watchdog polling health).
    pub fn send_sync_for_payload(
        message: &AppMessage,
        timeout: Duration,
    ) -> Result<Option<String>> {
        #[cfg(windows)]
        {
            let stream = DuplexPipeStream::connect_by_path(Self::path())?;
            let data = message.to_bytes()?;
            match send_to_ipc_stream_blocking_with_timeout(&stream, &data, timeout)? {
                IpcResponse::Success => Ok(None),
                IpcResponse::Data(data) => Ok(Some(data)),
                IpcResponse::Err(err) => Err(Error::IpcResponse(err)),
            }
        }
        #[cfg(all(not(windows), unix))]
        {
            use std::io::{BufRead, Write};
            use std::os::unix::net::UnixStream;
            let mut stream = UnixStream::connect(Self::path())?;
            let _ = stream.set_read_timeout(Some(timeout));
            let _ = stream.set_write_timeout(Some(timeout));
            stream.write_all(&message.to_bytes()?)?;
            stream.write_all(&[crate::common::END_OF_TRANSMISSION_BLOCK])?;
            stream.flush()?;
            let mut reader = std::io::BufReader::new(stream);
            let mut response = Vec::new();
            reader.read_until(crate::common::END_OF_TRANSMISSION_BLOCK, &mut response)?;
            response.pop();
            match IpcResponse::from_bytes(&response)? {
                IpcResponse::Success => Ok(None),
                IpcResponse::Data(data) => Ok(Some(data)),
                IpcResponse::Err(err) => Err(Error::IpcResponse(err)),
            }
        }
        #[cfg(all(not(windows), not(unix)))]
        {
            let _ = (message, timeout);
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "IPC unsupported").into())
        }
    }

    #[cfg(not(windows))]
    pub fn start<R, F>(_cb: F) -> Result<()>
    where
        R: Future<Output = IpcResponse> + Send + Sync + 'static,
        F: Fn(AppMessage) -> R + Send + Sync + 'static,
    {
        #[cfg(unix)]
        {
            use std::io::{BufRead, Write};
            use std::os::unix::net::UnixListener;
            let path = Self::path();
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path)?;
            let runtime = tokio::runtime::Handle::try_current()
                .map_err(|err| std::io::Error::other(err.to_string()))?;
            let callback = std::sync::Arc::new(_cb);
            std::thread::Builder::new()
                .name("AppIpcUnix".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let cb = std::sync::Arc::clone(&callback);
                        let rt = runtime.clone();
                        let _ = std::thread::Builder::new().spawn(move || {
                            let mut reader = std::io::BufReader::new(&stream);
                            let mut req = Vec::new();
                            if reader
                                .read_until(crate::common::END_OF_TRANSMISSION_BLOCK, &mut req)
                                .is_err()
                            {
                                return;
                            }
                            req.pop();
                            let resp = if req.is_empty() {
                                IpcResponse::Success
                            } else if let Ok(msg) = AppMessage::from_bytes(&req) {
                                rt.block_on(cb(msg))
                            } else {
                                IpcResponse::Err("Invalid AppMessage".into())
                            };
                            if let Ok(bytes) = resp.to_bytes() {
                                let mut writer = std::io::BufWriter::new(&stream);
                                let _ = writer.write_all(&bytes);
                                let _ = writer.write_all(&[crate::common::END_OF_TRANSMISSION_BLOCK]);
                                let _ = writer.flush();
                            }
                        });
                    }
                })?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "IPC unsupported").into())
        }
    }
}

/// Gets the current session ID of the process
pub fn current_session_id() -> Result<u32> {
    #[cfg(windows)]
    {
        let process_id = std::process::id();
        let mut session_id = 0;
        unsafe { ProcessIdToSessionId(process_id, &mut session_id)? };
        Ok(session_id)
    }
    #[cfg(not(windows))]
    {
        Ok(0)
    }
}

/// Gets the current interactive console session, if any
pub fn current_interactive_session_id() -> Option<u32> {
    #[cfg(windows)]
    {
        let session_id = unsafe { WTSGetActiveConsoleSessionId() };
        if session_id == u32::MAX {
            None
        } else {
            Some(session_id)
        }
    }
    #[cfg(not(windows))]
    {
        Some(0)
    }
}

/// Connection state of the OS session this process runs in. Unlike
/// `WTSGetActiveConsoleSessionId`, this also reports the session as active
/// while it is used through Remote Desktop.
pub fn current_session_connect_state() -> Result<ConnectState> {
    #[cfg(windows)]
    unsafe {
        let mut session_id = 0;
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id)?;

        let mut buffer = PWSTR::null();
        let mut bytes = 0;
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            session_id,
            WTSConnectState,
            &mut buffer,
            &mut bytes,
        )?;

        let state = if buffer.is_null() || (bytes as usize) < size_of::<WTS_CONNECTSTATE_CLASS>() {
            None
        } else {
            Some(buffer.0.cast::<WTS_CONNECTSTATE_CLASS>().read_unaligned())
        };
        if !buffer.is_null() {
            WTSFreeMemory(buffer.0.cast());
        }

        let state = state.ok_or_else(|| std::io::Error::other("Invalid WTSConnectState buffer"))?;
        Ok(if state == WTSActive {
            ConnectState::Active
        } else if state == WTSDisconnected {
            ConnectState::Disconnected
        } else {
            ConnectState::Other
        })
    }
    #[cfg(not(windows))]
    {
        Ok(ConnectState::Active)
    }
}

/// Whether the session is interactive, given its connection state (`None` if it
/// couldn't be read), whether it is attached to the physical console, and
/// whether it is locked.
///
/// The session's own connection state is the source of truth, as it is active
/// both on the physical console and inside a Remote Desktop connection.
pub fn resolve_interactive(
    connect_state: Option<ConnectState>,
    is_console_session: bool,
    locked: bool,
) -> bool {
    if locked {
        return false;
    }
    match connect_state {
        Some(state) => state == ConnectState::Active,
        None => is_console_session,
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectState, resolve_interactive};

    #[test]
    fn local_console_session_is_interactive() {
        assert!(resolve_interactive(Some(ConnectState::Active), true, false));
    }

    #[test]
    fn remote_desktop_session_is_interactive() {
        assert!(resolve_interactive(
            Some(ConnectState::Active),
            false,
            false
        ));
    }

    #[test]
    fn locked_session_is_not_interactive() {
        assert!(!resolve_interactive(Some(ConnectState::Active), true, true));
        assert!(!resolve_interactive(
            Some(ConnectState::Active),
            false,
            true
        ));
        assert!(!resolve_interactive(None, true, true));
    }

    #[test]
    fn disconnected_session_is_not_interactive() {
        assert!(!resolve_interactive(
            Some(ConnectState::Disconnected),
            false,
            false
        ));
    }

    #[test]
    fn transitional_session_is_not_interactive() {
        assert!(!resolve_interactive(
            Some(ConnectState::Other),
            false,
            false
        ));
    }

    #[test]
    fn unknown_state_falls_back_to_the_console_session() {
        assert!(resolve_interactive(None, true, false));
        assert!(!resolve_interactive(None, false, false));
    }
}
