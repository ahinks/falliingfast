//! Idle costs nothing (Global Constraints), checked with the app's own start
//! (`launch::launch_with`, core's fake desktop) against a small scripted
//! brain on the wire: three connected assistants with no task grab no
//! frame, open no capture (on Wayland every open is a screen sharing
//! session from the portal) and wake fewer than twice a second; once the
//! last task ends no frame is grabbed. Wakeups are the threads' context
//! switches from /proc (Linux), summed over every thread of this process
//! but the test's own.
//!
//! The budgets hold on a loaded CI runner: an idle assistant sleeps on its
//! channel and its socket, so the expected count is about zero. The
//! benchmark (scripts/bench.py) measures the built app the same way, the
//! GUI thread included.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use freefall_client_core::protocol::DisplayInfo;
use freefall_tray::brain::BrainSupervisor;
use freefall_tray::capture;
use freefall_tray::coordinator::AssistantId;
use freefall_tray::launch::{self, Backends};
use freefall_tray::secrets::Secrets;
use freefall_tray::settings::Settings;
use freefall_tray::ui::{Assistants, BRAIN_DISCONNECTED, Card};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(20);
/// How long the idle app is watched.
const IDLE: Duration = Duration::from_secs(10);
/// Wakeups per second the app's own threads may have while idle.
const WAKEUPS_PER_S: f64 = 2.0;

/// The capture counters are process-wide: one test at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

// ------------------------------------------------------------------ a brain on the wire

/// `finish ...` is done at once; `frames N ...` is done after N frames; any
/// other request runs until stopped.
fn brain() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    thread::spawn(move || {
        for (n, stream) in listener.incoming().flatten().enumerate() {
            thread::spawn(move || serve(stream, n + 1));
        }
    });
    port
}

fn serve(stream: TcpStream, n: usize) {
    let Ok(mut ws) = tungstenite::accept(stream) else {
        return;
    };
    let (mut task, mut frames_left) = (0, None::<u64>);
    let send = |ws: &mut tungstenite::WebSocket<TcpStream>, kind: &str, data: Value| {
        let env = json!({"type": kind, "id": "e", "session": format!("s_{n}"), "ts": 1.0, "data": data});
        ws.send(tungstenite::Message::text(env.to_string()))
    };
    loop {
        let text = match ws.read() {
            Ok(tungstenite::Message::Text(t)) => t.as_str().to_string(),
            Ok(_) => continue,
            Err(_) => return,
        };
        let Ok(event) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        let done = |task: u64| json!({"task_id": task, "state": "done", "title": ""});
        let reply = match event["type"].as_str() {
            Some("session.create") => send(
                &mut ws,
                "session.created",
                json!({"session": format!("s_{n}"), "brain": "wire"}),
            ),
            Some("input.text.append") => {
                task += 1;
                let title = event["data"]["text"].as_str().unwrap_or("").to_string();
                let active = json!({"task_id": task, "state": "active", "title": title});
                frames_left = title
                    .strip_prefix("frames ")
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|n| n.parse().ok());
                send(&mut ws, "task.updated", active).and_then(|()| {
                    if title.starts_with("finish") {
                        send(&mut ws, "task.updated", done(task))
                    } else {
                        Ok(())
                    }
                })
            }
            Some("media.frame.meta") => match frames_left {
                Some(1) => {
                    frames_left = None;
                    send(&mut ws, "task.updated", done(task))
                }
                Some(left) => {
                    frames_left = Some(left - 1);
                    Ok(())
                }
                None => Ok(()),
            },
            _ => Ok(()),
        };
        if reply.is_err() {
            return;
        }
    }
}

// ------------------------------------------------------------------ the app

struct App {
    ui: Assistants,
    start: Instant,
}

