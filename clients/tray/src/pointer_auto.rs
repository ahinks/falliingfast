//! Pointer model "Auto": time one step on every Dexter server we know and use
//! the fastest one that is quick enough, else none (the planner then aims its
//! own clicks).
//!
//! Each candidate is timed by the brain's own command line, `freefall.cli
//! pointer-time --url URL`, run in parallel with a time limit; its key comes
//! from the keyring into the child's environment only.
//!
//! Auto's tiers: a Dexter server under [`LIMIT_MS`] per step; else (Task 21)
//! the local one-shot vision pointer under 3000 ms; else off. The second tier
//! goes between `choose` returning [`Choice::None`] and the status line.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::secrets::Secrets;
use crate::settings::{
    DexterServer, LOOPBACK_DEXTER_URL, MANAGED_ENV, Settings, THIS_PC, address_refused, dexter_key_account,
};

/// The slowest step Auto accepts (where Dexter's own card says quality drops).
pub const LIMIT_MS: f64 = 700.0;
/// How long one candidate may take, setup included.
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// A server Auto may use. The loopback one is in no list.
pub type Candidate = DexterServer;

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    Server {
        candidate: Candidate,
        ms: f64,
    },
    /// No server is fast enough; why, in plain words, for the status line.
    None(String),
}

/// The loopback server first (a PC that runs Dexter itself needs no entry),
/// then the owner's servers in their order.
pub fn candidates(settings: &Settings) -> Vec<Candidate> {
    let mut list = vec![Candidate {
        name: THIS_PC.into(),
        url: LOOPBACK_DEXTER_URL.into(),
        allow_cleartext: false,
    }];
    for server in &settings.dexter_servers {
        let url = server.url.trim();
        if url.is_empty() || url == LOOPBACK_DEXTER_URL || address_refused(url) {
            continue;
        }
        list.push(server.clone());
    }
    list
}

/// The fastest candidate under `limit_ms`, else why none qualifies.
pub fn choose(timings: &[(Candidate, Result<f64, String>)], limit_ms: f64) -> Choice {
    let best = timings
        .iter()
        .filter_map(|(c, r)| r.as_ref().ok().map(|ms| (c, *ms)))
        .filter(|(_, ms)| *ms < limit_ms)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((candidate, ms)) = best {
        return Choice::Server {
            candidate: candidate.clone(),
            ms,
        };
    }
    let parts: Vec<String> = timings
        .iter()
        .map(|(c, r)| match r {
            Ok(ms) => format!("{} {}", c.name, duration_text(*ms)),
            Err(why) => format!("{}: {why}", c.name),
        })
        .collect();
    let any_answered = timings.iter().any(|(_, r)| r.is_ok());
    Choice::None(match (any_answered, parts.is_empty()) {
        (_, true) => "no Dexter server to try".into(),
        (true, _) => format!("no Dexter fast enough ({})", parts.join(", ")),
        (false, _) => format!("no Dexter answered ({})", parts.join(", ")),
    })
}

/// The choice again after `failed` stopped working: the next candidate that
/// is fast enough, else none.
pub fn after_failure(timings: &[(Candidate, Result<f64, String>)], failed: &str, limit_ms: f64) -> Choice {
    let marked: Vec<_> = timings
        .iter()
        .map(|(c, r)| {
            if c.name == failed {
                (c.clone(), Err("stopped working".to_owned()))
            } else {
                (c.clone(), r.clone())
            }
        })
        .collect();
    choose(&marked, limit_ms)
}

/// Settings' one line: "Using home-box, 180 ms per step" or "Off: no Dexter
/// fast enough (this PC 9.8 s). Normal clicking is used."
pub fn status_line(choice: &Choice) -> String {
    match choice {
        Choice::Server { candidate, ms } => format!("Using {}, {} per step", candidate.name, duration_text(*ms)),
        Choice::None(why) => format!("Off: {why}. Normal clicking is used."),
    }
}

/// "180 ms", "9.8 s".
pub fn duration_text(ms: f64) -> String {
    if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.1} s", ms / 1000.0)
    }
}

/// Times every candidate in parallel (each in its own process, at most
/// `timeout`). `command` is the brain's (`brain::brain_command()`). Blocks:
/// off the GUI thread.
pub fn time_all(
    command: &[String],
    secrets: &Secrets,
    candidates: &[Candidate],
    timeout: Duration,
) -> Vec<(Candidate, Result<f64, String>)> {
    std::thread::scope(|scope| {
        let runs: Vec<_> = candidates
            .iter()
            .map(|c| scope.spawn(move || time_one(command, secrets, c, timeout)))
            .collect();
        candidates
            .iter()
            .zip(runs)
            .map(|(c, run)| {
                (
                    c.clone(),
                    run.join().unwrap_or_else(|_| Err("the timing check crashed".into())),
                )
            })
            .collect()
    })
}

