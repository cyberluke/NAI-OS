//! Typed process-execution contract (P0 architecture gate).
//!
//! NAI OS must never create an unwanted terminal window, and no event may
//! trigger unbounded work — hidden or not. Every subprocess intent maps to
//! exactly one adapter; business logic must not call `Command::new` directly.
//!
//! | Intent                  | Implementation                                     |
//! |-------------------------|----------------------------------------------------|
//! | `NativeQuery`           | Win32 / WinRT / COM API — **no subprocess at all** |
//! | `GuiApplication`        | `ShellExecuteExW` (visible target window, no console flags) |
//! | `ManagedWorker`         | headless console child, `CREATE_NO_WINDOW`, deadline, no inherited handles |
//!
//! Enforced by convention: `NativeQuery` has no adapter here on purpose, and a
//! CI architecture gate should reject direct `Command::new` outside this file.

use std::io;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// `CREATE_NO_WINDOW` — the child console gets no window (Windows 11 would
/// otherwise host it in a new Windows Terminal window).
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// `CREATE_NEW_PROCESS_GROUP` — isolate the child's process group so Ctrl+C
/// and job signals do not leak to the GUI host's group.
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Windows Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
///
/// Owns a process tree: everything assigned to the job is terminated when the
/// job handle is closed or [`JobObject::terminate`] is called. Use it for every
/// managed worker so a stuck or cancelled child can never leak descendants
/// (package managers, probes, media helpers).
///
/// `HANDLE` is `Copy`, so the raw handle may be handed to watchdog threads
/// without double-close; the wrapper itself must be dropped exactly once.
#[cfg(windows)]
pub struct JobObject(windows::Win32::Foundation::HANDLE);

// The wrapper owns a kernel job handle that is safe to share across threads:
// all mutation (`assign`/`terminate`) and the handle's lifecycle are serialized
// by the enclosing `Mutex` in the caller (the same pattern used for the
// literal `HANDLE`-wrapped `Window`/`Monitor` wrappers in this codebase).
#[cfg(windows)]
unsafe impl Send for JobObject {}
#[cfg(windows)]
unsafe impl Sync for JobObject {}

#[cfg(windows)]
impl JobObject {
    /// Create a kill-on-close job object.
    pub fn create() -> Option<JobObject> {
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            if job == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = Default::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                core::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .ok()?;
            Some(JobObject(job))
        }
    }

    /// Assign an already-spawned child process to this job. Everything the
    /// child spawns inherits the job (job membership is inherited by default).
    pub fn assign(&self, child: &mut std::process::Child) {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::JobObjects::AssignProcessToJobObject;
        let handle = windows::Win32::Foundation::HANDLE(child.as_raw_handle());
        unsafe {
            let _ = AssignProcessToJobObject(self.0, handle);
        }
    }

    /// Terminate the whole owned process tree.
    pub fn terminate(&self) {
        use windows::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            let _ = TerminateJobObject(self.0, 1);
        }
    }

    /// Raw handle for watchdog threads (no ownership transfer).
    pub fn raw(&self) -> windows::Win32::Foundation::HANDLE {
        self.0
    }
}

