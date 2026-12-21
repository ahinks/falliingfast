//! Pointer model "Auto": time one step on every Dexter server we know and use
//! the fastest one that is quick enough, else none (the planner then aims its
//! own clicks).
//!
//! Each candidate is timed by the brain's own command line, `freefall.cli
//! pointer-time --url URL`, run in parallel with a time limit; its key comes
//! from the keyring into the child's environment only.
//!
//! Auto's tiers: a Dexter server under [`LIMIT_MS`] per step; else the local
//! one-shot vision pointer (`vlm:<vendor>:<model>`, timed with
//! `pointer-time --pointer SPEC`) under [`LOCAL_LIMIT_MS`] per click; else off.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::secrets::Secrets;
use crate::settings::{
    DexterServer, LOOPBACK_DEXTER_URL, MANAGED_ENV, Settings, THIS_PC, address_refused, dexter_key_account,
};

/// The slowest step Auto accepts (where Dexter's own card says quality drops).
pub const LIMIT_MS: f64 = 700.0;
/// The slowest click Auto accepts from the local vision pointer (one request
/// per click, so seconds are usable).
pub const LOCAL_LIMIT_MS: f64 = 3000.0;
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
    /// The local vision pointer (`spec` is `vlm:<vendor>:<model>`).
    Local {
        spec: String,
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

/// What one Auto run measured: every Dexter candidate, then the local
/// pointer when one is set up and no Dexter was fast enough.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timings {
    pub dexter: Vec<(Candidate, Result<f64, String>)>,
    pub local: Option<(String, Result<f64, String>)>,
}

/// The fastest Dexter candidate under `limit_ms`; else the local pointer
/// under [`LOCAL_LIMIT_MS`]; else why neither qualifies.
pub fn choose(t: &Timings, limit_ms: f64) -> Choice {
    let dexter = choose_dexter(&t.dexter, limit_ms);
    let Choice::None(why) = dexter else {
        return dexter;
    };
    match &t.local {
        None => Choice::None(why),
        Some((spec, Ok(ms))) if *ms < LOCAL_LIMIT_MS => Choice::Local {
            spec: spec.clone(),
            ms: *ms,
        },
        Some((_, Ok(ms))) => Choice::None(format!("{why}; the local pointer took {}", duration_text(*ms))),
        Some((_, Err(e))) => Choice::None(format!("{why}; the local pointer: {e}")),
    }
}

