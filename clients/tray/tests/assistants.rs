//! Assistants on their own threads, with the shared capture and the input
//! lease, against a real brain (`freefall serve` with the scripted fake
//! model and the fake decider) and core's fake accessibility and process
//! probe. Nothing on this machine is captured or touched.
//!
//! The real-brain tests run when FREEFALL_PYTHON names a Python with the
//! brain installed (`make test-tray` passes `.venv/bin/python` when it
//! exists), and are skipped otherwise, as core's brain_e2e. The stop
//! tests use a small scripted brain in this file instead, to see exactly
//! what reaches the wire.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use freefall_client_core::ClientConfig;
use freefall_client_core::backend::{Accessibility, Backends, Capture, Frame, Input};
use freefall_client_core::fakes::{FIXTURE_JPEG, FIXTURE_SIZE, FakeAccessibility, FakeProbe};
use freefall_client_core::plan::{Held, PlannedEvent};
use freefall_client_core::privacy::{CapturePlan, CaptureScope, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{DisplayInfo, Mode};
use freefall_client_core::safety::ConfirmPolicy;
use freefall_tray::assistant::{
    AssistantEvent, AssistantHandle, Event, MakeBackends, Outcome, leased_backends, on_event, stop_everything,
};
use freefall_tray::brain::{BrainSupervisor, BrainUrl};
use freefall_tray::capture::{Captures, SharedCapture, next_tick};
use freefall_tray::coordinator::{AssistantId, AssistantState, Coordinator, Route};
use freefall_tray::lease::{Lease, LeaseDecision, SharedInput, shared_input};
use freefall_tray::secrets::Secrets;
use freefall_tray::settings::Settings;
use serde_json::{Value, json};

const FIRST: AssistantId = AssistantId(0);
const SECOND: AssistantId = AssistantId(1);
const THIRD: AssistantId = AssistantId(2);
const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
const WAIT: Duration = Duration::from_secs(30);
/// Deletes without the Recycle Bin on Windows and Linux: the brain always asks.
const ASKS: &str = "press shift+del\ndone \"deleted\"\n";

// ------------------------------------------------------------------ the brain

/// `freefall serve` on a fixed loopback port, so it can die and come back
/// where the assistants look for it. HOME is a short folder in /tmp: the
/// brain's control socket lives under it (Unix socket paths are short).
struct Brain {
    python: String,
    port: u16,
    home: PathBuf,
    script: bool,
    /// `FREEFALL_OWNER_TOKEN` of the next launch.
    token: Option<String>,
    child: Option<Child>,
}

impl Brain {
    /// None (the test is skipped) without FREEFALL_PYTHON.
    fn start(script: Option<&str>) -> Option<Brain> {
        Self::start_owned(script, None)
    }

    /// As `start`, for the holder of `token` alone.
    fn start_owned(script: Option<&str>, token: Option<&str>) -> Option<Brain> {
        let Some(python) = std::env::var("FREEFALL_PYTHON").ok().filter(|p| !p.is_empty()) else {
            eprintln!("skipped: set FREEFALL_PYTHON to a Python with the brain installed");
            return None;
        };
        let port = free_port();
        let home = PathBuf::from(format!("/tmp/ff-tray-{}-{port}", std::process::id()));
        fs::create_dir_all(&home).expect("brain home");
        if let Some(text) = script {
            fs::write(home.join("script.txt"), text).expect("script");
        }
        let mut brain = Brain {
            python,
            port,
            home,
            script: script.is_some(),
            token: token.map(str::to_string),
            child: None,
        };
        brain.launch();
        Some(brain)
    }

    fn url(&self) -> String {
        format!("ws://127.0.0.1:{}/v1/session", self.port)
    }

    fn launch(&mut self) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let log = fs::File::create(self.home.join("brain.log")).expect("brain log");
        let mut cmd = Command::new(&self.python);
        cmd.args(["-m", "freefall.cli", "serve", "--port", &self.port.to_string()])
            .current_dir(root)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("FREEFALL_DECIDER", "fake")
            .env("FREEFALL_STT", "fake:search")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log);
        for key in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
            "OPENROUTER_API_KEY",
        ] {
            cmd.env_remove(key);
        }
        cmd.env_remove("FREEFALL_OWNER_TOKEN");
        if let Some(token) = &self.token {
            cmd.env("FREEFALL_OWNER_TOKEN", token);
        }
        if self.script {
            cmd.env("FREEFALL_PROVIDER", "fake:script")
                .env("FREEFALL_FAKE_SCRIPT_FILE", self.home.join("script.txt"));
        } else {
            cmd.env("FREEFALL_PROVIDER", "fake:demo");
        }
        let mut child = cmd.spawn().expect("start the brain");
        let deadline = Instant::now() + WAIT;
        while TcpStream::connect(("127.0.0.1", self.port)).is_err() {
            if let Ok(Some(status)) = child.try_wait() {
                panic!("the brain exited ({status}): {}", self.log());
            }
            assert!(Instant::now() < deadline, "the brain did not listen: {}", self.log());
            thread::sleep(Duration::from_millis(50));
        }
        self.child = Some(child);
    }

    /// Dies at once, mid-task (SIGKILL on Unix).
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.home.join("brain.log")).unwrap_or_default()
    }
}

