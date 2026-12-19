//! Child processes that end with the tray, even when it crashes.
//!
//! Linux: the child asks the kernel for SIGTERM when its parent goes
//! (`prctl(PR_SET_PDEATHSIG)`), and exits at once if the tray already went
//! between the fork and that call. The kernel ties the signal to the thread
//! that forked, not to the process, and the tray spawns from short-lived
//! worker threads; so every tied child is forked by one spawner thread that
//! lives as long as the tray.
//!
//! Windows: every tied child joins one Job Object with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; the system closes the job's handle
//! when the tray ends, however it ends, and that ends the children. A child
//! joins right after it started, so something it starts in its first moments
//! may escape (std cannot start a process suspended).
//!
//! Elsewhere (macOS builds of the tray do not exist) children spawn as usual.

use std::io;
use std::process::{Child, Command};

/// Spawns `cmd` tied to the tray. The command is used up (left empty).
pub fn spawn_tied_to_parent(cmd: &mut Command) -> io::Result<Child> {
    let cmd = std::mem::replace(cmd, Command::new(""));
    imp::spawn(cmd)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Mutex, OnceLock};

    type Job = (Command, Sender<io::Result<Child>>);

    /// The thread that forks every tied child; it never ends.
    fn spawner() -> &'static Mutex<Sender<Job>> {
        static SPAWNER: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
        SPAWNER.get_or_init(|| {
            let (tx, rx) = channel::<Job>();
            std::thread::Builder::new()
                .name("freefall-spawner".into())
                .spawn(move || {
                    for (mut cmd, reply) in rx {
                        let _ = reply.send(cmd.spawn());
                    }
                })
                .expect("the spawner thread starts");
            Mutex::new(tx)
        })
    }

    pub fn spawn(mut cmd: Command) -> io::Result<Child> {
        let parent = std::process::id();
        // SAFETY: only async-signal-safe calls (prctl, getppid, _exit) run
        // between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(io::Error::last_os_error());
                }
                // The tray went before the line above: go with it.
                if libc::getppid() as u32 != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        let (reply, answer) = channel();
        spawner()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .send((cmd, reply))
            .map_err(|_| io::Error::other("the spawner thread is gone"))?;
        answer
            .recv()
            .map_err(|_| io::Error::other("the spawner thread is gone"))?
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::{Child, Command};
    use std::sync::OnceLock;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows::core::PCWSTR;

    /// The tray's job, as a raw handle value (kept open for the tray's life;
    /// the system closes it when the tray ends). 0 when it could not be made.
    fn job() -> isize {
        static JOB: OnceLock<isize> = OnceLock::new();
        *JOB.get_or_init(|| {
            // SAFETY: plain Win32 calls on a handle this function owns.
            unsafe {
                let Ok(job) = CreateJobObjectW(None, PCWSTR::null()) else {
                    return 0;
                };
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if set.is_err() {
                    return 0;
                }
                job.0 as isize
            }
        })
    }

    pub fn spawn(mut cmd: Command) -> io::Result<Child> {
        let child = cmd.spawn()?;
        let job = job();
        if job != 0 {
            // SAFETY: both handles are open: the job for the tray's life, the
            // process while `child` lives.
            unsafe {
                // A child that cannot join still runs; it is only not tied.
                let _ = AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle()));
            }
        }
        Ok(child)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use std::io;
    use std::process::{Child, Command};

    pub fn spawn(mut cmd: Command) -> io::Result<Child> {
        cmd.spawn()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    const ROLE: &str = "FREEFALL_TIED_TEST_PARENT";

    fn alive(pid: u32) -> bool {
        // Gone, or a zombie nobody reaped yet: either way it no longer runs.
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|rest| !rest.trim_start().starts_with('Z'))
        })
    }

    /// Run as the parent (this test binary again): spawn a tied child from a
    /// worker thread that ends at once, say its pid, then wait to be killed.
    #[test]
    fn a_tied_child_exits_when_its_parent_is_killed() {
        if std::env::var_os(ROLE).is_some() {
            let mut child = std::thread::spawn(|| spawn_tied_to_parent(Command::new("sleep").arg("60")).unwrap())
                .join()
                .unwrap();
            // The forking thread is gone; the child must still be running.
            std::thread::sleep(Duration::from_millis(300));
            println!("child {}", child.id());
            std::thread::sleep(Duration::from_secs(60));
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        let mut parent = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tied::tests::a_tied_child_exits_when_its_parent_is_killed",
                "--nocapture",
            ])
            .env(ROLE, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(parent.stdout.take().unwrap());
        let pid: u32 = out
            .lines()
            .map_while(Result::ok)
            .find_map(|l| l.strip_prefix("child ").and_then(|p| p.trim().parse().ok()))
            .expect("the parent says its child");
        assert!(alive(pid), "the child outlives the thread that started it");
        parent.kill().unwrap();
        parent.wait().unwrap();
        let start = Instant::now();
        while alive(pid) && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(pid), "the child went with its parent");
    }
}