fn choose_dexter(timings: &[(Candidate, Result<f64, String>)], limit_ms: f64) -> Choice {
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

/// The choice again after `failed` (a server's name or the local pointer's
/// spec) stopped working: the next that is fast enough, else none.
pub fn after_failure(t: &Timings, failed: &str, limit_ms: f64) -> Choice {
    let gone = || Err("stopped working".to_owned());
    let marked = Timings {
        dexter: t
            .dexter
            .iter()
            .map(|(c, r)| (c.clone(), if c.name == failed { gone() } else { r.clone() }))
            .collect(),
        local: t
            .local
            .clone()
            .map(|(spec, r)| if spec == failed { (spec, gone()) } else { (spec, r) }),
    };
    choose(&marked, limit_ms)
}

/// Settings' one line: "Using home-box, 180 ms per step" or "Off: no Dexter
/// fast enough (this PC 9.8 s). Normal clicking is used."
pub fn status_line(choice: &Choice) -> String {
    match choice {
        Choice::Server { candidate, ms } => format!("Using {}, {} per step", candidate.name, duration_text(*ms)),
        Choice::Local { spec, ms } => format!(
            "Using the local pointer {}, {} per click",
            local_model(spec),
            duration_text(*ms)
        ),
        Choice::None(why) => format!("Off: {why}. Normal clicking is used."),
    }
}

/// The model of a `vlm:<vendor>:<model>` spec ("qwen3-vl:2b-instruct").
pub fn local_model(spec: &str) -> &str {
    spec.strip_prefix("vlm:")
        .and_then(|rest| rest.split_once(':'))
        .map_or(spec, |(_, model)| model)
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
    // Most PCs run no Dexter: one quick look beats starting Python to find out.
    if candidate.url == LOOPBACK_DEXTER_URL
        && std::net::TcpStream::connect_timeout(
            &([127, 0, 0, 1], crate::settings::LOOPBACK_DEXTER_PORT).into(),
            Duration::from_millis(300),
        )
        .is_err()
    {
        return Err("nothing is running here".into());
    }
    let key = secrets.get(&dexter_key_account(&candidate.name))?;
    let mut env = Vec::new();
    if candidate.allow_cleartext {
        env.push(("FREEFALL_DEXTER_ALLOW_CLEARTEXT".to_owned(), "1".to_owned()));
    }
    if let Some(key) = key.filter(|k| !k.is_empty()) {
        env.push(("FREEFALL_DEXTER_KEY".to_owned(), key));
    }
    run_timing(command, &["--url", &candidate.url], &env, timeout)
}

/// Times one click of the local vision pointer `spec`; `env` is its server's
/// address (`settings::local_pointer_env`). Blocks: off the GUI thread.
pub fn time_local(command: &[String], spec: &str, env: &[(String, String)], timeout: Duration) -> Result<f64, String> {
    run_timing(command, &["--pointer", spec], env, timeout)
}

/// `pointer-time <args>` with `env` on top of a clean environment.
fn run_timing(command: &[String], args: &[&str], env: &[(String, String)], timeout: Duration) -> Result<f64, String> {
    let (program, leading) = command.split_first().ok_or("Falling Fast could not find its brain.")?;
    let mut cmd = Command::new(program);
    // The user's shell must not steer the check.
    for name in MANAGED_ENV {
        cmd.env_remove(name);
    }
    cmd.args(leading)
        .arg("pointer-time")
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    let mut child =
        crate::tied::spawn_tied_to_parent(&mut cmd).map_err(|e| format!("could not run the timing check: {e}"))?;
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

    /// Dexter candidates only (no local pointer set up).
    fn timings(list: &[(&str, Result<f64, &str>)]) -> Timings {
        Timings {
            dexter: list
                .iter()
                .map(|(n, r)| (server(n), (*r).map_err(str::to_owned)))
                .collect(),
            local: None,
        }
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

    const QWEN: &str = "vlm:ollama:qwen3-vl:2b-instruct";

    fn tiers(dexter: &[(&str, Result<f64, &str>)], local: Option<Result<f64, &str>>) -> Timings {
        Timings {
            dexter: timings(dexter).dexter,
            local: local.map(|r| (QWEN.to_owned(), r.map_err(str::to_owned))),
        }
    }

    #[test]
    fn auto_uses_the_local_pointer_when_dexter_is_too_slow() {
        let t = tiers(&[("this PC", Ok(9800.0))], Some(Ok(1100.0)));
        let choice = choose(&t, LIMIT_MS);
        assert_eq!(
            choice,
            Choice::Local {
                spec: QWEN.into(),
                ms: 1100.0
            }
        );
        assert_eq!(
            status_line(&choice),
            "Using the local pointer qwen3-vl:2b-instruct, 1.1 s per click"
        );
        // Exactly 3 s is not under it: off, and the line says why for both tiers.
        let slow = choose(&tiers(&[("this PC", Ok(9800.0))], Some(Ok(3000.0))), LIMIT_MS);
        assert_eq!(
            status_line(&slow),
            "Off: no Dexter fast enough (this PC 9.8 s); the local pointer took 3.0 s. Normal clicking is used."
        );
        let broken = choose(&tiers(&[], Some(Err("cannot reach ollama"))), LIMIT_MS);
        assert_eq!(
            status_line(&broken),
            "Off: no Dexter server to try; the local pointer: cannot reach ollama. Normal clicking is used."
        );
        // The local pointer failing in use leaves it off.
        assert!(matches!(after_failure(&t, QWEN, LIMIT_MS), Choice::None(_)));
    }

    #[test]
    fn auto_prefers_dexter_under_700ms_over_the_local_pointer() {
        let t = tiers(&[("this PC", Ok(9800.0)), ("home-box", Ok(650.0))], Some(Ok(400.0)));
        let Choice::Server { candidate, ms } = choose(&t, LIMIT_MS) else {
            panic!("Dexter first");
        };
        assert_eq!((candidate.name.as_str(), ms), ("home-box", 650.0));
        // Dexter failing in use falls back to the local pointer, then off.
        assert!(matches!(after_failure(&t, "home-box", LIMIT_MS), Choice::Local { .. }));
    }

    #[test]
    fn the_local_pointer_is_timed_with_its_spec_and_its_server_address() {
        let dir = std::env::temp_dir().join(format!("freefall-local-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("fake.py"),
            r#"
import os, sys
spec = sys.argv[sys.argv.index("--pointer") + 1]
ok = spec == "vlm:ollama:qwen3-vl:2b-instruct" and os.environ.get("FREEFALL_OLLAMA_BASE_URL") == "http://box:11434"
ok = ok and "FREEFALL_POINTER" not in os.environ
print('{"ms": 1100.0}' if ok else '{"ms": 99999}')
"#,
        )
        .unwrap();
        let command = vec!["python3".to_owned(), dir.join("fake.py").display().to_string()];
        let env = vec![("FREEFALL_OLLAMA_BASE_URL".to_owned(), "http://box:11434".to_owned())];
        let got = time_local(&command, QWEN, &env, Duration::from_secs(5));
        assert_eq!(got, Ok(1100.0));
        let _ = std::fs::remove_dir_all(dir);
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
