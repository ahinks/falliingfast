//! The brain supervisor against a fake brain (a small Python script that
//! listens on the port it is given, records its environment and exits when its
//! stdin closes, like the real one with FREEFALL_EXIT_WITH_APP=1).

use freefall_tray::{brain, secrets, settings};

// The build script links cxx-qt's initializers into every target of this
// package, tests included; these crates hold the symbols they call.
use cxx_qt as _;
use cxx_qt_lib as _;

use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use brain::{BrainError, BrainSupervisor};
use secrets::Secrets;
use settings::{DexterServer, PointerMode, Settings};

const DEXTER_KEY: &str = "dexter-secret-key-4242";
const KEY: &str = "sk-or-v1-0123456789abcdef";

const FAKE_BRAIN: &str = r#"
import json, os, socket, sys, threading
out = sys.argv[1]
port = int(sys.argv[sys.argv.index("--port") + 1])
with open(out, "w") as f:
    json.dump({"pid": os.getpid(), "argv": sys.argv[2:], "env": dict(os.environ)}, f)
# A careless brain that prints its key: the log must still never hold it.
sys.stderr.write("starting with key=" + os.environ.get("OPENROUTER_API_KEY", "none") + "\n")
sys.stderr.write("and token=" + os.environ.get("FREEFALL_OWNER_TOKEN", "none") + "\n")
sys.stderr.flush()
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", port))
s.listen()
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
while True:
    c, _ = s.accept()
    c.close()
"#;

struct Rig {
    dir: PathBuf,
    port: u16,
    secrets: Secrets,
    sup: BrainSupervisor,
}

/// A port free now and never handed to another test in this run: tests run
/// in parallel, and a test that finds another's brain on its port would use
/// it (a listening brain is reused before anything else).
fn free_port() -> u16 {
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    let mut given = GIVEN.lock().unwrap();
    loop {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        if !given.contains(&port) {
            given.push(port);
            return port;
        }
    }
}

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok()
}

