use std::future::Future;
#[cfg(windows)]
use std::sync::Arc;

#[cfg(windows)]
use interprocess::os::windows::named_pipe::{
    DuplexPipeStream, PipeListenerOptions, pipe_mode::Bytes,
    tokio::DuplexPipeStream as AsyncDuplexPipeStream,
};

use crate::{
    app::current_session_id,
    common::IPC,
    error::Result,
    messages::{IpcResponse, SvcAction, SvcMessage},
};
#[cfg(windows)]
use crate::common::{
    create_security_descriptor, read_from_ipc_stream, send_to_ipc_stream,
    send_to_ipc_stream_blocking, send_with_retry, write_to_ipc_stream,
};

pub struct ServiceIpc {
    _priv: (),
}

impl IPC for ServiceIpc {
    fn path() -> String {
        let session_id = current_session_id().unwrap_or(0);
        Self::path_with_session(session_id)
    }
}

impl ServiceIpc {
    /// Constructs the pipe/socket path for a specific session ID
    pub fn path_with_session(session_id: u32) -> String {
        #[cfg(windows)]
        {
            format!(r"\\.\pipe\nai-os-service-{}", session_id)
        }
        #[cfg(not(windows))]
        {
            format!("/tmp/nai-os-service-{}.sock", session_id)
        }
    }
}

#[cfg(windows)]
impl ServiceIpc {
    pub fn start<R, F>(cb: F) -> Result<()>
    where
        R: Future<Output = IpcResponse> + Send + Sync,
        F: Fn(SvcAction) -> R + Send + Sync + 'static,
    {
        let sd = create_security_descriptor()?;

        let listener = PipeListenerOptions::new()
            .path(Self::path())
            .security_descriptor(Some(sd))
            .create_tokio_duplex::<Bytes>()?;

        tokio::spawn(async move {
            let callback = Arc::new(cb);
            while let Ok(stream) = listener.accept().await {
                let callback = callback.clone();
                tokio::spawn(async move {
                    if let Err(err) = Self::process_connection(&stream, callback).await
                        && let Err(send_err) =
                            Self::response_to_client(&stream, IpcResponse::Err(err.to_string()))
                                .await
                    {
                        log::error!(
                            "Failed to send error response: {send_err} || Original error: {err}"
                        );
                    }
                });
            }
        });
        Ok(())
    }

    async fn process_connection<F, R>(
        stream: &AsyncDuplexPipeStream<Bytes>,
        cb: Arc<F>,
    ) -> Result<()>
    where
        R: Future<Output = IpcResponse> + Send + Sync,
        F: Fn(SvcAction) -> R + Send + Sync + 'static,
    {
        let data = read_from_ipc_stream(stream).await?;
        if data.is_empty() {
            return Self::response_to_client(stream, IpcResponse::Success).await;
        }

        let message = SvcMessage::from_bytes(&data)?;
        if !message.is_signature_valid() {
            Self::response_to_client(
                stream,
                IpcResponse::Err("Unauthorized connection".to_owned()),
            )
            .await?;
            return Ok(());
        }

        log::trace!("IPC command received: {:?}", message.action);
        Self::response_to_client(stream, cb(message.action).await).await?;
        Ok(())
    }

    async fn response_to_client(
        stream: &AsyncDuplexPipeStream<Bytes>,
        res: IpcResponse,
    ) -> Result<()> {
        write_to_ipc_stream(stream, &res.to_bytes()?).await
    }

    pub async fn send(message: SvcAction) -> Result<()> {
        let data = SvcMessage {
            token: SvcMessage::signature().to_string(),
            action: message,
        }
        .to_bytes()?;

        send_with_retry(|| Self::try_send(&data)).await
    }

    pub fn send_blocking(message: SvcAction) -> Result<IpcResponse> {
        let data = SvcMessage {
            token: SvcMessage::signature().to_string(),
            action: message,
        }
        .to_bytes()?;

        let stream = DuplexPipeStream::connect_by_path(Self::path())?;
        send_to_ipc_stream_blocking(&stream, &data)
    }

    async fn try_send(data: &[u8]) -> Result<IpcResponse> {
        let stream = AsyncDuplexPipeStream::connect_by_path(Self::path()).await?;
        send_to_ipc_stream(&stream, data).await
    }
}

#[cfg(not(windows))]
impl ServiceIpc {
    pub fn start<R, F>(_cb: F) -> Result<()>
    where
        R: Future<Output = IpcResponse> + Send + Sync,
        F: Fn(SvcAction) -> R + Send + Sync + 'static,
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
                .name("ServiceIpcUnix".into())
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
                            } else if let Ok(msg) = SvcMessage::from_bytes(&req) {
                                if !msg.is_signature_valid() {
                                    IpcResponse::Err("Unauthorized connection".to_owned())
                                } else {
                                    rt.block_on(cb(msg.action))
                                }
                            } else {
                                IpcResponse::Err("Invalid SvcMessage".into())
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

    pub async fn send(message: SvcAction) -> Result<()> {
        Self::send_blocking(message)?.ok()
    }

    pub fn send_blocking(message: SvcAction) -> Result<IpcResponse> {
        #[cfg(unix)]
        {
            use std::io::{BufRead, Write};
            use std::os::unix::net::UnixStream;
            let data = SvcMessage {
                token: SvcMessage::signature().to_string(),
                action: message,
            }
            .to_bytes()?;
            let mut stream = UnixStream::connect(Self::path())?;
            let _ = stream.set_read_timeout(Some(crate::common::IPC_TIMEOUT));
            let _ = stream.set_write_timeout(Some(crate::common::IPC_TIMEOUT));
            stream.write_all(&data)?;
            stream.write_all(&[crate::common::END_OF_TRANSMISSION_BLOCK])?;
            stream.flush()?;
            let mut reader = std::io::BufReader::new(stream);
            let mut resp = Vec::new();
            reader.read_until(crate::common::END_OF_TRANSMISSION_BLOCK, &mut resp)?;
            resp.pop();
            IpcResponse::from_bytes(&resp)
        }
        #[cfg(not(unix))]
        {
            let _ = message;
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "IPC unsupported").into())
        }
    }
}