#[cfg(windows)]
impl Drop for JobObject {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The exact creation flags applied to every managed worker (no terminal
/// window, isolated process group). Exposed so tests can assert the contract
/// without touching `Command` internals (there is no stable getter).
#[cfg(windows)]
pub fn managed_worker_flags() -> u32 {
    CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
}

/// Apply the headless policy to a managed worker: no terminal window, no
/// inherited stdin.
fn as_managed_worker(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(managed_worker_flags());
    cmd
}

/// Run a managed worker to completion with captured output, bounded by
/// `timeout`. The child is killed if it exceeds the deadline. Never opens a
/// console window. Returns `Ok(Some(output))` on success, `Ok(None)` when the
/// child was killed by the deadline, `Err` when it could not be spawned.
///
/// Output is read with a hard byte bound per stream (`MAX_OUTPUT_BYTES`), so a
/// chatty helper can never grow memory without limit.
///
/// **Process-tree containment is built in**: the child is assigned to a
/// kill-on-close Job Object, so descendants are reaped when the worker exits
/// (normal, timeout, or error). No caller needs to manage tree cleanup.
///
/// `NativeQuery` intents must use a native API instead of this.
pub fn run_managed_worker(
    program: impl Into<String>,
    args: &[&str],
    timeout: Duration,
) -> Result<Option<Output>, io::Error> {
    const MAX_OUTPUT_BYTES: u64 = 512 * 1024; // per stream
    let mut cmd = Command::new(program.into());
    cmd.args(args);
    as_managed_worker(&mut cmd);
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // Own the whole descendant tree: kill-on-close reaps everything the child
    // spawned when this function returns (any path), and `terminate` on
    // deadline kills the tree — not just the direct child.
    let job = JobObject::create();
    if let Some(job) = &job {
        job.assign(&mut child);
    }
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = io::Read::take(&mut out, MAX_OUTPUT_BYTES).read_to_end(&mut stdout);
                }
                if let Some(mut err) = child.stderr.take() {
                    let _ = io::Read::take(&mut err, MAX_OUTPUT_BYTES).read_to_end(&mut stderr);
                }
                let status = child.wait()?;
                // `job` drops here: kill-on-close reaps any surviving
                // descendants (the direct child already exited).
                return Ok(Some(Output {
                    status,
                    stdout,
                    stderr,
                }));
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    // Terminate the whole tree (not just the direct child),
                    // then reap the direct child so no zombie remains.
                    if let Some(job) = &job {
                        job.terminate();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Spawn a managed worker detached (fire-and-forget), returning the child's
/// PID. The child keeps running after the caller returns; it is hidden and
/// isolated. Use for long-lived helpers and package-manager lanes.
///
/// **Process-tree containment is built in**: the child is assigned to a
/// kill-on-close Job Object that is kept alive for the child's lifetime by a
/// reaper thread. When the direct child exits, the job handle closes and any
/// surviving descendants are terminated — a worker can never leak its
/// children into the background.
pub fn spawn_managed_worker(
    program: impl Into<String>,
    args: &[&str],
    cwd: Option<&std::path::Path>,
) -> io::Result<u32> {
    let mut cmd = Command::new(program.into());
    cmd.args(args);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    as_managed_worker(&mut cmd);
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    let pid = child.id();
    if let Some(job) = JobObject::create() {
        job.assign(&mut child);
        // Keep the job handle alive until the direct child exits, then drop
        // it (kill-on-close reaps any descendants the worker left behind).
        std::thread::Builder::new()
            .name(format!("managed-worker-reaper-{pid}"))
            .spawn(move || {
                let _ = child.wait();
                // `job` drops here → kill-on-close terminates the tree.
            })
            .ok();
    }
    Ok(pid)
}

/// Long-lived managed worker with piped stdin, stdout, and stderr, isolated
/// inside a kill-on-close Job Object with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`.
///
/// Dropping `ManagedPipedWorker` terminates the job tree (on Windows) and
/// kills/reaps the direct child so no background worker outlives its owner.
pub struct ManagedPipedWorker {
    pub child: std::process::Child,
    #[cfg(windows)]
    job: Option<JobObject>,
}

impl Drop for ManagedPipedWorker {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            job.terminate();
            drop(job);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Spawn a persistent, headless managed worker with piped stdin/stdout/stderr
/// and Job Object tree containment.
pub fn spawn_managed_piped_worker(
    program: impl Into<String>,
    args: &[&str],
    cwd: Option<&std::path::Path>,
) -> io::Result<ManagedPipedWorker> {
    let mut cmd = Command::new(program.into());
    cmd.args(args);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    #[cfg(windows)]
    cmd.creation_flags(managed_worker_flags());
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    #[cfg(windows)]
    let job = {
        let j = JobObject::create();
        if let Some(ref job) = j {
            job.assign(&mut child);
        }
        j
    };
    Ok(ManagedPipedWorker {
        child,
        #[cfg(windows)]
        job,
    })
}

/// Launch a GUI application through `ShellExecuteExW` so the target's own
/// window appears (never a console, never hidden). `working_dir` may be `None`.
/// Returns the OS result; the process handle is owned by the shell.
pub fn launch_gui_application(
    program: impl Into<String>,
    args: Option<String>,
    working_dir: Option<PathBuf>,
    elevated: bool,
) -> crate::error::Result<()> {
    crate::windows_api::WindowsApi::execute(program.into(), args, working_dir, elevated)
}

/// Like [`launch_gui_application`] but returns the spawned process id so the
/// caller can relocate the window after it appears (see the multi-monitor
/// launch-placement used by the NAI app launcher). Never elevated (elevated
/// runs return pid 0 and use the plain untracked path).
pub fn launch_gui_application_tracked(
    program: impl Into<String>,
    args: Option<String>,
    working_dir: Option<PathBuf>,
) -> crate::error::Result<u32> {
    crate::windows_api::WindowsApi::execute_tracked(program.into(), args, working_dir, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_worker_applies_no_window_flags() {
        #[cfg(windows)]
        {
            let flags = managed_worker_flags();
            assert_ne!(flags & CREATE_NO_WINDOW, 0, "CREATE_NO_WINDOW must be set");
            assert_ne!(
                flags & CREATE_NEW_PROCESS_GROUP,
                0,
                "CREATE_NEW_PROCESS_GROUP must be set"
            );
        }
    }

    #[test]
    fn bounded_worker_kills_on_timeout() {
        // `cmd /c ping -n 30 127.0.0.1` would take ~30 s; a 300 ms deadline
        // must kill it and report None, proving the deadline actually fires.
        #[cfg(windows)]
        {
            let start = std::time::Instant::now();
            let result = run_managed_worker(
                "cmd",
                &["/c", "ping", "-n", "30", "127.0.0.1"],
                Duration::from_millis(300),
            )
            .unwrap();
            assert!(result.is_none(), "deadline must kill the child");
            assert!(start.elapsed() < Duration::from_secs(5));
        }
        #[cfg(not(windows))]
        {
            let _ = run_managed_worker("true", &[], Duration::from_millis(300)).unwrap();
        }
    }

    #[test]
    fn bounded_worker_captures_success() {
        #[cfg(windows)]
        {
            let out = run_managed_worker("cmd", &["/c", "echo", "hello"], Duration::from_secs(5))
                .unwrap()
                .expect("child must finish");
            assert!(out.status.success());
            assert!(String::from_utf8_lossy(&out.stdout).contains("hello"));
        }
        #[cfg(not(windows))]
        {
            let out = run_managed_worker("echo", &[], Duration::from_secs(5))
                .unwrap()
                .expect("child must finish");
            assert!(out.status.success());
        }
    }
}
