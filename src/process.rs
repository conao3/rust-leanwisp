//! Child processes that must answer within a time limit.

use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

/// Start `command` in its own process group, so that `kill` ends its whole subtree.
pub(crate) fn isolate(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // PR_SET_PDEATHSIG on Linux fires when the spawning thread exits, so each
        // worker thread owns its own Formatter.
        #[cfg(target_os = "linux")]
        let parent_pid = unsafe { libc::getpid() };
        unsafe {
            command.pre_exec(move || {
                if libc::setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        libc::raise(libc::SIGKILL);
                    }
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// Kill the process group led by `pid`.
///
/// The leader must not have been waited for: its zombie keeps `pid` from being reused.
pub(crate) fn kill(pid: u32) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(pid)
        && pid > 0
    {
        unsafe {
            let _ = libc::kill(-pid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Run `exchange`, killing the process group of `child` when it takes longer than `limit`.
/// The kill closes the pipes of the child, which ends a blocked read or write.
/// Returns whether the limit was reached.
pub(crate) fn within<T>(child: u32, limit: Duration, exchange: impl FnOnce() -> T) -> (T, bool) {
    let (done, waiting) = channel::<()>();
    std::thread::scope(|scope| {
        let watchdog = scope.spawn(move || {
            let expired = matches!(waiting.recv_timeout(limit), Err(RecvTimeoutError::Timeout));
            if expired {
                kill(child);
            }
            expired
        });
        let result = exchange();
        drop(done);
        (result, watchdog.join().unwrap_or(false))
    })
}

struct Reaper(Child);

impl Drop for Reaper {
    fn drop(&mut self) {
        kill(self.0.id());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The exit status and standard output of `command`, or `None` when it exceeds `limit`.
/// Its standard error is discarded.
pub fn output_within(command: &mut Command, limit: Duration) -> std::io::Result<Option<Output>> {
    isolate(command);
    let mut child = Reaper(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let mut stdout = Vec::new();
    let mut pipe = child.0.stdout.take();
    let (read, expired) = within(child.0.id(), limit, || {
        use std::io::Read;
        pipe.as_mut()
            .map_or(Ok(0), |pipe| pipe.read_to_end(&mut stdout))
    });
    if expired {
        return Ok(None);
    }
    read?;
    let status = child.0.wait()?;
    Ok(Some(Output {
        status,
        stdout,
        stderr: Vec::new(),
    }))
}