impl Drop for Brain {
    fn drop(&mut self) {
        self.kill();
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().expect("addr").port()
}

// ------------------------------------------------------------------ Send fakes

/// A fixture-frame source that counts its grabs (core's fake is not `Send`).
/// With an owner it is that app's stream: one window, frames from it.
struct TestCapture {
    grabs: Arc<AtomicUsize>,
    owner: Option<TargetBinding>,
}

impl TestCapture {
    fn source(owner: Option<TargetBinding>) -> (Box<dyn Capture + Send>, Arc<AtomicUsize>) {
        let grabs = Arc::new(AtomicUsize::new(0));
        let capture = TestCapture {
            grabs: grabs.clone(),
            owner,
        };
        (Box::new(capture), grabs)
    }
}

impl Capture for TestCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        vec![DisplayInfo {
            id: 1,
            width_pt: 1280.0,
            height_pt: 800.0,
            scale: 1.0,
            origin: [0.0, 0.0],
        }]
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        (display == 1).then_some([0.0, 0.0, 1280.0, 800.0])
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.owner
            .map(|owner| WindowInfo {
                owner,
                rect: [100.0, 100.0, 800.0, 500.0],
                on_screen: true,
            })
            .into_iter()
            .collect()
    }
    fn grab(&mut self, _display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        self.grabs.fetch_add(1, Ordering::SeqCst);
        Ok(Frame {
            jpeg: FIXTURE_JPEG.to_vec(),
            width: FIXTURE_SIZE[0],
            height: FIXTURE_SIZE[1],
            owner: if plan.keep.is_some() { self.owner } else { None },
        })
    }
}

/// Records posts and the keys the agent holds, like core's FakeInput, but `Send`.
#[derive(Clone, Default)]
struct Recorder {
    posted: Arc<Mutex<Vec<(Mode, PlannedEvent)>>>,
    held: Arc<Mutex<Held>>,
    released: Arc<Mutex<Vec<Vec<String>>>>,
}

impl Recorder {
    fn posted(&self) -> Vec<(Mode, PlannedEvent)> {
        self.posted.lock().expect("posted").clone()
    }
    fn held(&self) -> Vec<String> {
        self.held.lock().expect("held").names()
    }
    fn released(&self) -> Vec<Vec<String>> {
        self.released.lock().expect("released").clone()
    }
}

impl Input for Recorder {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn post(&mut self, events: &[PlannedEvent], mode: Mode, _: Option<TargetBinding>) -> Result<&'static str, String> {
        for e in events {
            self.posted.lock().expect("posted").push((mode, e.clone()));
            self.held.lock().expect("held").apply(e);
        }
        Ok("pid-events")
    }
    fn held(&self) -> Vec<String> {
        Recorder::held(self)
    }
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        let mut held = self.held.lock().expect("held");
        let names = held.names();
        held.clear();
        self.released.lock().expect("released").push(names.clone());
        Ok(names)
    }
}

// ------------------------------------------------------------------ the tray

/// What the GUI thread keeps: the coordinator, the lease, the one OS input.
struct Tray {
    coordinator: Coordinator,
    lease: Arc<Mutex<Lease>>,
    input: SharedInput,
    recorder: Recorder,
}

impl Tray {
    fn new(mode: Mode) -> Tray {
        let recorder = Recorder::default();
        Tray {
            coordinator: Coordinator::new(mode),
            lease: Arc::new(Mutex::new(Lease::new())),
            input: shared_input(Box::new(recorder.clone())),
            recorder,
        }
    }

    fn spawn(
        &self,
        id: AssistantId,
        cfg: ClientConfig,
        url: impl Into<BrainUrl>,
        capture: &Arc<SharedCapture>,
    ) -> AssistantHandle {
        let app = cfg.scope.binding();
        let backends = leased_backends(id, capture.clone(), self.input.clone(), self.lease.clone(), own(app));
        AssistantHandle::spawn(id, cfg, url, backends)
    }

    fn grant(&self, id: AssistantId, mode: Mode, app: Option<TargetBinding>) -> LeaseDecision {
        self.lease.lock().expect("lease").request(id, mode, app)
    }

    fn holds(&self, id: AssistantId, mode: Mode, app: Option<TargetBinding>) -> bool {
        self.lease.lock().expect("lease").allows(id, mode, app)
    }

    fn state(&self, id: AssistantId) -> AssistantState {
        self.coordinator.assistant(id).expect("open").state()
    }

    /// Wait for an event matching `want`, applying every event to the
    /// coordinator and the lease on the way, as the GUI thread does.
    fn until(&mut self, a: &AssistantHandle, mut want: impl FnMut(&AssistantEvent) -> bool) -> Event {
        let deadline = Instant::now() + WAIT;
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(event) = a.events().recv_timeout(left) else {
                panic!("assistant {} timed out; saw {seen:?}", a.id().0);
            };
            let outcome = on_event(a, &event, &mut self.coordinator, &self.lease, now());
            if outcome == Outcome::Applied && want(&event.event) {
                return event;
            }
            assert!(
                !matches!(outcome, Outcome::RunNext(_)),
                "no test queues behind a running task here"
            );
            seen.push(event.event);
        }
    }

    /// Wait for the task to end; returns whether it failed and everything said.
    fn finish(&mut self, a: &AssistantHandle) -> (bool, Vec<AssistantEvent>) {
        let mut seen = Vec::new();
        let end = self.until(a, |e| {
            seen.push(e.clone());
            matches!(e, AssistantEvent::Finished { .. })
        });
        let AssistantEvent::Finished { failed } = end.event else {
            unreachable!()
        };
        (failed, seen)
    }
}

fn now() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// The assistant's own accessibility and process probe, made on its thread.
fn own(app: Option<TargetBinding>) -> impl FnMut() -> (Box<dyn Accessibility>, Box<dyn ProcessProbe>) + Send {
    move || {
        let probe = FakeProbe::default();
        if let Some(app) = app {
            probe.alive.borrow_mut().insert(app.pid, app.start_time);
        }
        (Box::new(FakeAccessibility::default()), Box::new(probe))
    }
}

fn config(mode: Mode, app: Option<TargetBinding>) -> ClientConfig {
    let mut cfg = ClientConfig::new(&format!("freefall-tray/{}", env!("CARGO_PKG_VERSION")));
    cfg.platform = Some("linux".into());
    cfg.confirm = ConfirmPolicy::Ask;
    cfg.mode = mode;
    if let Some(binding) = app {
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding,
            name: "FixtureApp".into(),
        };
    }
    cfg
}

