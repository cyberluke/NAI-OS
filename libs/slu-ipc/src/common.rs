use std::{io::Write, time::Duration};
#[cfg(windows)]
use std::{ffi::c_void, io::BufRead, sync::mpsc};

#[cfg(windows)]
use interprocess::os::windows::{
    named_pipe::{
        DuplexPipeStream, pipe_mode::Bytes, tokio::DuplexPipeStream as AsyncDuplexPipeStream,
    },
    security_descriptor::{AsSecurityDescriptorMutExt, SecurityDescriptor},
};
#[cfg(windows)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};
#[cfg(windows)]
use widestring::U16CString;
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, LookupAccountNameW, PSID,
            SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        System::{
            IO::CancelSynchronousIo,
            RemoteDesktop::{
                WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSDomainName, WTSFreeMemory,
                WTSQuerySessionInformationW, WTSUserName,
            },
            Threading::{
                GetCurrentProcess, GetCurrentThreadId, OpenProcessToken, OpenThread,
                THREAD_TERMINATE,
            },
        },
    },
    core::{HSTRING, PWSTR},
};

use crate::{error::Result, messages::IpcResponse};

/// https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-control
#[cfg(windows)]
pub static SE_DACL_PROTECTED: u16 = 4096u16;

/// End of transmission block marker for IPC messages
pub const END_OF_TRANSMISSION_BLOCK: u8 = 0x17;

/// Timeout for IPC operations. Long-lived commands (agentic reconcile with
/// its strategy ladder, functional MCP probes) legitimately run for minutes,
/// so a 30-second cap would make every heavy operation fail over the pipe.
pub const IPC_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Short timeout for synchronous health probes so a stalled pipe never wedges
/// the watchdog for the full `IPC_TIMEOUT`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum number of retries for failed IPC operations
pub const MAX_RETRIES: u32 = 3;

/// IPC trait for common connection operations
pub trait IPC {
    fn path() -> String;

    #[allow(async_fn_in_trait)]
    async fn server_process_id() -> Result<u32> {
        #[cfg(windows)]
        {
            let stream = AsyncDuplexPipeStream::connect_by_path(Self::path()).await?;
            let pid = stream.server_process_id()?;
            write_to_ipc_stream(&stream, &[]).await?;
            Ok(pid)
        }
        #[cfg(all(not(windows), unix))]
        {
            use std::os::unix::net::UnixStream;
            let mut stream = UnixStream::connect(Self::path())?;
            let _ = stream.write_all(&[END_OF_TRANSMISSION_BLOCK]);
            let _ = stream.flush();
            Ok(0)
        }
        #[cfg(all(not(windows), not(unix)))]
        {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "IPC unsupported").into())
        }
    }

    fn can_stablish_connection() -> bool {
        #[cfg(windows)]
        {
            let Ok(stream) = DuplexPipeStream::<Bytes>::connect_by_path(Self::path()) else {
                return false;
            };
            send_to_ipc_stream_blocking_with_timeout(&stream, &[], PROBE_TIMEOUT)
                .and_then(|res| res.ok())
                .is_ok()
        }
        #[cfg(all(not(windows), unix))]
        {
            use std::os::unix::net::UnixStream;
            let Ok(mut stream) = UnixStream::connect(Self::path()) else {
                return false;
            };
            let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
            let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
            stream.write_all(&[END_OF_TRANSMISSION_BLOCK]).is_ok() && stream.flush().is_ok()
        }
        #[cfg(all(not(windows), not(unix)))]
        {
            false
        }
    }
}

/// Prevents `interprocess`'s `PipeStream::drop` from handing a partially-flushed
/// pipe handle to its detached `"linger pool (persist.)"` background thread.
///
/// Inside `explorer.exe` (`sluhk.dll`), a detached linger thread can outlive DLL
/// unload (`FreeLibrary`) on app restart/update and crash `explorer.exe` with
/// `0xc0000005`. Guarding blocking pipe exchanges with `SkipLingerOnDrop`
/// guarantees `assume_flushed()` runs on normal return, error, timeout, or unwind.
#[cfg(windows)]
struct SkipLingerOnDrop<'a>(&'a DuplexPipeStream<Bytes>);

#[cfg(windows)]
impl Drop for SkipLingerOnDrop<'_> {
    fn drop(&mut self) {
        self.0.assume_flushed();
    }
}

#[cfg(windows)]
struct OwnedHandle(HANDLE);

#[cfg(windows)]
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Creates a security descriptor for IPC pipes that grants full access only to
/// `NT AUTHORITY\SYSTEM`, `BUILTIN\Administrators`, and the session user
/// (preserving `nai-os-service.exe` <-> `NAI-OS.exe` <-> `sluhk.dll` IPC across
/// standard, elevated, and LocalSystem contexts while blocking other OS users).
#[cfg(windows)]
pub fn create_security_descriptor() -> Result<SecurityDescriptor> {
    let user_sid = session_user_sid().or_else(|err| {
        log::warn!("Failed to query session user SID, falling back to process user SID: {err}");
        process_user_sid()
    })?;
    let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user_sid})");
    let wide = U16CString::from_str(&sddl).map_err(|e| std::io::Error::other(e.to_string()))?;
    let mut sd = SecurityDescriptor::deserialize(&wide)?;
    sd.set_control(SE_DACL_PROTECTED, SE_DACL_PROTECTED)?;
    Ok(sd)
}

