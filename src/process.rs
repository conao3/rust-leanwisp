//! Child processes that must answer within a time limit.

use std::process::{Child, Command, ExitStatus, Output, Stdio};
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

/// Whether `child` has exited, waiting for its exit when `block` is set.
///
/// The child is not reaped, so its process group can still be killed.
pub(crate) fn exited(child: &mut Child, block: bool) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        let options = libc::WEXITED | libc::WNOWAIT | if block { 0 } else { libc::WNOHANG };
        loop {
            // `si_pid` stays 0 when `WNOHANG` finds the child running.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            if unsafe { libc::waitid(libc::P_PID, child.id(), &mut info, options) } == 0 {
                return Ok(unsafe { info.si_pid() } != 0);
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    #[cfg(not(unix))]
    {
        if block {
            child.wait().map(|_| true)
        } else {
            child.try_wait().map(|status| status.is_some())
        }
    }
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

struct Reaper {
    child: Child,
    reaped: bool,
}

impl Reaper {
    /// Wait for the child to exit, kill what is left of its process group and reap it.
    fn finish(mut self) -> std::io::Result<ExitStatus> {
        exited(&mut self.child, true)?;
        kill(self.child.id());
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        if !self.reaped {
            kill(self.child.id());
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// The exit status and standard output of `command`, or `None` when it exceeds `limit`.
/// Its standard error is discarded.
pub fn output_within(command: &mut Command, limit: Duration) -> std::io::Result<Option<Output>> {
    isolate(command);
    let mut reaper = Reaper {
        child: command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
        reaped: false,
    };
    let mut stdout = Vec::new();
    let mut pipe = reaper.child.stdout.take();
    let (read, expired) = within(reaper.child.id(), limit, || {
        use std::io::Read;
        pipe.as_mut()
            .map_or(Ok(0), |pipe| pipe.read_to_end(&mut stdout))
    });
    if expired {
        return Ok(None);
    }
    read?;
    let status = reaper.finish()?;
    Ok(Some(Output {
        status,
        stdout,
        stderr: Vec::new(),
    }))
}
