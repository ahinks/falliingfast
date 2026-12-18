//! The user takes the pointer back from Drive on Wayland.
//!
//! Wayland hides the user's pointer and keys from apps, so the user monitor
//! that stops Drive on Windows and X11 sees nothing there. What an app does
//! see is the screen stream's cursor (the portal's metadata cursor mode):
//! when it is more than 24 px from where Drive last put the pointer, the
//! user moved it, and the assistant holding Drive's lease hears a pointer
//! move from its user monitor, as on the other desktops.
//!
//! [`Pointer`] keeps where Drive last put the pointer ([`Tracked`] records
//! it from every Drive post) and how to read the stream's cursor (set while
//! a stream reports one). A cursor that came in just after Drive moved may
//! be from a frame drawn before the move; such samples wait out
//! [`SETTLE`] before they count.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use freefall_client_core::backend::Input;
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::Mode;
use freefall_client_core::safety::{TAKEOVER_MOVES, UserEvent, UserEventKind};

use crate::coordinator::AssistantId;
use crate::lease::Lease;

/// How far the cursor may be from where Drive put it before the user has it.
pub const THRESHOLD_PX: f64 = 24.0;

/// How long after Drive moves the pointer a cursor sample may still show the
/// old position (a frame drawn before the move).
pub const SETTLE: Duration = Duration::from_millis(250);

/// The user moved the pointer: the cursor is more than 24 px from where the
/// agent last put it. False while the agent has not moved it.
pub fn moved(last_agent: Option<(f64, f64)>, cursor: (f64, f64)) -> bool {
    last_agent.is_some_and(|(x, y)| (cursor.0 - x).hypot(cursor.1 - y) > THRESHOLD_PX)
}

/// A takeover as the session's user monitor reports it. The session counts
/// `TAKEOVER_MOVES` pointer moves within a short window as the user taking
/// over (fewer are a nudge); a cursor 24 px away from Drive's is already
/// that, so the monitor reports them all at once.
pub fn user_moved(t: f64) -> Vec<UserEvent> {
    vec![
        UserEvent {
            kind: UserEventKind::MouseMove,
            tag: 0,
            t,
        };
        TAKEOVER_MOVES
    ]
}

/// Where the stream's cursor was in global points, and when that came.
pub type Sample = ((f64, f64), Instant);

/// Reads the stream's newest cursor sample.
pub type CursorProbe = Box<dyn Fn() -> Option<Sample> + Send>;

#[derive(Default)]
struct State {
    /// Where Drive last put the pointer, and when.
    agent: Option<((f64, f64), Instant)>,
    cursor: Option<CursorProbe>,
}

/// Drive's pointer and the stream's cursor, shared by Drive's input, the
/// capture that reports the cursor and the assistants' user monitors.
#[derive(Default)]
pub struct Pointer {
    state: Mutex<State>,
}

impl Pointer {
    pub fn new() -> Pointer {
        Pointer::default()
    }