fn time_one(command: &[String], secrets: &Secrets, candidate: &Candidate, timeout: Duration) -> Result<f64, String> {
    let (program, leading) = command.split_first().ok_or("Freefall could not find its brain.")?;
    // Most PCs run no Dexter: one quick look beats starting Python to find out.
    if candidate.url == LOOPBACK_DEXTER_URL
        && std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], 8770).into(), Duration::from_millis(300)).is_err()
    {
        return Err("nothing is running here".into());
    }
    let key = secrets.get(&dexter_key_account(&candidate.name))?;
    let mut cmd = Command::new(program);
    // The user's shell must not steer the check.
    for name in MANAGED_ENV {
        cmd.env_remove(name);
    }
    cmd.args(leading)
        .args(["pointer-time", "--url", &candidate.url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if candidate.allow_cleartext {
        cmd.env("FREEFALL_DEXTER_ALLOW_CLEARTEXT", "1");
    }
    if let Some(key) = key.filter(|k| !k.is_empty()) {
        cmd.env("FREEFALL_DEXTER_KEY", key);
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not run the timing check: {e}"))?;
    let end = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer in {} s", timeout.as_secs()));
            }
            Err(e) => return Err(format!("could not run the timing check: {e}")),
        }
    };
    let read = |pipe: Option<&mut dyn Read>| {
        let mut text = String::new();
        if let Some(pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    };
    let out = read(child.stdout.as_mut().map(|p| p as &mut dyn Read));
    let err = read(child.stderr.as_mut().map(|p| p as &mut dyn Read));
    if status.success()
        && let Some(ms) = out
            .lines()
            .rev()
            .find_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .and_then(|v| v.get("ms").and_then(serde_json::Value::as_f64))
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
    {
        return Ok(ms);
    }
    Err(failure_text(&err))
}

/// The brain's one error line, shortened ("error: " dropped).
fn failure_text(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.trim().trim_start_matches("error:").trim();
    if line.is_empty() {
        return "no answer".into();
    }
    line.chars().take(90).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> Candidate {
        Candidate {
            name: name.into(),
            url: format!("ws://{name}:8770/ws"),
            allow_cleartext: false,
        }
    }

    fn timings(list: &[(&str, Result<f64, &str>)]) -> Vec<(Candidate, Result<f64, String>)> {
        list.iter()
            .map(|(n, r)| (server(n), (*r).map_err(str::to_owned)))
            .collect()
    }

    #[test]
    fn auto_picks_the_fastest_under_700ms() {
        let t = timings(&[("this PC", Ok(9800.0)), ("work", Ok(420.0)), ("home-box", Ok(180.0))]);
        let choice = choose(&t, LIMIT_MS);
        let Choice::Server { candidate, ms } = &choice else {
            panic!("{choice:?}");
        };
        assert_eq!((candidate.name.as_str(), *ms), ("home-box", 180.0));
        assert_eq!(status_line(&choice), "Using home-box, 180 ms per step");
        // Exactly the limit is not under it.
        assert!(matches!(
            choose(&timings(&[("a", Ok(700.0))]), LIMIT_MS),
            Choice::None(_)
        ));
    }

    #[test]
    fn auto_with_nothing_fast_enough_is_off_with_the_slowest_reason() {
        let choice = choose(&timings(&[("this PC", Ok(9800.0))]), LIMIT_MS);
        assert_eq!(
            status_line(&choice),
            "Off: no Dexter fast enough (this PC 9.8 s). Normal clicking is used."
        );
        let mixed = choose(
            &timings(&[
                ("this PC", Ok(9800.0)),
                ("home", Ok(1200.0)),
                ("work", Err("no answer in 15 s")),
            ]),
            LIMIT_MS,
        );
        let line = status_line(&mixed);
        assert!(line.starts_with("Off: no Dexter fast enough ("), "{line}");
        assert!(
            line.contains("this PC 9.8 s") && line.contains("home 1.2 s") && line.contains("work: no answer in 15 s")
        );
        // Nothing answered at all is said differently.
        let silent = choose(&timings(&[("this PC", Err("cannot reach"))]), LIMIT_MS);
        assert_eq!(
            status_line(&silent),
            "Off: no Dexter answered (this PC: cannot reach). Normal clicking is used."
        );
    }

    #[test]
    fn auto_moves_to_the_next_server_after_a_failure() {
        let t = timings(&[("this PC", Ok(9800.0)), ("home-box", Ok(180.0)), ("work", Ok(420.0))]);
        let Choice::Server { candidate, .. } = choose(&t, LIMIT_MS) else {
            panic!("first pick");
        };
        assert_eq!(candidate.name, "home-box");
        let Choice::Server { candidate, ms } = after_failure(&t, "home-box", LIMIT_MS) else {
            panic!("next pick");
        };
        assert_eq!((candidate.name.as_str(), ms), ("work", 420.0));
        // Then the last one failing leaves it off.
        let only = timings(&[("work", Ok(420.0))]);
        assert!(matches!(after_failure(&only, "work", LIMIT_MS), Choice::None(_)));
    }

    #[test]
    fn candidates_start_with_this_pc_then_the_owners_servers() {
        let mut s = Settings::default();
        s.add_dexter_server("home-box", "ws://100.64.0.2:8770/ws").unwrap();
        s.add_dexter_server("blank", "  ").unwrap();
        s.add_dexter_server("secret", "wss://u:p@host/ws").unwrap();
        s.add_dexter_server("same", LOOPBACK_DEXTER_URL).unwrap();
        let names: Vec<_> = candidates(&s).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["this PC", "home-box"]);
        assert_eq!(candidates(&s)[0].url, "ws://127.0.0.1:8770/ws");
    }

    /// A stand-in brain: `pointer-time --url URL` answers by the URL's host.
    const FAKE: &str = r#"