#[cfg(windows)]
fn session_user_sid() -> Result<String> {
    let user = query_session_string(WTSUserName)?;
    if user.is_empty() {
        return Err(std::io::Error::other("Empty WTSUserName for current session").into());
    }
    let domain = query_session_string(WTSDomainName)?;
    let account = if domain.is_empty() {
        user
    } else {
        format!(r"{domain}\{user}")
    };
    account_name_to_sid_string(&account)
}

#[cfg(windows)]
fn query_session_string(info_class: windows::Win32::System::RemoteDesktop::WTS_INFO_CLASS) -> Result<String> {
    unsafe {
        let mut buffer = PWSTR::null();
        let mut bytes = 0u32;
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            info_class,
            &mut buffer,
            &mut bytes,
        )?;
        let result = if buffer.is_null() {
            String::new()
        } else {
            let s = buffer.to_string().unwrap_or_default();
            WTSFreeMemory(buffer.0.cast());
            s
        };
        Ok(result)
    }
}

#[cfg(windows)]
fn account_name_to_sid_string(account: &str) -> Result<String> {
    unsafe {
        let account_w = HSTRING::from(account);
        let mut sid_len = 0u32;
        let mut domain_len = 0u32;
        let mut sid_use = SID_NAME_USE::default();
        let _ = LookupAccountNameW(
            None,
            &account_w,
            None,
            &mut sid_len,
            None,
            &mut domain_len,
            &mut sid_use,
        );
        if sid_len == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut sid_buf = vec![0u8; sid_len as usize];
        let mut domain_buf = vec![0u16; domain_len.max(1) as usize];
        LookupAccountNameW(
            None,
            &account_w,
            Some(PSID(sid_buf.as_mut_ptr().cast())),
            &mut sid_len,
            Some(PWSTR(domain_buf.as_mut_ptr())),
            &mut domain_len,
            &mut sid_use,
        )?;
        sid_to_string(PSID(sid_buf.as_mut_ptr().cast()))
    }
}

#[cfg(windows)]
fn process_user_sid() -> Result<String> {
    unsafe {
        let mut token_raw = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token_raw)?;
        let token = OwnedHandle(token_raw);

        let mut needed = 0u32;
        let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut buf = vec![0u8; needed as usize];
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )?;
        let token_user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        sid_to_string(token_user.User.Sid)
    }
}

#[cfg(windows)]
unsafe fn sid_to_string(sid: PSID) -> Result<String> {
    unsafe {
        let mut sid_str = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut sid_str)?;
        if sid_str.is_null() {
            return Err(std::io::Error::other("ConvertSidToStringSidW returned null").into());
        }
        let result = sid_str
            .to_string()
            .map_err(|e| std::io::Error::other(e.to_string()));
        let _ = LocalFree(Some(HLOCAL(sid_str.0.cast::<c_void>())));
        Ok(result?)
    }
}

/// Reads data from an async IPC stream with timeout
#[cfg(windows)]
pub async fn read_from_ipc_stream(stream: &AsyncDuplexPipeStream<Bytes>) -> Result<Vec<u8>> {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();

    tokio::time::timeout(IPC_TIMEOUT, async {
        reader.read_until(END_OF_TRANSMISSION_BLOCK, &mut buf).await
    })
    .await
    .map_err(|_| crate::error::Error::Timeout("Failed to read from IPC stream".to_string()))??;

    buf.pop();
    Ok(buf)
}