    /// The app's one pointer: Drive's input and the Wayland stream report to it.
    pub fn shared() -> Arc<Pointer> {
        static SHARED: OnceLock<Arc<Pointer>> = OnceLock::new();
        SHARED.get_or_init(|| Arc::new(Pointer::new())).clone()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drive put the pointer here (global points).
    pub fn agent_moved(&self, to: (f64, f64)) {
        self.state().agent = Some((to, Instant::now()));
    }

    /// Drive let go of the pointer (its task ended, was stopped or taken
    /// over): where it last put it says nothing about the next task, so the
    /// user moving the pointer meanwhile is no takeover.
    pub fn forget(&self) {
        self.state().agent = None;
    }

    /// Read the cursor through `probe` from now on; None while no stream
    /// reports one (no takeover can be seen then).
    pub fn watch(&self, probe: Option<CursorProbe>) {
        self.state().cursor = probe;
    }

    /// The user moved the pointer away from Drive's since the last ask.
    /// Answers true once per takeover: Drive's position is forgotten until
    /// it moves the pointer again.
    pub fn took_over(&self) -> bool {
        let mut state = self.state();
        let Some((at, moved_at)) = state.agent else {
            return false;
        };
        let Some((cursor, seen)) = state.cursor.as_ref().and_then(|probe| probe()) else {
            return false;
        };
        // A sample from before the move settled says nothing about the user.
        let settled = seen >= moved_at + SETTLE;
        if settled && moved(Some(at), cursor) {
            state.agent = None;
            return true;
        }
        false
    }
}

/// The user monitor's check for one assistant: true when the user took the
/// pointer from it. Only the assistant holding Drive's lease can be
/// interrupted; for every other one the takeover stays for the holder.
pub fn holder_took_over(pointer: &Pointer, lease: &Mutex<Lease>, id: AssistantId) -> bool {
    let holds = lease.lock().is_ok_and(|l| l.allows(id, Mode::Drive, None));
    holds && pointer.took_over()
}

/// Drive's input, recording where each Drive post leaves the pointer.
pub struct Tracked {
    inner: Box<dyn Input + Send>,
    pointer: Arc<Pointer>,
}

impl Tracked {
    pub fn new(inner: Box<dyn Input + Send>, pointer: Arc<Pointer>) -> Tracked {
        Tracked { inner, pointer }
    }
}

impl Input for Tracked {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        let via = self.inner.post(events, mode, target)?;
        let last_move = events.iter().rev().find_map(|e| match e {
            PlannedEvent::MouseMove { x, y } => Some((*x, *y)),
            _ => None,
        });
        if mode == Mode::Drive
            && let Some(to) = last_move
        {
            self.pointer.agent_moved(to);
        }
        Ok(via)
    }

    fn held(&self) -> Vec<String> {
        self.inner.held()
    }

    /// Core lets go of everything when a task ends, is stopped or the user
    /// takes over: Drive's position goes with it.
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.pointer.forget();
        self.inner.release_all()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use freefall_client_core::backend::Backends;
    use freefall_client_core::fakes;
    use freefall_client_core::safety::ConfirmPolicy;
    use freefall_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
    use freefall_client_core::{Client, ClientConfig};
    use serde_json::{Value, json};

    use super::*;
    use crate::lease::{LeasedInput, shared_input};

    const FIRST: AssistantId = AssistantId(0);
    const SECOND: AssistantId = AssistantId(1);

    /// A stream's cursor the test moves.
    #[derive(Clone)]
    struct Cursor(Arc<Mutex<Option<Sample>>>);

    impl Cursor {
        fn new() -> Cursor {
            Cursor(Arc::new(Mutex::new(None)))
        }
        fn at(&self, x: f64, y: f64, seen: Instant) {
            *self.0.lock().unwrap() = Some(((x, y), seen));
        }
        fn probe(&self) -> CursorProbe {
            let cell = self.0.clone();
            Box::new(move || *cell.lock().unwrap())
        }
    }

    /// Drive's device: posts everything.
    struct Posts;