fn said(events: &[AssistantEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            AssistantEvent::Say(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The task ids and titles an assistant's session reported.
fn tasks(events: &[AssistantEvent]) -> Vec<(String, String)> {
    let mut seen: Vec<(String, String)> = events
        .iter()
        .filter_map(|e| match e {
            AssistantEvent::Task(t) => Some((t.task_id.to_string(), t.title.clone())),
            _ => None,
        })
        .collect();
    seen.dedup();
    seen
}

fn connected(e: &AssistantEvent) -> bool {
    *e == AssistantEvent::Connected
}

/// Tick windows from `start` to `end`: at most one grab each.
fn ticks_between(start: Instant, end: Instant) -> usize {
    let mut windows = 1;
    let mut at = next_tick(start);
    while at <= end {
        windows += 1;
        at = next_tick(at);
    }
    windows
}

/// Sleep until just after a tick starts, so requests sent now share it.
fn start_of_a_tick() {
    thread::sleep(next_tick(Instant::now()) - Instant::now() + Duration::from_millis(5));
}

// ------------------------------------------------------------------ real brain

#[test]
fn three_assistants_run_dry_runs_at_once() {
    let Some(brain) = Brain::start(None) else { return };
    let mut tray = Tray::new(Mode::DryRun);
    let (source, _grabs) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(source);
    assert_eq!(
        tray.coordinator.route("show me a dry run", None, now()),
        Route::Run(FIRST, "show me a dry run".into())
    );
    let second = tray.coordinator.route("meanwhile show me a dry run", None, now());
    let third = tray.coordinator.route("meanwhile, show me a dry run", None, now());
    assert_eq!(second, Route::Open(SECOND, "show me a dry run".into()));
    assert_eq!(third, Route::Open(THIRD, "show me a dry run".into()));
    let all: Vec<AssistantHandle> = [FIRST, SECOND, THIRD]
        .into_iter()
        .map(|id| tray.spawn(id, config(Mode::DryRun, None), &brain.url(), &screen))
        .collect();
    for a in &all {
        tray.until(a, connected);
    }
    for a in &all {
        a.send_text("show me a dry run");
    }
    let mut ids = HashSet::new();
    for a in &all {
        let (failed, seen) = tray.finish(a);
        assert!(!failed, "{seen:?}");
        assert!(said(&seen).iter().any(|s| s.contains("dry run")), "{seen:?}");
        // Its own session: the only task it ever heard of is its own.
        let heard = tasks(&seen);
        assert_eq!(heard.len(), 1, "{seen:?}");
        assert_eq!(heard[0].1, "show me a dry run");
        assert!(ids.insert(heard[0].0.clone()), "ids are one brain's, never shared");
        assert_eq!(tray.state(a.id()), AssistantState::Completed);
    }
    assert!(tray.recorder.posted().is_empty(), "a dry run posts nothing");
}

#[test]
fn one_grab_feeds_every_assistant() {
    let Some(brain) = Brain::start(None) else { return };
    let mut tray = Tray::new(Mode::DryRun);
    let (source, grabs) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(source);
    let asks = Arc::new(AtomicUsize::new(0));
    let all: Vec<AssistantHandle> = [FIRST, SECOND, THIRD]
        .into_iter()
        .map(|id| {
            let mut inner = leased_backends(id, screen.clone(), tray.input.clone(), tray.lease.clone(), own(None));
            let asks = asks.clone();
            // Count what each assistant asks the shared stream for.
            let counted: MakeBackends = Box::new(move || {
                let b = inner();
                Backends {
                    capture: Box::new(Asking(b.capture, asks.clone())),
                    ..b
                }
            });
            AssistantHandle::spawn(id, config(Mode::DryRun, None), &brain.url(), counted)
        })
        .collect();
    for a in &all {
        tray.until(a, connected);
    }
    start_of_a_tick();
    let start = Instant::now();
    for a in &all {
        a.send_text("show me a dry run");
    }
    for a in &all {
        let (failed, seen) = tray.finish(a);
        assert!(!failed, "{seen:?}");
    }
    let (asks, grabs) = (asks.load(Ordering::SeqCst), grabs.load(Ordering::SeqCst));
    assert!(asks >= 3, "every assistant sent frames: {asks}");
    assert!(
        grabs < asks,
        "assistants shared frames: {grabs} grabs for {asks} frames"
    );
    assert!(
        grabs <= ticks_between(start, Instant::now()),
        "at most one grab per tick: {grabs} grabs"
    );
}

/// Counts the frames one assistant asks for.
struct Asking(Box<dyn Capture>, Arc<AtomicUsize>);

impl Capture for Asking {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.0.displays()
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.0.display_bounds(display)
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.0.windows()
    }
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.grab(display, plan)
    }
}

/// The pill's Yes and No reach the brain; an answer after the pill is gone
/// (the pill's own expiry, Task 11, answers No) changes nothing.
#[test]
fn confirm_round_trip_both_ways_and_late_answers() {
    let Some(brain) = Brain::start(Some(ASKS)) else { return };
    let mut tray = Tray::new(Mode::Background);
    let (source, _) = TestCapture::source(Some(APP));
    let stream = SharedCapture::for_app(source, APP);
    let a = tray.spawn(FIRST, config(Mode::Background, Some(APP)), &brain.url(), &stream);
    tray.until(&a, connected);

    let pill = |tray: &mut Tray| {
        assert_eq!(
            tray.coordinator.route("delete it", None, now()),
            Route::Run(FIRST, "delete it".into())
        );
        assert_eq!(tray.grant(FIRST, Mode::Background, Some(APP)), LeaseDecision::Granted);
        a.send_text("delete it");
        let event = tray.until(&a, |e| matches!(e, AssistantEvent::Confirm(_)));
        assert_eq!(tray.state(FIRST), AssistantState::WaitingForApproval);
        let AssistantEvent::Confirm(request) = event.event else {
            unreachable!()
        };
        request
    };

    // Yes: the step runs on the bound app.
    let request = pill(&mut tray);
    assert!(request.summary.contains("shift+del"), "{request:?}");
    a.answer_confirm(&request.confirm_id, true);
    tray.until(&a, |e| *e == AssistantEvent::Answered { approved: true });
    assert_eq!(
        tray.state(FIRST),
        AssistantState::Running,
        "runs on once the brain has the Yes"
    );
    let (failed, seen) = tray.finish(&a);
    assert!(!failed, "{seen:?}");
    assert_eq!(tray.state(FIRST), AssistantState::Completed);
    let posted = tray.recorder.posted();
    assert!(
        !posted.is_empty() && posted.iter().all(|(m, _)| *m == Mode::Background),
        "{posted:?}"
    );
    assert!(
        !tray.holds(FIRST, Mode::Background, Some(APP)),
        "the grant ends with the task"
    );

    // No: nothing runs, the task ends as failed.
    let request = pill(&mut tray);
    a.answer_confirm(&request.confirm_id, false);
    let (failed, seen) = tray.finish(&a);
    assert!(failed);
    assert!(seen.contains(&AssistantEvent::Answered { approved: false }), "{seen:?}");
    assert_eq!(tray.state(FIRST), AssistantState::Failed);
    assert_eq!(tray.recorder.posted(), posted, "a No posts nothing");

    // The pill's No (its expiry sends one), then a late Yes: dropped, and it
    // does not set the card running again.
    let request = pill(&mut tray);
    assert!(
        request.countdown_s >= 10.0,
        "the default 10 s fits the brain's {}",
        request.countdown_s
    );
    a.answer_confirm(&request.confirm_id, false);
    a.answer_confirm(&request.confirm_id, true);
    let (failed, seen) = tray.finish(&a);
    assert!(failed);
    assert!(!seen.contains(&AssistantEvent::Answered { approved: true }), "{seen:?}");
    assert_eq!(tray.state(FIRST), AssistantState::Failed);
    assert_eq!(tray.recorder.posted(), posted, "the late Yes posted nothing");
}

#[test]
fn two_assistants_on_one_app_share_its_stream() {
    let Some(brain) = Brain::start(None) else { return };
    let mut tray = Tray::new(Mode::DryRun);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let sources: Arc<Mutex<HashMap<Option<TargetBinding>, Arc<AtomicUsize>>>> = Arc::default();
    let (log, counts) = (opened.clone(), sources.clone());
    let mut captures = Captures::new(Box::new(move |app, _name| {
        log.lock().expect("log").push(app);
        let (source, grabs) = TestCapture::source(app);
        counts.lock().expect("counts").insert(app, grabs);
        Ok(source)
    }));
    let on_app = captures.get(Some(APP)).expect("app stream");
    let first = tray.spawn(FIRST, config(Mode::DryRun, Some(APP)), &brain.url(), &on_app);
    let second = tray.spawn(
        SECOND,
        config(Mode::DryRun, Some(APP)),
        &brain.url(),
        &captures.get(Some(APP)).expect("app stream"),
    );
    let screen = captures.get(None).expect("screen stream");
    let third = tray.spawn(THIRD, config(Mode::DryRun, None), &brain.url(), &screen);
    assert_eq!(
        *opened.lock().expect("log"),
        [Some(APP), None],
        "one stream per app, not per assistant"
    );
    for a in [&first, &second, &third] {
        tray.until(a, connected);
    }
    tray.coordinator.route("show me a dry run", None, now());
    tray.coordinator.route("meanwhile show me a dry run", None, now());
    start_of_a_tick();
    let start = Instant::now();
    first.send_text("show me a dry run");
    second.send_text("show me a dry run");
    for a in [&first, &second] {
        let (failed, seen) = tray.finish(a);
        assert!(!failed, "{seen:?}");
    }
    let grabs = |app| sources.lock().expect("counts")[&app].load(Ordering::SeqCst);
    assert!(grabs(Some(APP)) >= 1);
    assert!(
        grabs(Some(APP)) <= ticks_between(start, Instant::now()),
        "one grab per tick for both"
    );
    assert_eq!(grabs(None), 0, "the idle full screen assistant grabbed nothing");
}

#[test]
fn brain_restart_reconnects_and_clears_pills_and_lease() {
    let script = "hold shift\npress shift+del\nrelease shift\ndone \"deleted\"\n";
    let Some(mut brain) = Brain::start(Some(script)) else {
        return;
    };
    let mut tray = Tray::new(Mode::Background);
    let (source, _) = TestCapture::source(Some(APP));
    let stream = SharedCapture::for_app(source, APP);
    let (screen_source, _) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(screen_source);
    let first = tray.spawn(FIRST, config(Mode::Background, Some(APP)), &brain.url(), &stream);
    let second = tray.spawn(SECOND, config(Mode::DryRun, None), &brain.url(), &screen);
    tray.until(&first, connected);
    tray.until(&second, connected);

    tray.coordinator.route("delete it", None, now());
    assert_eq!(tray.grant(FIRST, Mode::Background, Some(APP)), LeaseDecision::Granted);
    first.send_text("delete it");
    let AssistantEvent::Confirm(pill) = tray.until(&first, |e| matches!(e, AssistantEvent::Confirm(_))).event else {
        unreachable!()
    };
    assert_eq!(
        tray.recorder.held(),
        ["shift"],
        "the agent holds shift while the pill is up"
    );

    brain.kill();
    for a in [&first, &second] {
        tray.until(a, |e| *e == AssistantEvent::Disconnected);
    }
    assert_eq!(
        tray.state(FIRST),
        AssistantState::Failed,
        "the task died with the brain"
    );
    assert!(!tray.holds(FIRST, Mode::Background, Some(APP)), "the lease is free");
    assert!(tray.recorder.held().is_empty(), "shift was let go of");
    assert!(tray.recorder.released().contains(&vec!["shift".to_string()]));

    brain.launch();
    for a in [&first, &second] {
        tray.until(a, connected);
    }
    // The old pill has nothing to answer: a late Yes posts nothing.
    let posted = tray.recorder.posted();
    first.answer_confirm(&pill.confirm_id, true);
    assert!(first.connected());

    // The new sessions work.
    tray.coordinator.route("meanwhile show me a dry run", None, now());
    second.send_text("show me a dry run");
    let (failed, seen) = tray.finish(&second);
    assert!(!failed, "{seen:?}");
    assert_eq!(tray.recorder.posted(), posted);
    assert!(tray.recorder.held().is_empty());
    // By now the late answer was read and dropped: nothing came back for it.
    while let Ok(event) = first.events().try_recv() {
        assert!(!matches!(event.event, AssistantEvent::Answered { .. }), "{event:?}");
    }
    assert_eq!(
        tray.state(FIRST),
        AssistantState::Failed,
        "a stale answer starts nothing"
    );
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn every_assistant_proves_the_owner_token_and_follows_a_new_one() {
    let Some(mut brain) = Brain::start_owned(None, Some(TOKEN)) else {
        return;
    };
    let mut tray = Tray::new(Mode::DryRun);
    let (source, _) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(source);
    let owned = BrainUrl::owned(&brain.url(), TOKEN);
    let all: Vec<AssistantHandle> = [FIRST, SECOND]
        .into_iter()
        .map(|id| tray.spawn(id, config(Mode::DryRun, None), owned.clone(), &screen))
        .collect();
    for a in &all {
        tray.until(a, connected);
    }
    // One without the token is told why, once, and never connected.
    let stranger = tray.spawn(THIRD, config(Mode::DryRun, None), &brain.url(), &screen);
    tray.until(
        &stranger,
        |e| matches!(e, AssistantEvent::Error(why) if why.starts_with("another Falling Fast is running")),
    );
    tray.until(&stranger, |e| *e == AssistantEvent::Disconnected);
    thread::sleep(Duration::from_millis(1200));
    assert!(stranger.events().try_recv().is_err(), "said once, though it retries");

    // The app restarts its brain: a new token, for every assistant.
    let next: String = TOKEN.chars().rev().collect();
    brain.kill();
    for a in &all {
        tray.until(a, |e| *e == AssistantEvent::Disconnected);
    }
    brain.token = Some(next.clone());
    owned.set_token(Some(next));
    brain.launch();
    for a in &all {
        tray.until(a, connected);
    }

    // A brain that cannot prove the token gets no session, whatever it answers.
    brain.kill();
    brain.token = None;
    for a in &all {
        tray.until(a, |e| *e == AssistantEvent::Disconnected);
    }
    brain.launch();
    tray.until(
        &all[0],
        |e| matches!(e, AssistantEvent::Error(why) if why.starts_with("brain not verified")),
    );
    assert!(!all[0].connected());
}

/// The whole way: the supervisor's token reaches a real brain, the assistant
/// proves it, and both follow a restart.
#[cfg(unix)]
#[test]
fn the_supervisors_own_brain_serves_its_assistants_across_a_restart() {
    let Some(python) = std::env::var("FREEFALL_PYTHON").ok().filter(|p| !p.is_empty()) else {
        eprintln!("skipped: set FREEFALL_PYTHON to a Python with the brain installed");
        return;
    };
    let port = free_port();
    let home = PathBuf::from(format!("/tmp/ff-tray-own-{}-{port}", std::process::id()));
    fs::create_dir_all(&home).expect("brain home");
    let home_env = format!("HOME={}", home.display());
    let command = ["env", &home_env, &python, "-m", "freefall.cli"].map(str::to_string);
    let mut brain = BrainSupervisor::new(Secrets::in_memory())
        .with_command(command.to_vec())
        .with_port(port)
        .with_log_path(home.join("brain.log"))
        .with_start_timeout(WAIT);
    let demo = Settings {
        provider: "Demo".into(),
        ..Settings::default()
    };
    let url = brain.ensure(&demo).expect("the brain starts");
    let mut tray = Tray::new(Mode::DryRun);
    let (source, _) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(source);
    let a = tray.spawn(FIRST, config(Mode::DryRun, None), url.clone(), &screen);
    tray.until(&a, connected);
    let stranger = tray.spawn(SECOND, config(Mode::DryRun, None), url.as_str(), &screen);
    tray.until(&stranger, |e| *e == AssistantEvent::Disconnected);

    brain.restart(&demo).expect("the brain starts again");
    tray.until(&a, |e| *e == AssistantEvent::Disconnected);
    tray.until(&a, connected);
    drop((a, stranger));
    brain.stop();
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn proven_assistants_that_share_input_are_one_agent_for_the_acting_lock() {
    for shared in [true, false] {
        let Some(brain) = Brain::start_owned(Some(ASKS), Some(TOKEN)) else {
            return;
        };
        let owned = BrainUrl::owned(&brain.url(), TOKEN);
        let mut tray = Tray::new(Mode::Background);
        let (source, _) = TestCapture::source(Some(APP));
        let stream = SharedCapture::for_app(source, APP);
        let mut cfg = config(Mode::Background, Some(APP));
        cfg.shared_acting = shared;
        let first = tray.spawn(FIRST, cfg.clone(), owned.clone(), &stream);
        let second = tray.spawn(SECOND, cfg, owned.clone(), &stream);
        tray.until(&first, connected);
        tray.until(&second, connected);
        // FIRST's task waits at its pill, so its run still holds the lock.
        tray.coordinator.route("delete it", None, now());
        first.send_text("delete it");
        tray.until(&first, |e| matches!(e, AssistantEvent::Confirm(_)));
        tray.coordinator.route("meanwhile delete that", None, now());
        second.send_text("delete that");
        if shared {
            tray.until(&second, |e| matches!(e, AssistantEvent::Confirm(_)));
        } else {
            // Refused in the brain's own words, and the card ends as failed.
            let (failed, seen) = tray.finish(&second);
            assert!(failed);
            assert!(
                seen.iter().any(
                    |e| matches!(e, AssistantEvent::Error(why) if why.contains("agent is acting on this computer"))
                ),
                "{seen:?}"
            );
        }
    }
}

#[test]
fn no_grabs_while_idle() {
    let Some(brain) = Brain::start(None) else { return };
    let mut tray = Tray::new(Mode::DryRun);
    let (source, grabs) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(source);
    let all: Vec<AssistantHandle> = [FIRST, SECOND, THIRD]
        .into_iter()
        .map(|id| tray.spawn(id, config(Mode::DryRun, None), &brain.url(), &screen))
        .collect();
    for a in &all {
        tray.until(a, connected);
    }
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(grabs.load(Ordering::SeqCst), 0, "connected and idle: nothing grabbed");
    tray.coordinator.route("show me a dry run", None, now());
    all[0].send_text("show me a dry run");
    let (failed, _) = tray.finish(&all[0]);
    assert!(!failed);
    let after_task = grabs.load(Ordering::SeqCst);
    assert!(after_task >= 1, "a running task gets frames");
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(grabs.load(Ordering::SeqCst), after_task, "done: nothing grabbed again");
}

// ------------------------------------------------------------------ stops (scripted brain)

/// A brain on the wire that opens sessions, and on a request has the client
/// hold shift and then asks for approval. It records every client message.
struct WireBrain {
    url: String,
    /// Per session, in order: the client's messages.
    log: Arc<Mutex<Vec<Vec<Value>>>>,
}

impl WireBrain {
    fn start() -> WireBrain {
        Self::listen(TcpListener::bind("127.0.0.1:0").expect("bind"))
    }

    fn listen(listener: TcpListener) -> WireBrain {
        let url = format!("ws://{}/v1/session", listener.local_addr().expect("addr"));
        let log: Arc<Mutex<Vec<Vec<Value>>>> = Arc::default();
        let sessions = log.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = sessions.clone();
                thread::spawn(move || serve(stream, log));
            }
        });
        WireBrain { url, log }
    }

    fn sessions(&self) -> Vec<Vec<Value>> {
        self.log.lock().expect("log").clone()
    }

    /// The types of session `n`'s messages, with their data.
    fn kinds(&self, n: usize) -> Vec<(String, Value)> {
        self.sessions()
            .get(n)
            .map(|m| {
                m.iter()
                    .map(|e| (e["type"].as_str().unwrap_or("").to_string(), e["data"].clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn wait_for(&self, what: &str, mut ok: impl FnMut(&WireBrain) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !ok(self) {
            assert!(Instant::now() < deadline, "{what}: {:#?}", self.sessions());
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn serve(stream: TcpStream, log: Arc<Mutex<Vec<Vec<Value>>>>) {
    let Ok(mut ws) = tungstenite::accept(stream) else {
        return;
    };
    let n = {
        let mut sessions = log.lock().expect("log");
        sessions.push(Vec::new());
        sessions.len()
    };
    let session = format!("s_{n}");
    let mut frame = 0;
    let send = |ws: &mut tungstenite::WebSocket<TcpStream>, kind: &str, data: Value| {
        let env = json!({"type": kind, "id": "e", "session": session, "ts": 1.0, "data": data});
        ws.send(tungstenite::Message::text(env.to_string()))
    };
    loop {
        let text = match ws.read() {
            Ok(tungstenite::Message::Text(t)) => t.as_str().to_string(),
            Ok(tungstenite::Message::Binary(_)) => continue,
            Ok(_) => continue,
            Err(_) => return,
        };
        let Ok(event) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        log.lock().expect("log")[n - 1].push(event.clone());
        let reply = match event["type"].as_str() {
            Some("session.create") => send(
                &mut ws,
                "session.created",
                // `routines` and fields to come are no reason to drop the brain.
                json!({"session": format!("s_{n}"), "brain": "wire", "routines": true, "later": {"x": 1}}),
            ),
            Some("media.frame.meta") => {
                frame = event["data"]["seq"].as_u64().unwrap_or(0);
                Ok(())
            }
            Some("input.text.append") if event["data"]["text"] == "wait, then press b" => send(
                &mut ws,
                "computer.commands",
                json!({"cmds": [
                    {"cmd_id": "c1", "line": "hold shift", "seq": frame},
                    {"cmd_id": "c2", "line": "wait 150"},
                    {"cmd_id": "c3", "line": "press b", "seq": frame},
                ]}),
            ),
            Some("input.text.append") if event["data"]["text"] == "no home" => {
                let task = |state| json!({"task_id": 1, "state": state, "title": "no home", "notes": []});
                send(&mut ws, "task.updated", task("active"))
                    .and_then(|()| {
                        let refused =
                            json!({"code": "acting_lock", "message": "Freefall cannot create its acting lock"});
                        send(&mut ws, "error", refused)
                    })
                    .and_then(|()| send(&mut ws, "task.updated", task("stopped")))
            }
            Some("input.audio.end") => send(
                &mut ws,
                "error",
                json!({"code": "audio", "message": "No speech key. See Settings.", "speech_fallback": true}),
            ),
            Some("input.text.append") => send(
                &mut ws,
                "computer.commands",
                json!({"cmds": [{"cmd_id": "c1", "line": "hold shift", "seq": frame}]}),
            )
            .and_then(|()| {
                send(
                    &mut ws,
                    "confirm.request",
                    json!({"confirm_id": format!("k{n}"), "summary": "delete", "countdown_s": 60.0}),
                )
            }),
            _ => Ok(()),
        };
        if reply.is_err() {
            return;
        }
    }
}

/// FIRST holds the Background lease on APP, holds shift and shows a pill,
/// with a request queued behind it; SECOND waits for the same app.
fn pill_with_a_queue_behind(tray: &mut Tray, brain: &WireBrain) -> (AssistantHandle, AssistantHandle, String) {
    let (source, _) = TestCapture::source(Some(APP));
    let stream = SharedCapture::for_app(source, APP);
    let first = tray.spawn(FIRST, config(Mode::Background, Some(APP)), &brain.url, &stream);
    let second = tray.spawn(SECOND, config(Mode::Background, Some(APP)), &brain.url, &stream);
    tray.until(&first, connected);
    tray.until(&second, connected);
    assert_eq!(
        tray.coordinator.route("delete it", None, now()),
        Route::Run(FIRST, "delete it".into())
    );
    assert_eq!(tray.grant(FIRST, Mode::Background, Some(APP)), LeaseDecision::Granted);
    first.send_text("delete it");
    let AssistantEvent::Confirm(pill) = tray.until(&first, |e| matches!(e, AssistantEvent::Confirm(_))).event else {
        unreachable!()
    };
    assert_eq!(tray.state(FIRST), AssistantState::WaitingForApproval);
    assert_eq!(tray.recorder.held(), ["shift"]);
    assert_eq!(
        tray.coordinator.route("and then empty the trash", None, now()),
        Route::Queue(FIRST, 1)
    );
    assert_eq!(
        tray.coordinator.route("meanwhile tidy it", None, now()),
        Route::Open(SECOND, "tidy it".into())
    );
    assert!(matches!(
        tray.grant(SECOND, Mode::Background, Some(APP)),
        LeaseDecision::Wait(_)
    ));
    (first, second, pill.confirm_id)
}

/// The session that got the pill saw Esc twice (a NACK), then the pill answered No.
fn nack_then_no(brain: &WireBrain, confirm_id: &str) -> bool {
    (0..brain.sessions().len()).any(|n| {
        let kinds = brain.kinds(n);
        let nack = kinds
            .iter()
            .position(|(k, d)| k == "computer.input.nack" && d["scope"] == "escape");
        let no = kinds
            .iter()
            .position(|(k, d)| k == "confirm.reply" && d["confirm_id"] == confirm_id && d["approved"] == false);
        matches!((nack, no), (Some(a), Some(b)) if a < b)
    })
}

/// Every client message of one type, across sessions.
fn all_of(brain: &WireBrain, kind: &str) -> Vec<Value> {
    (0..brain.sessions().len())
        .flat_map(|n| brain.kinds(n))
        .filter(|(k, _)| k == kind)
        .map(|(_, d)| d)
        .collect()
}

#[test]
fn stop_everything_during_a_pill_answers_no_and_clears_queues() {
    let brain = WireBrain::start();
    let mut tray = Tray::new(Mode::Background);
    let (first, second, pill) = pill_with_a_queue_behind(&mut tray, &brain);

    // Esc twice in the tray, or Super+Esc on Wayland.
    let all = [first, second];
    stop_everything(&all, &mut tray.coordinator, &tray.lease, now());
    for id in [FIRST, SECOND] {
        assert_eq!(tray.state(id), AssistantState::Cancelled);
        assert_eq!(tray.coordinator.assistant(id).expect("open").queued(), 0);
        assert_eq!(tray.coordinator.finished(id, now()), None, "nothing queued runs");
        assert!(!tray.holds(id, Mode::Background, Some(APP)), "nobody holds input");
    }
    brain.wait_for("Esc twice, then the pill answered No", |b| nack_then_no(b, &pill));
    let [first, _second] = all;
    // The stopped session is replaced by a fresh one.
    tray.until(&first, connected);
    assert!(tray.recorder.held().is_empty(), "shift was let go of");
    // The idle one was not stopped on the wire: one NACK, and its session stays.
    assert_eq!(all_of(&brain, "computer.input.nack").len(), 1);
    assert_eq!(
        brain.sessions().len(),
        3,
        "two sessions, then the stopped one's fresh one"
    );
    // A late Yes from the pill goes nowhere.
    first.answer_confirm(&pill, true);
    assert_eq!(tray.state(FIRST), AssistantState::Cancelled);
    thread::sleep(Duration::from_millis(200));
    let replies = all_of(&brain, "confirm.reply");
    assert_eq!(replies, [json!({"confirm_id": pill, "approved": false})], "never a Yes");
}

#[test]
fn stopping_one_assistant_answers_its_pill_no_and_frees_its_grant() {
    let brain = WireBrain::start();
    let mut tray = Tray::new(Mode::Background);
    let (first, _second, pill) = pill_with_a_queue_behind(&mut tray, &brain);

    first.stop(&mut tray.coordinator, &tray.lease, now());
    assert_eq!(tray.state(FIRST), AssistantState::Cancelled);
    assert_eq!(tray.coordinator.assistant(FIRST).expect("open").queued(), 0);
    assert!(!tray.holds(FIRST, Mode::Background, Some(APP)));
    brain.wait_for("Esc twice, then the pill answered No", |b| nack_then_no(b, &pill));
    tray.until(&first, connected);
    assert!(tray.recorder.held().is_empty(), "shift was let go of");
    // The other assistant was not stopped, and now gets the app.
    assert_eq!(tray.state(SECOND), AssistantState::Running);
    assert_eq!(tray.grant(SECOND, Mode::Background, Some(APP)), LeaseDecision::Granted);
}

#[test]
fn stale_events_after_a_stop_or_a_reused_id_change_nothing() {
    let brain = WireBrain::start();
    let mut tray = Tray::new(Mode::Background);
    let (first, second, _pill) = pill_with_a_queue_behind(&mut tray, &brain);
    // Events the thread sent before it saw the stop arrive after it.
    let old = Event {
        generation: first.generation(),
        event: AssistantEvent::Finished { failed: false },
    };
    first.stop(&mut tray.coordinator, &tray.lease, now());
    // The next request runs; the old task's late "done" must not end it.
    assert_eq!(
        tray.coordinator.route("again", Some(FIRST), now()),
        Route::Run(FIRST, "again".into())
    );
    assert_eq!(
        on_event(&first, &old, &mut tray.coordinator, &tray.lease, now()),
        Outcome::Stale
    );
    assert_eq!(tray.state(FIRST), AssistantState::Running, "a stale done after stop");

    // SECOND closes; a new assistant takes its id. The old one's events are not the new one's.
    let old_second = Event {
        generation: second.generation(),
        event: AssistantEvent::Finished { failed: false },
    };
    second.close(&tray.lease);
    let (source, _) = TestCapture::source(None);
    let reused = tray.spawn(
        SECOND,
        config(Mode::DryRun, None),
        &brain.url,
        &SharedCapture::full_screen(source),
    );
    assert_eq!(
        on_event(&reused, &old_second, &mut tray.coordinator, &tray.lease, now()),
        Outcome::Stale
    );
    assert_eq!(
        tray.state(SECOND),
        AssistantState::Running,
        "ids 1 and 2 are reused after close"
    );
    tray.until(&reused, connected);
}

#[test]
fn commands_after_a_wait_run_on_time_with_no_word_from_the_brain() {
    let brain = WireBrain::start();
    let mut tray = Tray::new(Mode::Background);
    let (source, _) = TestCapture::source(Some(APP));
    let stream = SharedCapture::for_app(source, APP);
    let a = tray.spawn(FIRST, config(Mode::Background, Some(APP)), &brain.url, &stream);
    tray.until(&a, connected);
    assert_eq!(tray.grant(FIRST, Mode::Background, Some(APP)), LeaseDecision::Granted);
    let sent = Instant::now();
    a.send_text("wait, then press b");
    brain.wait_for("every command answered", |b| {
        all_of(b, "computer.command.results")
            .iter()
            .flat_map(|r| r["results"].as_array().cloned().unwrap_or_default())
            .any(|r| r["cmd_id"] == "c3" && r["ok"] == true)
    });
    let took = sent.elapsed();
    assert!(took >= Duration::from_millis(150) && took < WAIT / 2, "{took:?}");
}

#[test]
fn the_brains_refusals_end_the_task_or_the_utterance_in_its_words() {
    let brain = WireBrain::start();
    let mut tray = Tray::new(Mode::Background);
    let (source, _) = TestCapture::source(Some(APP));
    let stream = SharedCapture::for_app(source, APP);
    let a = tray.spawn(FIRST, config(Mode::Background, Some(APP)), &brain.url, &stream);
    tray.until(&a, connected);
    tray.coordinator.route("no home", None, now());
    a.send_text("no home");
    let (failed, seen) = tray.finish(&a);
    assert!(failed);
    let why = AssistantEvent::Error("Falling Fast cannot create its acting lock".into());
    assert!(seen.contains(&why), "{seen:?}");

    // `speech_fallback` offers Apple's speech, which there is none of here:
    // the utterance ends with the brain's reason, the session goes on.
    a.end_audio(true);
    tray.until(&a, |e| {
        *e == AssistantEvent::AudioFailed("No speech key. See Settings.".into())
    });
    assert!(a.connected());
}

// ------------------------------------------------------------------ a brain that is away

/// Waits for an event on `a` and applies it as the GUI thread does.
fn next_applied(tray: &mut Tray, a: &AssistantHandle) -> (Event, Outcome) {
    let event = a.events().recv_timeout(WAIT).expect("an event");
    let outcome = on_event(a, &event, &mut tray.coordinator, &tray.lease, now());
    (event, outcome)
}

#[test]
fn a_request_while_the_brain_is_away_ends_at_once_and_never_runs_later() {
    let port = free_port();
    let mut tray = Tray::new(Mode::DryRun);
    let (source, _) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(source);
    let a = tray.spawn(
        FIRST,
        config(Mode::DryRun, None),
        &format!("ws://127.0.0.1:{port}/v1/session"),
        &screen,
    );
    let (event, _) = next_applied(&mut tray, &a);
    assert_eq!(event.event, AssistantEvent::Disconnected);
    assert!(!a.connected());

    assert_eq!(
        tray.coordinator.route("show me a dry run", None, now()),
        Route::Run(FIRST, "show me a dry run".into())
    );
    a.send_text("show me a dry run");
    let (event, outcome) = next_applied(&mut tray, &a);
    assert_eq!((event.event, outcome), (AssistantEvent::Disconnected, Outcome::Applied));
    assert_eq!(event.generation, a.generation(), "said again for the request");
    assert_eq!(tray.state(FIRST), AssistantState::Failed, "no card stays Running");

    // The brain comes back: the assistant connects, and the dropped request never goes out.
    let brain = WireBrain::listen(TcpListener::bind(("127.0.0.1", port)).expect("bind"));
    let (event, _) = next_applied(&mut tray, &a);
    assert_eq!(event.event, AssistantEvent::Connected);
    assert!(a.connected());
    thread::sleep(Duration::from_millis(200));
    assert!(
        all_of(&brain, "input.text.append").is_empty(),
        "{:#?}",
        brain.sessions()
    );
}

#[test]
fn connected_and_disconnected_apply_whatever_task_they_came_in() {
    let mut tray = Tray::new(Mode::DryRun);
    let (source, _) = TestCapture::source(None);
    let screen = SharedCapture::full_screen(source);
    let a = tray.spawn(
        FIRST,
        config(Mode::DryRun, None),
        &format!("ws://127.0.0.1:{}/v1/session", free_port()),
        &screen,
    );
    let before = a.generation();
    tray.coordinator.route("show me a dry run", None, now());
    a.send_text("show me a dry run");
    assert!(!a.is_current(before));
    for event in [AssistantEvent::Connected, AssistantEvent::Disconnected] {
        let old = Event {
            generation: before,
            event,
        };
        assert_eq!(
            on_event(&a, &old, &mut tray.coordinator, &tray.lease, now()),
            Outcome::Applied
        );
    }
    assert_eq!(
        tray.state(FIRST),
        AssistantState::Failed,
        "a Disconnected from before the request still ends it"
    );
}