import os, sys, time
url = sys.argv[sys.argv.index("--url") + 1]
if "fast" in url:
    print('{"ms": 150.0}')
elif "slow" in url:
    time.sleep(30)
elif "key" in url:
    print('{"ms": %d}' % (100 if os.environ.get("FREEFALL_DEXTER_KEY") == "k-0123456789" else 9000))
elif "clear" in url:
    print('{"ms": %d}' % (100 if os.environ.get("FREEFALL_DEXTER_ALLOW_CLEARTEXT") == "1" else 9000))
else:
    print("error: cannot reach " + url, file=sys.stderr)
    sys.exit(1)
"#;

    #[test]
    fn timing_runs_each_candidate_in_parallel_and_reports_failures() {
        let dir = std::env::temp_dir().join(format!("freefall-auto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fake.py"), FAKE).unwrap();
        let command = vec!["python3".to_owned(), dir.join("fake.py").display().to_string()];
        let secrets = Secrets::in_memory();
        secrets.set(&dexter_key_account("key"), "k-0123456789").unwrap();
        let mut list: Vec<Candidate> = ["fast", "slow", "nobody", "key", "clear"]
            .iter()
            .map(|n| server(n))
            .collect();
        list[4].allow_cleartext = true;

        let start = Instant::now();
        let got = time_all(&command, &secrets, &list, Duration::from_secs(3));
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "run in parallel, with a limit"
        );
        let by = |n: &str| got.iter().find(|(c, _)| c.name == n).unwrap().1.clone();
        assert_eq!(by("fast"), Ok(150.0));
        assert_eq!(by("slow"), Err("no answer in 3 s".into()));
        assert_eq!(by("nobody"), Err("cannot reach ws://nobody:8770/ws".into()));
        // The key and the cleartext switch reach the check's environment, not its arguments.
        assert_eq!(by("key"), Ok(100.0));
        assert_eq!(by("clear"), Ok(100.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_listening_on_this_pc_fails_without_starting_the_brain() {
        let this_pc = Candidate {
            name: THIS_PC.into(),
            url: LOOPBACK_DEXTER_URL.into(),
            allow_cleartext: false,
        };
        if std::net::TcpStream::connect(("127.0.0.1", 8770)).is_ok() {
            return; // a real Dexter runs on this machine
        }
        let got = time_all(
            &["/nonexistent/python".into()],
            &Secrets::in_memory(),
            &[this_pc],
            TIMEOUT,
        );
        assert_eq!(got[0].1, Err("nothing is running here".into()));
    }

    #[test]
    fn a_broken_keyring_is_a_failed_candidate_not_a_panic() {
        let got = time_all(
            &["true".into()],
            &Secrets::failing(),
            &[server("a")],
            Duration::from_secs(1),
        );
        assert!(got[0].1.is_err());
    }
}