    impl Input for Posts {
        fn name(&self) -> &'static str {
            "posts"
        }
        fn post(&mut self, _e: &[PlannedEvent], _m: Mode, _t: Option<TargetBinding>) -> Result<&'static str, String> {
            Ok("hid-events")
        }
    }

    struct Brain(MemTransport);

    impl Brain {
        fn say(&mut self, kind: &str, data: Value) {
            let env = json!({"type": kind, "id": "evt_b", "session": "s_1", "ts": 1.0, "data": data});
            self.0.send_text(env.to_string()).expect("client end open");
        }

        /// The next text event from the client, skipping frames.
        fn next(&mut self) -> (String, Value) {
            loop {
                match self.0.recv(Duration::from_millis(200)).expect("open") {
                    Some(Incoming::Text(t)) => {
                        let v: Value = serde_json::from_str(&t).expect("json");
                        return (v["type"].as_str().unwrap_or_default().to_string(), v["data"].clone());
                    }
                    Some(Incoming::Binary(_)) => {}
                    other => panic!("expected an event, got {other:?}"),
                }
            }
        }

        fn expect(&mut self, kind: &str) -> Value {
            let (got, data) = self.next();
            assert_eq!(got, kind, "{data}");
            data
        }
    }

    /// The first assistant drives the fake desktop through the lease and
    /// `Tracked`, its user monitor asking the takeover check as the tray's
    /// assistants do.
    fn driving(pointer: &Arc<Pointer>, lease: &Arc<Mutex<Lease>>) -> (Client<MemTransport>, Brain) {
        let os = shared_input(Box::new(Tracked::new(Box::new(Posts), pointer.clone())));
        let (fake, _) = fakes::backends(None);
        let backends = Backends {
            input: Box::new(LeasedInput::new(os, lease.clone(), FIRST)),
            ..fake
        };
        let (client_end, brain_end) = mem_pair();
        let mut brain = Brain(brain_end);
        let mut cfg = ClientConfig::new("freefall-tray/0.1.0");
        cfg.mode = Mode::Drive;
        cfg.drive_consent = true;
        cfg.confirm = ConfirmPolicy::Ask;
        cfg.platform = Some("linux".into());
        let mut client = Client::new(cfg, client_end, backends);
        let (watched, holder) = (pointer.clone(), lease.clone());
        client.set_user_monitor(Box::new(move || {
            if holder_took_over(&watched, &holder, FIRST) {
                user_moved(0.0)
            } else {
                Vec::new()
            }
        }));
        brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
        client.start(Duration::from_secs(1)).expect("session");
        brain.expect("session.create");
        assert!(client.capture_once().expect("frame"));
        brain.expect("media.frame.meta");
        (client, brain)
    }

    fn clicks(ids: &[&str]) -> Value {
        let cmds: Vec<Value> = ids
            .iter()
            .map(|id| json!({"cmd_id": id, "line": "click 10 10", "frame_seq": 1, "mode": "drive"}))
            .collect();
        json!({ "cmds": cmds })
    }

    #[test]
    fn takeover_past_24px_interrupts() {
        assert!(moved(Some((100.0, 100.0)), (100.0, 125.0)), "25 px away");
        assert!(moved(Some((100.0, 100.0)), (118.0, 118.0)), "25.5 px on a diagonal");
        assert!(!moved(Some((100.0, 100.0)), (100.0, 124.0)), "24 px is still Drive's");
        assert!(!moved(None, (900.0, 900.0)), "Drive has not moved it");

        let pointer = Arc::new(Pointer::new());
        let lease = Arc::new(Mutex::new(Lease::new()));
        lease.lock().unwrap().request(FIRST, Mode::Drive, None);
        let cursor = Cursor::new();
        pointer.watch(Some(cursor.probe()));
        let (mut client, mut brain) = driving(&pointer, &lease);

        brain.say("computer.commands", clicks(&["c1"]));
        client.pump(Duration::from_millis(200)).expect("commands");
        let results = brain.expect("computer.command.results");
        assert_eq!(results["results"][0]["ok"], json!(true), "Drive clicks: {results}");

        // The user moves the pointer 200 px away, after the move settled.
        thread_sleep(SETTLE);
        cursor.at(210.0, 210.0, Instant::now());
        assert!(
            !holder_took_over(&pointer, &lease, SECOND),
            "not the holder: nothing for it"
        );

        // The next batch: the session hears the user first, so it runs nothing.
        brain.say("computer.commands", clicks(&["c2", "c3"]));
        client.pump(Duration::from_millis(200)).expect("commands");
        let nack = brain.expect("computer.input.nack");
        assert_eq!(nack["scope"], json!("user-input"), "{nack}");
        let results = brain.expect("computer.command.results");
        for r in results["results"].as_array().expect("results") {
            assert_eq!(r["ok"], json!(false), "{results}");
            assert!(
                r["error"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("interrupted by the user")
            );
        }
        assert!(!pointer.took_over(), "one takeover is heard once");
    }

    #[test]
    fn own_moves_do_not_interrupt() {
        let pointer = Arc::new(Pointer::new());
        let lease = Arc::new(Mutex::new(Lease::new()));
        lease.lock().unwrap().request(FIRST, Mode::Drive, None);
        let cursor = Cursor::new();
        pointer.watch(Some(cursor.probe()));
        let (mut client, mut brain) = driving(&pointer, &lease);

        // Before Drive moves anything, wherever the cursor is, nobody took over.
        cursor.at(500.0, 500.0, Instant::now());
        assert!(!pointer.took_over());

        brain.say("computer.commands", clicks(&["c1"]));
        client.pump(Duration::from_millis(200)).expect("commands");
        brain.expect("computer.command.results");
        // A frame drawn before the click's move still shows the old place.
        cursor.at(500.0, 500.0, Instant::now());
        assert!(!pointer.took_over(), "a sample from before the move settled");
        // The stream catches up: the cursor is where Drive put it, give or take.
        thread_sleep(SETTLE);
        cursor.at(12.0, 9.0, Instant::now());
        assert!(!pointer.took_over());

        brain.say("computer.commands", clicks(&["c2", "c3"]));
        client.pump(Duration::from_millis(200)).expect("commands");
        let (kind, results) = brain.next();
        assert_eq!(kind, "computer.command.results", "no nack: {results}");
        for r in results["results"].as_array().expect("results") {
            assert_eq!(r["ok"], json!(true), "{results}");
        }

        // No stream reports the cursor: nothing to go on.
        pointer.watch(None);
        assert!(!pointer.took_over());
    }

    #[test]
    fn only_drive_moves_count() {
        let pointer = Arc::new(Pointer::new());
        let mut input = Tracked::new(Box::new(Posts), pointer.clone());
        let cursor = Cursor::new();
        pointer.watch(Some(cursor.probe()));
        let to = |x, y| [PlannedEvent::MouseMove { x, y }];
        input.post(&to(10.0, 10.0), Mode::Background, None).unwrap();
        cursor.at(900.0, 900.0, Instant::now() + SETTLE);
        assert!(!pointer.took_over(), "Background moves no pointer");
        input
            .post(
                &[
                    PlannedEvent::MouseMove { x: 5.0, y: 5.0 },
                    PlannedEvent::MouseMove { x: 40.0, y: 40.0 },
                ],
                Mode::Drive,
                None,
            )
            .unwrap();
        cursor.at(40.0, 60.0, Instant::now() + SETTLE);
        assert!(!pointer.took_over(), "the batch's last move is where the pointer is");
        cursor.at(40.0, 70.0, Instant::now() + SETTLE);
        assert!(pointer.took_over());
    }

    #[test]
    fn a_finished_tasks_position_is_no_takeover_for_the_next() {
        let pointer = Arc::new(Pointer::new());
        let lease = Arc::new(Mutex::new(Lease::new()));
        let os = shared_input(Box::new(Tracked::new(Box::new(Posts), pointer.clone())));
        let mut drive = LeasedInput::new(os, lease.clone(), FIRST);
        let cursor = Cursor::new();
        pointer.watch(Some(cursor.probe()));

        lease.lock().unwrap().request(FIRST, Mode::Drive, None);
        drive
            .post(&[PlannedEvent::MouseMove { x: 10.0, y: 10.0 }], Mode::Drive, None)
            .unwrap();
        // The task ends: core lets go of everything, then the grant goes.
        drive.release_all().unwrap();
        lease.lock().unwrap().release(FIRST);

        // Between tasks the user moves the mouse 200 px.
        cursor.at(210.0, 210.0, Instant::now() + SETTLE);
        // The next Drive task's first check: nobody took anything over.
        lease.lock().unwrap().request(FIRST, Mode::Drive, None);
        assert!(!holder_took_over(&pointer, &lease, FIRST));
    }

    #[test]
    fn a_takeover_is_as_many_moves_as_the_session_needs() {
        use freefall_client_core::safety::{Decision, InputArbiter};
        let mut arbiter = InputArbiter::new();
        let decisions: Vec<Decision> = user_moved(4.0).into_iter().map(|e| arbiter.observe(e, true)).collect();
        assert_eq!(decisions.last(), Some(&Decision::Interrupt));
    }

    fn thread_sleep(d: Duration) {
        std::thread::sleep(d + Duration::from_millis(5));
    }
}