fn rig(name: &str) -> Rig {
    let dir = std::env::temp_dir().join(format!("freefall-brain-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("fake_brain.py"), FAKE_BRAIN).unwrap();
    let port = free_port();
    let secrets = Secrets::in_memory();
    let command = vec![
        "python3".to_owned(),
        dir.join("fake_brain.py").display().to_string(),
        dir.join("seen.json").display().to_string(),
    ];
    let sup = BrainSupervisor::new(secrets.clone())
        .with_command(command)
        .with_port(port)
        .with_log_path(dir.join("brain.log"))
        .with_start_timeout(Duration::from_secs(10));
    Rig {
        dir,
        port,
        secrets,
        sup,
    }
}

impl Rig {
    fn seen(&self) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(self.dir.join("seen.json")).unwrap()).unwrap()
    }
    fn pid(&self) -> u64 {
        self.seen()["pid"].as_u64().unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.sup.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn all_files_text(dir: &Path, skip: &str) -> String {
    let mut text = String::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.file_name() != skip {
            text += &std::fs::read_to_string(e.path()).unwrap_or_default();
        }
    }
    text
}

#[test]
fn reuses_a_running_brain() {
    let r = rig("reuse");
    // Someone else's brain on the port; spawning anything would fail loudly.
    let listener = TcpListener::bind(("127.0.0.1", r.port)).unwrap();
    let mut sup = BrainSupervisor::new(r.secrets.clone())
        .with_command(vec!["/nonexistent/brain".into()])
        .with_port(r.port);
    let url = sup.ensure(&Settings::default()).expect("reuse, no key needed");
    assert_eq!(url.as_str(), format!("ws://127.0.0.1:{}/v1/session", r.port));
    assert!(!r.dir.join("seen.json").exists());
    drop(listener);
}

#[test]
fn starts_and_stops_its_own_brain() {
    let mut r = rig("own");
    r.secrets.set("OPENROUTER_API_KEY", KEY).unwrap();
    let url = r.sup.ensure(&Settings::default()).unwrap();
    assert!(listening(r.port));
    assert!(url.as_str().ends_with(&format!(":{}/v1/session", r.port)));
    let seen = r.seen();
    assert_eq!(seen["env"]["OPENROUTER_API_KEY"], KEY);
    assert_eq!(seen["env"]["FREEFALL_EXIT_WITH_APP"], "1");
    assert_eq!(seen["env"]["FREEFALL_APP_KEYS"], "OPENROUTER_API_KEY");
    let argv: Vec<String> = serde_json::from_value(seen["argv"].clone()).unwrap();
    assert_eq!(argv[0], "serve");
    assert!(
        argv.windows(2)
            .any(|w| w == ["--provider", "openrouter:google/gemini-3.1-flash-lite"])
    );
    assert!(!argv.iter().any(|a| a.contains(KEY)), "the key never goes in arguments");

    // A second ensure with nothing changed keeps the same process.
    let pid = r.pid();
    r.sup.ensure(&Settings::default()).unwrap();
    assert_eq!(r.pid(), pid);

    r.sup.stop();
    wait_until("the brain to stop listening", || !listening(r.port));
}

#[test]
fn each_brain_it_starts_gets_a_new_owner_token_and_nobody_else_takes_its_place() {
    let mut r = rig("owner");
    let demo = Settings {
        provider: "Demo".into(),
        ..Settings::default()
    };
    let url = r.sup.ensure(&demo).unwrap();
    let first = url.owner_token().expect("our own brain is proven");
    assert_eq!(first.len(), 64);
    assert_eq!(r.seen()["env"]["FREEFALL_OWNER_TOKEN"], first.as_str());
    assert!(
        !r.seen()["argv"].to_string().contains(&first),
        "never in arguments, which others can read"
    );
    assert!(!format!("{url:?}").contains(&first));

    // The same brain keeps its token: a new one alone never restarts it.
    let pid = r.pid();
    assert_eq!(r.sup.ensure(&demo).unwrap().owner_token().as_ref(), Some(&first));
    assert_eq!(r.pid(), pid);

    // A restart makes a new one, which addresses handed out before follow.
    r.sup.restart(&demo).unwrap();
    let second = url.owner_token().expect("the next brain's token");
    assert_ne!(second, first);
    assert_eq!(r.seen()["env"]["FREEFALL_OWNER_TOKEN"], second.as_str());

    // Once it is gone, whatever takes the port has to prove it: no assistant
    // falls back to an unverified connection by itself.
    r.sup.stop();
    wait_until("the brain to stop listening", || !listening(r.port));
    assert_eq!(url.owner_token(), Some(second.clone()));

    // And the app does not hand them over to it, in either order.
    let listener = TcpListener::bind(("127.0.0.1", r.port)).unwrap();
    let refused = r.sup.ensure(&demo).unwrap_err().to_string();
    assert!(
        refused.contains("Another program took Falling Fast's port"),
        "{refused}"
    );
    assert!(r.sup.restart(&demo).is_err());
    assert_eq!(url.owner_token(), Some(second.clone()));
    drop(listener);
    assert_ne!(
        r.sup.ensure(&demo).unwrap().owner_token(),
        Some(second.clone()),
        "the port is free again"
    );

    let written = all_files_text(&r.dir, "seen.json");
    assert!(!written.contains(&first) && !written.contains(&second), "{written}");
}

#[test]
fn changing_the_key_restarts_only_its_own_brain() {
    let mut r = rig("key");
    r.secrets.set("OPENROUTER_API_KEY", KEY).unwrap();
    r.sup.ensure(&Settings::default()).unwrap();
    let first = r.pid();
    r.secrets
        .set("OPENROUTER_API_KEY", "sk-or-v1-fedcba9876543210")
        .unwrap();
    r.sup.ensure(&Settings::default()).unwrap();
    assert_ne!(r.pid(), first, "a changed key restarts the brain the app started");
    assert_eq!(r.seen()["env"]["OPENROUTER_API_KEY"], "sk-or-v1-fedcba9876543210");

    // A brain someone else started is left alone.
    let listener = TcpListener::bind(("127.0.0.1", free_port())).unwrap();
    let port = listener.local_addr().unwrap().port();
    let secrets = Secrets::in_memory();
    secrets.set("OPENROUTER_API_KEY", KEY).unwrap();
    let mut other = BrainSupervisor::new(secrets.clone())
        .with_command(vec!["/nonexistent/brain".into()])
        .with_port(port);
    other.ensure(&Settings::default()).unwrap();
    secrets.set("OPENROUTER_API_KEY", "sk-or-v1-another-key-0000").unwrap();
    other
        .ensure(&Settings::default())
        .expect("still reused, never restarted");
    assert!(listening(port));
}

#[test]
fn changing_the_pointer_restarts_only_its_own_brain() {
    let mut r = rig("pointer");
    r.secrets.set("OPENROUTER_API_KEY", KEY).unwrap();
    let mut s = Settings {
        dexter_servers: vec![DexterServer {
            name: "here".into(),
            url: "ws://127.0.0.1:8770/ws".into(),
            allow_cleartext: false,
        }],
        pointer: PointerMode::Off,
        ..Settings::default()
    };
    r.sup.ensure(&s).unwrap();
    assert!(r.seen()["env"].get("FREEFALL_POINTER").is_none());
    let first = r.pid();
    r.sup.ensure(&s).unwrap();
    assert_eq!(r.pid(), first);

    s.pointer = PointerMode::Fixed(0);
    r.sup.ensure(&s).unwrap();
    assert_ne!(r.pid(), first);
    assert_eq!(r.seen()["env"]["FREEFALL_POINTER"], "dexter");
    assert_eq!(r.seen()["env"]["FREEFALL_DEXTER_URL"], "ws://127.0.0.1:8770/ws");

    // Someone else's brain is never restarted for a pointer change.
    let listener = TcpListener::bind(("127.0.0.1", free_port())).unwrap();
    let mut other = BrainSupervisor::new(Secrets::in_memory())
        .with_command(vec!["/nonexistent/brain".into()])
        .with_port(listener.local_addr().unwrap().port());
    other
        .ensure(&Settings {
            provider: "Demo".into(),
            ..s.clone()
        })
        .unwrap();
    other
        .ensure(&Settings {
            provider: "Demo".into(),
            pointer: PointerMode::Off,
            ..s
        })
        .unwrap();
}

#[test]
fn missing_key_opens_settings_and_nothing_hits_disk() {
    let mut r = rig("missing");
    let err = r.sup.ensure(&Settings::default()).unwrap_err();
    assert_eq!(err, BrainError::MissingKey("OpenRouter".into()));
    assert!(err.opens_settings());
    assert!(err.to_string().contains("OpenRouter") && !err.to_string().contains("sk-"));
    assert!(!r.dir.join("seen.json").exists(), "nothing was started");

    // With a key: save settings, start the brain, which prints its key to stderr.
    r.secrets.set("OPENROUTER_API_KEY", KEY).unwrap();
    r.secrets
        .set(&settings::dexter_key_account("here"), DEXTER_KEY)
        .unwrap();
    let settings = Settings {
        pointer: PointerMode::Fixed(0),
        dexter_servers: vec![DexterServer {
            name: "here".into(),
            url: "ws://127.0.0.1:8770/ws".into(),
            allow_cleartext: false,
        }],
        ..Settings::default()
    };
    settings.save(&r.dir.join("tray.toml")).unwrap();
    r.sup.ensure(&settings).unwrap();
    wait_until("the brain's first log line", || {
        std::fs::read_to_string(r.dir.join("brain.log")).is_ok_and(|t| t.contains("starting with key="))
    });
    let log = std::fs::read_to_string(r.dir.join("brain.log")).unwrap();
    assert!(log.contains("[redacted]"), "{log}");
    // Every file the app wrote (settings, log) is free of the key; only the
    // fake brain's own dump of its environment may hold it.
    let written = all_files_text(&r.dir, "seen.json");
    assert!(!written.contains(KEY) && !written.contains(DEXTER_KEY));
    assert_eq!(r.seen()["env"]["FREEFALL_DEXTER_KEY"], DEXTER_KEY);
    assert!(!err.to_string().contains(KEY));
}

#[test]
fn local_needs_no_key() {
    let mut r = rig("local");
    let s = Settings {
        provider: "Local".into(),
        ..Settings::default()
    };
    r.sup.ensure(&s).expect("Local starts without any key");
    assert!(listening(r.port));
    for provider in ["ChatGPT plan", "Demo"] {
        r.sup
            .ensure(&Settings {
                provider: provider.into(),
                ..Settings::default()
            })
            .expect(provider);
    }
}

#[test]
fn a_brain_that_dies_at_start_says_why() {
    let mut r = rig("dies");
    r.sup = BrainSupervisor::new(r.secrets.clone())
        .with_command(vec![
            "python3".into(),
            "-c".into(),
            "import sys; sys.exit('No module named freefall')".into(),
        ])
        .with_port(r.port)
        .with_log_path(r.dir.join("brain.log"))
        .with_start_timeout(Duration::from_secs(10));
    let s = Settings {
        provider: "Demo".into(),
        ..Settings::default()
    };
    match r.sup.ensure(&s) {
        Err(BrainError::DidNotStart(why)) => assert!(why.contains("damaged") || why.contains("incomplete"), "{why}"),
        other => panic!("expected DidNotStart, got {other:?}"),
    }
}

#[test]
fn a_broken_keyring_is_not_reported_as_a_missing_key() {
    let mut r = rig("keyring");
    r.sup = BrainSupervisor::new(Secrets::failing())
        .with_command(vec!["/nonexistent/brain".into()])
        .with_port(r.port);
    match r.sup.ensure(&Settings::default()) {
        Err(BrainError::DidNotStart(why)) => assert!(why.contains("keyring"), "{why}"),
        other => panic!("expected the keyring's message, got {other:?}"),
    }
}

#[test]
fn a_running_brain_is_used_without_reading_the_keyring() {
    let r = rig("reuse-no-keyring");
    let listener = TcpListener::bind(("127.0.0.1", r.port)).unwrap();
    let mut sup = BrainSupervisor::new(Secrets::failing())
        .with_command(vec!["/nonexistent/brain".into()])
        .with_port(r.port);
    let url = sup
        .ensure(&Settings::default())
        .expect("someone else's brain needs no key of ours");
    assert_eq!(url.as_str(), format!("ws://127.0.0.1:{}/v1/session", r.port));
    drop(listener);
}