impl App {
    /// The app's start on a brain that already listens (no key is read).
    fn start() -> App {
        let supervisor = BrainSupervisor::new(Secrets::in_memory()).with_port(brain());
        let settings = Settings {
            provider: "Demo".into(),
            ..Settings::default()
        };
        let screens = vec![DisplayInfo {
            id: 1,
            width_pt: 1280.0,
            height_pt: 800.0,
            scale: 1.0,
            origin: [0.0, 0.0],
        }];
        let started =
            launch::launch_with(Backends::Fake, supervisor, settings)(Arc::new(|| {}), screens).expect("started");
        let mut app = App {
            ui: started.assistants,
            start: Instant::now(),
        };
        let deadline = Instant::now() + WAIT;
        while !app.ui.connected() {
            assert!(Instant::now() < deadline, "never connected");
            let now = app.now();
            app.ui.drain(now);
            thread::sleep(Duration::from_millis(10));
        }
        app
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn submit(&mut self, text: &str) {
        let now = self.now();
        self.ui.submit(text, now);
    }

    fn until(&mut self, what: &str, ok: impl Fn(&[Card]) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            let now = self.now();
            self.ui.drain(now);
            if ok(&self.ui.cards()) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {:#?}", self.ui.cards());
            thread::sleep(Duration::from_millis(10));
        }
    }
}

// ------------------------------------------------------------------ wakeups

/// Context switches of each thread of this process but the caller's
/// (thread name, count), by thread id.
fn switches() -> HashMap<String, (String, u64)> {
    let me = std::fs::read_link("/proc/thread-self")
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    let mut out = HashMap::new();
    for entry in std::fs::read_dir("/proc/self/task").expect("/proc").flatten() {
        let tid = entry.file_name().to_string_lossy().into_owned();
        if Some(&tid) == me.as_ref() {
            continue;
        }
        let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else {
            continue; // it ended meanwhile
        };
        let field = |name: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(name))
                .map(|v| v.trim().to_string())
                .unwrap_or_default()
        };
        let count = |name: &str| field(name).parse::<u64>().unwrap_or(0);
        let n = count("voluntary_ctxt_switches:") + count("nonvoluntary_ctxt_switches:");
        out.insert(tid, (field("Name:"), n));
    }
    out
}

/// Wakeups between two readings, per thread name (a thread that started
/// in between counts from zero).
fn wakeups(before: &HashMap<String, (String, u64)>, after: &HashMap<String, (String, u64)>) -> Vec<(String, u64)> {
    let mut by_name: HashMap<String, u64> = HashMap::new();
    for (tid, (name, n)) in after {
        let was = before.get(tid).map_or(0, |(_, n)| *n);
        *by_name.entry(name.clone()).or_default() += n.saturating_sub(was);
    }
    let mut list: Vec<(String, u64)> = by_name.into_iter().filter(|(_, n)| *n > 0).collect();
    list.sort();
    list
}

// ------------------------------------------------------------------ tests

#[test]
fn idle_app_has_no_timers_or_grabs() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (opens, fake_opens) = (capture::opens(), launch::fake_capture_opens());
    let mut app = App::start();
    assert_eq!(capture::opens(), opens, "connecting opens no capture (no portal)");
    assert_eq!(launch::fake_capture_opens(), fake_opens);
    // Three assistants, each connected and with no task: two extras that
    // finished, kept open by the pointer resting on their cards (their
    // automatic close is the only countdown an idle app may run).
    app.submit("meanwhile finish two");
    app.submit("meanwhile finish three");
    app.until("three connected and done", |c| {
        c.len() == 3
            && c.iter().all(|c| !c.busy && c.status != BRAIN_DISCONNECTED)
            && c[1].status == "Done"
            && c[2].status == "Done"
    });
    let now = app.now();
    app.ui.hover(AssistantId(1), true, now);
    app.ui.hover(AssistantId(2), true, now);
    assert_eq!(app.ui.next_close_at(), None, "no countdown runs");
    assert!(!app.ui.any_busy());
    // Their two tasks asked for a frame each; from here nothing runs.
    let (opens, grabs, fake_opens) = (capture::opens(), capture::grabs(), launch::fake_capture_opens());

    let before = switches();
    thread::sleep(IDLE);
    let now = app.now();
    app.ui.drain(now);
    let after = switches();

    let woke = wakeups(&before, &after);
    let total: u64 = woke.iter().map(|(_, n)| n).sum();
    eprintln!("idle {} s, wakeups by thread: {woke:?}", IDLE.as_secs());
    assert!(
        (total as f64) < WAKEUPS_PER_S * IDLE.as_secs_f64(),
        "{total} wakeups in {} s: {woke:?}",
        IDLE.as_secs()
    );
    assert_eq!(capture::grabs(), grabs, "no screen grab while idle");
    assert_eq!(capture::opens(), opens, "no capture (no portal) opened while idle");
    assert_eq!(launch::fake_capture_opens(), fake_opens);
    assert_eq!(app.ui.cards().len(), 3, "all three still there");
}

#[test]
fn no_frames_after_the_last_task_ends() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (opens, grabs) = (capture::opens(), capture::grabs());
    let mut app = App::start();
    app.submit("frames 3 then done");
    app.until("the task ran on its frames and ended", |c| c[0].status == "Done");
    let ran = capture::grabs() - grabs;
    assert!(ran >= 3, "the task was sent frames ({ran})");
    assert_eq!(capture::opens() - opens, 1, "one capture opened, for the task");

    // Past three of the shared ticks (1 s): nothing more is grabbed.
    let ended = capture::grabs();
    thread::sleep(Duration::from_millis(3500));
    let now = app.now();
    app.ui.drain(now);
    assert_eq!(capture::grabs(), ended, "no frame after the last task ended");
    assert!(!app.ui.any_busy());
}