/// Writes data to an async IPC stream with timeout
#[cfg(windows)]
pub async fn write_to_ipc_stream(stream: &AsyncDuplexPipeStream<Bytes>, buf: &[u8]) -> Result<()> {
    let mut writter = BufWriter::new(stream);

    tokio::time::timeout(IPC_TIMEOUT, async {
        writter.write_all(buf).await?;
        writter.write_all(&[END_OF_TRANSMISSION_BLOCK]).await?;
        writter.flush().await?;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| crate::error::Error::Timeout("Failed to write to IPC stream".to_string()))??;

    Ok(())
}

/// Sends data and receives response from an async IPC stream
#[cfg(windows)]
pub async fn send_to_ipc_stream(
    stream: &AsyncDuplexPipeStream<Bytes>,
    buf: &[u8],
) -> Result<IpcResponse> {
    write_to_ipc_stream(stream, buf).await?;
    let buf = read_from_ipc_stream(stream).await?;
    IpcResponse::from_bytes(&buf)
}

/// Blocking version to send data and receive a response, bounded by `IPC_TIMEOUT`.
#[cfg(windows)]
pub fn send_to_ipc_stream_blocking(
    stream: &DuplexPipeStream<Bytes>,
    buf: &[u8],
) -> Result<IpcResponse> {
    send_to_ipc_stream_blocking_with_timeout(stream, buf, IPC_TIMEOUT)
}

/// Blocking IPC exchange with an explicit `CancelSynchronousIo` watchdog timeout
/// and `SkipLingerOnDrop` to guarantee the pipe never enters `interprocess`'s
/// detached linger pool on error, early server disconnect, or timeout.
#[cfg(windows)]
pub fn send_to_ipc_stream_blocking_with_timeout(
    stream: &DuplexPipeStream<Bytes>,
    buf: &[u8],
    timeout: Duration,
) -> Result<IpcResponse> {
    let _skip_linger = SkipLingerOnDrop(stream);
    let tid = unsafe { GetCurrentThreadId() };
    let thread_handle = unsafe { OpenThread(THREAD_TERMINATE, false, tid) }.ok();
    let (done_tx, done_rx) = mpsc::channel::<()>();

    let watchdog = thread_handle.map(|handle| {
        let handle_raw = handle.0 as usize;
        std::thread::spawn(move || {
            let owned = OwnedHandle(HANDLE(handle_raw as *mut c_void));
            if matches!(done_rx.recv_timeout(timeout), Err(mpsc::RecvTimeoutError::Timeout)) {
                unsafe {
                    let _ = CancelSynchronousIo(owned.0);
                }
            }
        })
    });

    let result = (|| -> Result<IpcResponse> {
        let mut writter = std::io::BufWriter::new(stream);
        writter.write_all(buf)?;
        writter.write_all(&[END_OF_TRANSMISSION_BLOCK])?;
        writter.flush()?;

        let mut reader = std::io::BufReader::new(stream);
        let mut response = Vec::new();
        reader.read_until(END_OF_TRANSMISSION_BLOCK, &mut response)?;
        if response.pop() != Some(END_OF_TRANSMISSION_BLOCK) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "IPC stream closed before end-of-transmission marker",
            )
            .into());
        }
        IpcResponse::from_bytes(&response)
    })();

    let _ = done_tx.send(());
    if let Some(watchdog) = watchdog {
        let _ = watchdog.join();
    }

    result
}

/// Sends data with retry logic and exponential backoff
pub async fn send_with_retry<F, Fut>(send_fn: F) -> Result<()>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<IpcResponse>>,
{
    let mut last_error = None;

    for attempt in 0..MAX_RETRIES {
        match send_fn().await {
            Ok(response) => return response.ok(),
            Err(err) => {
                last_error = Some(err);

                if attempt < MAX_RETRIES - 1 {
                    // Exponential backoff: 100ms, 200ms, 400ms
                    let delay = Duration::from_millis(100 * 2u64.pow(attempt));
                    log::debug!(
                        "IPC send failed (attempt {}/{}), retrying in {}ms",
                        attempt + 1,
                        MAX_RETRIES,
                        delay.as_millis()
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        crate::error::Error::Timeout("Unknown error during IPC send".to_string())
    }))
}

#[cfg(all(test, windows))]
mod tests {
    use interprocess::os::windows::named_pipe::PipeListenerOptions;

    use super::*;

    #[test]
    fn creates_security_descriptor() {
        let sd = create_security_descriptor().expect("security descriptor should build");
        drop(sd);
    }

    #[test]
    fn blocking_send_completes_and_drops_without_linger_on_reply_and_disconnect() {
        let pipe_name = format!(r"\\.\pipe\nai-os-test-linger-{}", std::process::id());
        let sd = create_security_descriptor().unwrap();
        let listener = PipeListenerOptions::new()
            .path(pipe_name.clone())
            .security_descriptor(Some(sd))
            .create_duplex::<Bytes>()
            .unwrap();

        let server = std::thread::spawn(move || {
            // 1. Normal round-trip reply
            {
                let conn = listener.accept().unwrap();
                let mut reader = std::io::BufReader::new(&conn);
                let mut req = Vec::new();
                reader.read_until(END_OF_TRANSMISSION_BLOCK, &mut req).unwrap();
                let mut writer = std::io::BufWriter::new(&conn);
                writer
                    .write_all(&IpcResponse::Success.to_bytes().unwrap())
                    .unwrap();
                writer.write_all(&[END_OF_TRANSMISSION_BLOCK]).unwrap();
                writer.flush().unwrap();
            }

            // 2. Early server disconnect without reply
            let conn = listener.accept().unwrap();
            drop(conn);
        });

        let stream1 = DuplexPipeStream::<Bytes>::connect_by_path(pipe_name.as_str()).unwrap();
        let res1 = send_to_ipc_stream_blocking_with_timeout(&stream1, b"ping", Duration::from_secs(2))
            .unwrap();
        assert!(matches!(res1, IpcResponse::Success));
        drop(stream1);

        let stream2 = DuplexPipeStream::<Bytes>::connect_by_path(pipe_name.as_str()).unwrap();
        let res2 = send_to_ipc_stream_blocking_with_timeout(&stream2, b"ping", Duration::from_secs(2));
        assert!(res2.is_err());
        drop(stream2);

        server.join().unwrap();
    }
}
