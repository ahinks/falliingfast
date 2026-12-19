//! The popover's controller (`ui::Assistants`) with real assistant threads
//! against a small scripted brain on the wire: routing to cards, refusals,
//! "Brain disconnected", modes, the input lease, automatic close, the
//! shared capture letting go of its last frame, and what the overlay shows
//! (drops, ink, the confirm pill). No Qt here: the QObject in
//! `ui.rs` only forwards to this controller.

use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use freefall_client_core::ClientConfig;
use freefall_client_core::backend::{Accessibility, Capture, Frame};
use freefall_client_core::fakes::{FIXTURE_JPEG, FIXTURE_SIZE, FakeAccessibility, FakeProbe};
use freefall_client_core::privacy::{CapturePlan, CaptureScope, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{DisplayInfo, Mode};
use freefall_client_core::safety::ConfirmPolicy;
use freefall_tray::assistant::{AssistantHandle, leased_backends};
use freefall_tray::brain::BrainSupervisor;
use freefall_tray::capture::SharedCapture;
use freefall_tray::coordinator::{ALL_BUSY, AUTO_CLOSE_S, AssistantId, QUEUE_FULL};
use freefall_tray::launch::{self, Backends};
use freefall_tray::lease::{Lease, shared_input};
use freefall_tray::overlay::{QtScreen, screens};
use freefall_tray::secrets::Secrets;
use freefall_tray::settings::Settings;
use freefall_tray::ui::{
    Assistants, BRAIN_DISCONNECTED, Card, DRIVE_NEEDS_FULL_SCREEN, INK_HOLD_S, NO_APP_CHOSEN, OverlayView, SessionSpec,
    Spawn, Target,
};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(20);
const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};

// ------------------------------------------------------------------ a brain on the wire

/// Opens sessions and runs requests by their first word: `hold` starts a
/// task that runs until stopped, `finish` starts one that is done at once,
/// `draw` circles (100, 100) and clicks (50, 60) on the last frame and is
/// done at the next frame (`drawclear`: then sends `clear` with no frame at
/// the next frame, and is done at the one after), `confirm` asks before "Delete 12 files" (7 s).
/// Records each session's messages.
struct Brain {
    url: String,
    log: Arc<Mutex<Vec<Vec<Value>>>>,
}

impl Brain {
    fn start() -> Brain {
        Self::listen(TcpListener::bind("127.0.0.1:0").expect("bind"))
    }

    fn listen(listener: TcpListener) -> Brain {
        let url = format!("ws://{}/v1/session", listener.local_addr().expect("addr"));
        let log: Arc<Mutex<Vec<Vec<Value>>>> = Arc::default();
        let sessions = log.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = sessions.clone();
                thread::spawn(move || serve(stream, log));
            }
        });
        Brain { url, log }
    }

    /// The mode of the session that got `request`.
    fn mode_of(&self, request: &str) -> Option<String> {
        self.log
            .lock()
            .expect("log")
            .iter()
            .find(|s| s.iter().any(|e| e["data"]["text"] == request))
            .and_then(|s| s.first())
            .map(|create| create["data"]["mode"].as_str().unwrap_or("").to_string())
    }

    /// Every message of `kind` the brain got.
    fn got(&self, kind: &str) -> Vec<Value> {
        self.log
            .lock()
            .expect("log")
            .iter()
            .flatten()
            .filter(|e| e["type"] == kind)
            .cloned()
            .collect()
    }

    fn requests(&self) -> Vec<String> {
        self.log
            .lock()
            .expect("log")
            .iter()
            .flatten()
            .filter(|e| e["type"] == "input.text.append")
            .map(|e| e["data"]["text"].as_str().unwrap_or("").to_string())
            .collect()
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
    let mut task = 0;
    // After a quick one, the brain repeats its last report before the next
    // request's (as the brain does with its task list).
    let mut repeat: Option<Value> = None;
    // The last frame's number, and the task that ends at the next frame.
    let (mut frame, mut ends_at_next_frame) = (0, false);
    let mut clears_at_next_frame = false;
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
        log.lock().expect("log")[n - 1].push(event.clone());
        let reply = match event["type"].as_str() {
            Some("session.create") => send(
                &mut ws,
                "session.created",
                json!({"session": format!("s_{n}"), "brain": "wire"}),
            ),
            Some("input.text.append") => {
                task += 1;
                let title = event["data"]["text"].as_str().unwrap_or("").to_string();
                if let Some(earlier) = repeat.take()
                    && send(&mut ws, "task.updated", earlier).is_err()
                {
                    return;
                }
                if title.starts_with("quick") {
                    // As the brain reports an instant command: done, never active.
                    let usage = json!({"model_calls": 0, "elapsed_ms": 0, "instant": true, "scope": []});
                    let done = json!({"task_id": task, "state": "done", "title": title, "usage": usage});
                    if send(&mut ws, "task.updated", done.clone()).is_err() {
                        return;
                    }
                    repeat = Some(done);
                    continue;
                }
                let active = json!({"task_id": task, "state": "active", "title": title});
                let done = json!({"task_id": task, "state": "done", "title": title});
                send(&mut ws, "task.updated", active).and_then(|()| {
                    if title.starts_with("finish") {
                        send(&mut ws, "task.updated", done)
                    } else if title.starts_with("instant") {
                        let usage = json!({"model_calls": 0, "elapsed_ms": 120, "instant": true, "scope": ["planner"]});
                        let done = json!({"task_id": task, "state": "done", "title": title, "usage": usage});
                        send(&mut ws, "task.updated", done)
                    } else if let Some(verdict) = verdict_for(&title) {
                        // An instant step with what the brain could read about it.
                        let state = if verdict["kind"] == "did_not_happen" {
                            "stopped"
                        } else {
                            "done"
                        };
                        let done = json!({"task_id": task, "state": state, "title": title, "verdict": verdict});
                        send(&mut ws, "task.updated", done)
                    } else if title.starts_with("draw") {
                        if title.starts_with("drawclear") {
                            clears_at_next_frame = true;
                        } else {
                            ends_at_next_frame = true;
                        }
                        let cmds = json!({"cmds": [
                            {"cmd_id": "c1", "line": "circle 100 100 20", "frame_seq": frame, "mode": "dry-run"},
                            {"cmd_id": "c2", "line": "click 50 60", "frame_seq": frame, "mode": "dry-run",
                             "target": {"x": 50, "y": 60, "display": 1}},
                        ]});
                        send(&mut ws, "computer.commands", cmds)
                    } else if title.starts_with("confirm") {
                        let ask = json!({"confirm_id": "k1", "summary": "Delete 12 files", "countdown_s": 7.0});
                        send(&mut ws, "confirm.request", ask)
                    } else {
                        Ok(())
                    }
                })
            }
            Some("media.frame.meta") => {
                frame = event["data"]["seq"].as_u64().unwrap_or(0);
                if std::mem::take(&mut clears_at_next_frame) {
                    ends_at_next_frame = true;
                    // No frame_seq: a clear needs none.
                    let clear = json!({"cmds": [{"cmd_id": "c3", "line": "clear", "mode": "dry-run"}]});
                    send(&mut ws, "computer.commands", clear)
                } else if std::mem::take(&mut ends_at_next_frame) {
                    send(
                        &mut ws,
                        "task.updated",
                        json!({"task_id": task, "state": "done", "title": ""}),
                    )
                } else {
                    Ok(())
                }
            }
            Some("computer.input.nack") => {
                let stopped = json!({"task_id": task, "state": "stopped", "title": ""});
                send(&mut ws, "task.updated", stopped)
            }
            _ => Ok(()),
        };
        if reply.is_err() {
            return;
        }
    }
}

/// The verdict the scripted brain gives a request by its first word:
/// `opened` was seen to happen, `pressed` was only sent, `unseen` could not
/// be checked, `unmoved` did not happen.
fn verdict_for(title: &str) -> Option<Value> {
    let (kind, basis, reason) = match title.split_whitespace().next()? {
        "opened" => ("happened", "observed", ""),
        "pressed" => ("happened", "delivered", ""),
        "unseen" => ("cannot_tell", "observed", "no scroll bar to read"),
        "unmoved" => ("did_not_happen", "observed", "the page did not move."),
        _ => return None,
    };
    Some(json!({"kind": kind, "basis": basis, "reason": reason}))
}

// ------------------------------------------------------------------ the controller

/// A capture source with a fixture frame (core's fake is not `Send`).
struct Fixture;

impl Capture for Fixture {
    fn displays(&self) -> Vec<DisplayInfo> {
        vec![DisplayInfo {
            id: 1,
            width_pt: FIXTURE_SIZE[0] as f64,
            height_pt: FIXTURE_SIZE[1] as f64,
            scale: 1.0,
            origin: [0.0, 0.0],
        }]
    }
    fn display_bounds(&self, _display: u32) -> Option<[f64; 4]> {
        Some([0.0, 0.0, FIXTURE_SIZE[0] as f64, FIXTURE_SIZE[1] as f64])
    }
    fn windows(&self) -> Vec<WindowInfo> {
        Vec::new()
    }
    fn grab(&mut self, _display: u32, _plan: &CapturePlan) -> Result<Frame, String> {
        Ok(Frame {
            jpeg: FIXTURE_JPEG.to_vec(),
            width: FIXTURE_SIZE[0],
            height: FIXTURE_SIZE[1],
            owner: None,
        })
    }
}

struct Harness {
    ui: Assistants,
    /// Sessions opened, per assistant id.
    opened: Arc<Mutex<Vec<(AssistantId, SessionSpec)>>>,
    screen: Arc<SharedCapture>,
    start: Instant,
}

impl Harness {
    fn new(url: &str, mode: Mode) -> Harness {
        let lease = Arc::new(Mutex::new(Lease::new()));
        let input = shared_input(Box::new(SendInput));
        let screen = SharedCapture::full_screen(Box::new(Fixture));
        let opened: Arc<Mutex<Vec<(AssistantId, SessionSpec)>>> = Arc::default();
        let (url, log, stream, spawn_lease) = (url.to_string(), opened.clone(), screen.clone(), lease.clone());
        let spawn: Spawn = Box::new(move |id, spec| {
            log.lock().expect("log").push((id, spec.clone()));
            let mut cfg = ClientConfig::new(&format!("freefall-tray/{}", env!("CARGO_PKG_VERSION")));
            cfg.platform = Some("linux".into());
            cfg.confirm = ConfirmPolicy::Ask;
            cfg.mode = spec.mode;
            if let Some(target) = &spec.target {
                cfg.scope = CaptureScope::Private {
                    display: 1,
                    binding: target.binding,
                    name: target.name.clone(),
                };
            }
            let backends = leased_backends(id, stream.clone(), input.clone(), spawn_lease.clone(), own);
            Ok((AssistantHandle::spawn(id, cfg, &url, backends), stream.clone()))
        });
        let ui = Assistants::new(mode, lease, spawn).expect("first assistant");
        Harness {
            ui,
            opened,
            screen,
            start: Instant::now(),
        }
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn submit(&mut self, text: &str) {
        let now = self.now();
        self.ui.submit(text, now);
    }

    /// Apply events until `ok` holds for the cards.
    fn until(&mut self, what: &str, mut ok: impl FnMut(&[Card]) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            let now = self.now();
            self.ui.drain(now);
            let cards = self.ui.cards();
            if ok(&cards) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {cards:#?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Apply events until `ok` holds for the overlay.
    fn overlay_until(&mut self, what: &str, mut ok: impl FnMut(&OverlayView) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            let now = self.now();
            self.ui.drain(now);
            let view = self.ui.overlay();
            if ok(&view) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {view:#?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn opened(&self) -> Vec<(AssistantId, SessionSpec)> {
        self.opened.lock().expect("opened").clone()
    }
}

fn own() -> (Box<dyn Accessibility>, Box<dyn ProcessProbe>) {
    let probe = FakeProbe::default();
    probe.alive.borrow_mut().insert(APP.pid, APP.start_time);
    (Box::new(FakeAccessibility::default()), Box::new(probe))
}

/// Core's fake input is not `Send`. Nothing here posts input that matters.
struct SendInput;

impl freefall_client_core::backend::Input for SendInput {
    fn name(&self) -> &'static str {
        "test"
    }
    fn post(
        &mut self,
        _events: &[freefall_client_core::plan::PlannedEvent],
        _mode: Mode,
        _target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        Ok("test")
    }
}

fn card(cards: &[Card], aid: u8) -> &Card {
    cards
        .iter()
        .find(|c| c.aid == aid)
        .unwrap_or_else(|| panic!("no card {aid}: {cards:#?}"))
}

fn connected(cards: &[Card]) -> bool {
    cards.iter().all(|c| c.status != BRAIN_DISCONNECTED)
}

fn ids(cards: &[Card]) -> Vec<u8> {
    cards.iter().map(|c| c.aid).collect()
}

// ------------------------------------------------------------------ tests

#[test]
fn requests_fill_cards_sorted_by_id_with_queue_counts() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.submit("hold one");
    h.submit("meanwhile hold two");
    h.until("two running", |c| {
        c.len() == 2 && c.iter().all(|c| c.status == "Working")
    });
    // The second is selected now: more requests queue behind it.
    h.submit("hold three");
    h.submit("hold four");
    let cards = h.ui.cards();
    assert_eq!(ids(&cards), [0, 1]);
    assert_eq!((card(&cards, 0).queued, card(&cards, 1).queued), (0, 2));
    assert_eq!(card(&cards, 0).title, "hold one");
    assert_eq!(card(&cards, 1).number, 2);
    assert!(!card(&cards, 0).closable && card(&cards, 1).closable);

    // Open 2, close 1, open 1 again: the coordinator holds [0, 2, 1]; cards go by id.
    h.submit("meanwhile hold five");
    h.ui.close(AssistantId(1));
    h.submit("meanwhile hold six");
    h.until("three", |c| c.len() == 3);
    assert_eq!(ids(&h.ui.cards()), [0, 1, 2]);
    assert_eq!(card(&h.ui.cards(), 2).title, "hold five");
    assert_eq!(card(&h.ui.cards(), 1).title, "hold six");
}

#[test]
fn activity_lists_requests_newest_first_and_marks_instant_ones() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.submit("finish the first");
    h.until("first done", |c| c[0].status == "Done");
    h.submit("instant open downloads");
    h.until("instant done", |c| c[0].status == "Done" && c[0].instant);
    let rows = h.ui.activity();
    let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["instant open downloads", "finish the first"]);
    assert_eq!(rows[0].badges, ["Instant"]);
    assert_eq!(rows[0].calls, "No model");
    assert!(
        rows[1].badges.is_empty() && rows[1].calls.is_empty(),
        "no usage: nothing claimed"
    );
    // The next request clears the card's badge until it reports.
    h.submit("hold on");
    h.until("working", |c| c[0].status == "Working");
    assert!(!h.ui.cards()[0].instant);
    h.ui.clear_activity();
    assert!(h.ui.activity().is_empty());
}

#[test]
fn a_card_says_done_only_when_the_brain_saw_it_happen() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.until("connected", connected);
    for (request, status, tone) in [
        ("opened files", "Done", "done"),
        ("pressed 7", "Sent", "done"),
        ("unseen scroll", "Not checked", "idle"),
        ("unmoved scroll", "The page did not move", "failed"),
        ("finish plain", "Done", "done"),
    ] {
        h.submit(request);
        h.until(request, |c| c[0].title == request && c[0].status == status);
        assert_eq!(card(&h.ui.cards(), 0).tone, tone, "{request}");
        let row = &h.ui.activity()[0];
        let outcome = if request == "finish plain" { "" } else { status };
        assert_eq!((row.title.as_str(), row.outcome.as_str()), (request, outcome));
    }
    // The next task starts with no verdict of the last one.
    h.submit("hold on");
    h.until("working", |c| c[0].status == "Working");
}

#[test]
fn a_task_reported_done_at_once_ends_and_sends_no_more_frames() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.until("connected", connected);
    // An instant command: the brain's first word on it is that it is done.
    h.submit("quick scroll");
    h.until("done", |c| {
        c[0].title == "quick scroll" && c[0].status == "Done" && !c[0].busy
    });
    let frames = brain.got("media.frame.meta").len();
    thread::sleep(Duration::from_millis(2500));
    let now = h.now();
    h.ui.drain(now);
    assert_eq!(
        brain.got("media.frame.meta").len(),
        frames,
        "the ended task gets no more frames"
    );
    // The next request runs at once instead of waiting behind it, and the
    // brain repeating the quick one's report does not end it.
    h.submit("hold next");
    h.until("the next one runs", |c| {
        c[0].title == "hold next" && c[0].status == "Working"
    });
    thread::sleep(Duration::from_millis(300));
    let now = h.now();
    h.ui.drain(now);
    let card = card(&h.ui.cards(), 0).clone();
    assert!(card.busy && card.status == "Working", "{card:#?}");
}

#[test]
fn refusals_use_the_exact_copy() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.submit("hold one");
    for n in 0..3 {
        h.submit(&format!("hold queued {n}"));
    }
    assert_eq!(h.ui.refusal(), None);
    h.submit("hold one more");
    assert_eq!(h.ui.refusal(), Some(QUEUE_FULL));
    h.submit("meanwhile hold two");
    assert_eq!(h.ui.refusal(), None, "a new request clears the last refusal");
    h.submit("meanwhile hold three");
    h.submit("meanwhile hold four");
    assert_eq!(h.ui.refusal(), Some(ALL_BUSY));
}

#[test]
fn every_card_shows_brain_disconnected_while_the_brain_is_away() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let mut h = Harness::new(&format!("ws://127.0.0.1:{port}/v1/session"), Mode::DryRun);
    h.submit("meanwhile hold two");
    h.until("both disconnected", |c| {
        c.len() == 2
            && c.iter()
                .all(|c| c.status == BRAIN_DISCONNECTED && c.tone == "disconnected")
    });
    assert_eq!(h.ui.headline(), BRAIN_DISCONNECTED);
    assert!(
        !h.ui.cards().iter().any(|c| c.busy),
        "no card stays working on a dead brain"
    );

    let _brain = Brain::listen(TcpListener::bind(("127.0.0.1", port)).expect("bind"));
    h.until("both back", connected);
}

#[test]
fn a_mode_change_reopens_only_an_idle_assistant() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.until("connected", connected);
    assert!(h.ui.set_mode(Mode::Guide, false));
    assert_eq!(h.ui.mode(), Mode::Guide);
    h.submit("hold one");
    h.until("running", |c| c[0].status == "Working");
    assert!(h.ui.set_mode(Mode::DryRun, false));
    let opened = h.opened();
    assert_eq!(
        opened.iter().map(|(_, s)| s.mode).collect::<Vec<_>>(),
        [Mode::DryRun, Mode::Guide],
        "reopened when idle, not while busy"
    );
    // The busy one keeps its mode until its task ends; the next task reopens it.
    let now = h.now();
    h.ui.stop(AssistantId(0), now);
    h.submit("finish two");
    h.until("done", |c| c[0].status == "Done");
    assert_eq!(h.opened().last().map(|(_, s)| s.mode), Some(Mode::DryRun));
    assert_eq!(brain.mode_of("finish two").as_deref(), Some("dry-run"));
}

#[test]
fn drive_needs_consent_and_the_platform_flag() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    assert!(!h.ui.set_mode(Mode::Drive, false));
    assert_eq!(h.ui.mode(), Mode::DryRun);
    assert_eq!(h.opened().len(), 1, "nothing reopened");
}

#[test]
fn taking_back_drive_consent_stops_only_what_runs_in_drive() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    assert!(h.ui.set_mode(Mode::Drive, true));
    h.submit("hold drive");
    h.until("drive runs", |c| c[0].status == "Working");
    // The next assistant only guides, which never needed consent.
    assert!(h.ui.set_mode(Mode::Guide, true));
    h.submit("meanwhile hold guide");
    h.until("both run", |c| c.len() == 2 && c[1].status == "Working");
    let deadline = Instant::now() + WAIT;
    while brain.requests().len() < 2 {
        assert!(Instant::now() < deadline, "{:?}", brain.requests());
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(brain.mode_of("hold drive").as_deref(), Some("drive"));
    assert_eq!(brain.mode_of("hold guide").as_deref(), Some("guide"));

    let now = h.now();
    h.ui.revoke_drive(now);
    h.until("drive stopped", |c| c[0].status != "Working");
    thread::sleep(Duration::from_millis(200));
    let now = h.now();
    h.ui.drain(now);
    let cards = h.ui.cards();
    assert_eq!(card(&cards, 1).status, "Working", "the Guide task keeps running");
    assert_ne!(h.ui.mode(), Mode::Drive);
    assert_eq!(
        h.opened()
            .iter()
            .rev()
            .find(|(id, _)| *id == AssistantId(0))
            .map(|(_, s)| s.mode),
        Some(Mode::DryRun),
        "the Drive assistant has a Dry run session now"
    );
}

#[test]
fn drive_and_private_refuse_each_other_where_drive_needs_the_whole_screen() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.ui.set_drive_needs_full_screen(true);
    h.ui.set_private(true);
    assert!(!h.ui.set_mode(Mode::Drive, true));
    assert_eq!(h.ui.refusal(), Some(DRIVE_NEEDS_FULL_SCREEN));
    assert_eq!(h.ui.mode(), Mode::DryRun);
    h.ui.set_private(false);
    assert!(h.ui.set_mode(Mode::Drive, true));
    h.ui.set_private(true);
    assert!(!h.ui.private(), "Drive stays on the whole screen");
    assert_eq!(h.ui.refusal(), Some(DRIVE_NEEDS_FULL_SCREEN));
    assert!(!DRIVE_NEEDS_FULL_SCREEN.contains('\u{2014}'));
}

#[test]
fn private_mode_without_an_app_is_refused() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.ui.set_private(true);
    h.submit("hold one");
    assert_eq!(h.ui.refusal(), Some(NO_APP_CHOSEN));
    assert!(brain.requests().is_empty(), "nothing went out with the full screen");
    h.ui.set_target(Some(Target {
        binding: APP,
        name: "Files".into(),
    }));
    h.submit("finish one");
    h.until("done", |c| c[0].status == "Done");
    let (_, spec) = h.opened().last().cloned().expect("opened");
    assert_eq!(
        spec.target.map(|t| t.binding),
        Some(APP),
        "a Private session on the app"
    );
}

#[test]
fn a_second_task_on_the_same_app_waits_for_the_first() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::Background);
    h.ui.set_target(Some(Target {
        binding: APP,
        name: "Files".into(),
    }));
    h.submit("hold one");
    h.submit("meanwhile hold two");
    h.until("second waits", |c| c.len() == 2 && c[1].status == "Waiting");
    assert_eq!(card(&h.ui.cards(), 1).detail, "Waiting for the other assistant");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(brain.requests(), ["hold one"], "the second waits for the input");
    let now = h.now();
    h.ui.stop(AssistantId(0), now);
    h.until("second runs", |c| c[1].status == "Working");
    // Sessions are listed in the order they connected, so look for it.
    let deadline = Instant::now() + WAIT;
    while !brain.requests().contains(&"hold two".to_string()) {
        assert!(Instant::now() < deadline, "{:?}", brain.requests());
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_last_frame_goes_when_the_last_task_ends() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.submit("hold one");
    h.until("running", |c| c[0].status == "Working");
    let deadline = Instant::now() + WAIT;
    while !h.screen.holds_frame() {
        assert!(Instant::now() < deadline, "a running task gets frames");
        thread::sleep(Duration::from_millis(10));
    }
    let now = h.now();
    h.ui.stop(AssistantId(0), now);
    // A frame grabbed just before the thread saw the stop goes with the
    // next event (its fresh session's Connected).
    let screen = h.screen.clone();
    h.until("stopped, frame gone", |c| {
        c[0].status == "Stopped" && !screen.holds_frame()
    });
}

#[test]
fn extra_assistants_close_after_their_countdown_and_the_x_closes_at_once() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.submit("meanwhile finish two");
    h.submit("meanwhile hold three");
    h.until("two done, three running", |c| {
        c.len() == 3 && c[1].status == "Done" && c[2].status == "Working"
    });
    let closes = h.ui.next_close_at().expect("a countdown runs");
    // Hovering pauses it.
    h.ui.hover(AssistantId(1), true, closes - 1.0);
    h.ui.tick(closes + 1.0);
    assert_eq!(ids(&h.ui.cards()), [0, 1, 2]);
    assert_eq!(h.ui.next_close_at(), None);
    h.ui.hover(AssistantId(1), false, closes + 1.0);
    h.ui.tick(closes + 1.0 + AUTO_CLOSE_S);
    assert_eq!(ids(&h.ui.cards()), [0, 2]);
    // The × closes a busy one now; never the first.
    h.ui.close(AssistantId(2));
    h.ui.close(AssistantId(0));
    assert_eq!(ids(&h.ui.cards()), [0]);
}

// ------------------------------------------------------------------ the overlay

/// One screen the size of the fixture frame, 1:1.
fn one_screen() -> Vec<freefall_client_core::protocol::DisplayInfo> {
    let [w, h] = FIXTURE_SIZE;
    screens(
        &[QtScreen {
            x: 0.0,
            y: 0.0,
            w: w as f64,
            h: h as f64,
            ratio: 1.0,
            primary: false,
        }],
        "xcb",
    )
}

#[test]
fn ink_and_the_drop_follow_the_task_and_ink_stays_until_the_next_request() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.ui.set_screens(one_screen(), 0);
    assert!(h.ui.overlay().drops.iter().all(|d| !d.busy), "nothing runs yet");
    h.submit("draw a circle");
    h.overlay_until("the circle and the drop", |o| {
        o.ink.len() == 1 && o.drops.first().is_some_and(|d| d.x.is_some())
    });
    let view = h.ui.overlay();
    let ink = &view.ink[0];
    assert_eq!(
        (ink.kind, ink.screen, ink.x, ink.y, ink.r),
        ("circle", 0, 100.5, 100.5, 20.0)
    );
    let drop = &view.drops[0];
    assert_eq!((drop.screen, drop.x, drop.y), (Some(0), Some(50.5), Some(60.5)));
    assert_eq!((drop.state, drop.busy, drop.numbered), ("working", true, false));
    assert!(view.acting, "the popover closes while an assistant acts");

    h.until("done", |c| c[0].status == "Done");
    let view = h.ui.overlay();
    assert_eq!(view.ink.len(), 1, "the ink stays to be read after the task: {view:#?}");
    assert!(!view.drops[0].busy && !view.acting);
    assert_eq!(view.drops[0].state, "done");
    let goes = h.ui.next_close_at().expect("the ink's time runs");
    assert!(goes > h.now() + INK_HOLD_S - 5.0);

    // The next request clears it, and its time stops.
    h.submit("hold on");
    assert!(h.ui.overlay().ink.is_empty(), "the next request clears the ink");
    assert_eq!(h.ui.next_close_at(), None, "nothing counts down: idle stays free");
}

#[test]
fn finished_ink_goes_after_its_time_or_a_dismiss_or_a_stop_for_everyone() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.ui.set_screens(one_screen(), 0);
    h.submit("draw a circle");
    h.until("done", |c| c[0].status == "Done");
    assert_eq!(h.ui.overlay().ink.len(), 1);
    let at = h.ui.next_close_at().expect("the ink's time");
    h.ui.tick(at - 1.0);
    assert_eq!(h.ui.overlay().ink.len(), 1, "not yet");
    h.ui.tick(at);
    assert!(h.ui.overlay().ink.is_empty(), "gone after its time");
    assert_eq!(h.ui.next_close_at(), None);

    h.submit("draw again");
    h.until("done again", |c| c[0].status == "Done" && c[0].title == "draw again");
    assert_eq!(h.ui.overlay().ink.len(), 1);
    h.ui.dismiss_ink(AssistantId(0));
    assert!(h.ui.overlay().ink.is_empty(), "a dismiss clears it");

    h.submit("draw once more");
    h.until("done once more", |c| {
        c[0].status == "Done" && c[0].title == "draw once more"
    });
    assert_eq!(h.ui.overlay().ink.len(), 1);
    let now = h.now();
    h.ui.stop_all(now);
    assert!(h.ui.overlay().ink.is_empty(), "a stop for everyone clears it");
}

#[test]
fn a_clear_with_no_frame_clears_the_assistants_ink() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.ui.set_screens(one_screen(), 0);
    h.submit("drawclear a circle");
    h.overlay_until("the circle", |o| o.ink.len() == 1);
    h.until("done", |c| c[0].status == "Done");
    assert!(
        h.ui.overlay().ink.is_empty(),
        "the clear (with no frame) took the circle away"
    );
}

#[test]
fn each_assistant_has_its_own_numbered_drop() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.ui.set_screens(one_screen(), 0);
    h.submit("hold one");
    h.submit("meanwhile hold two");
    h.until("two running", |c| {
        c.len() == 2 && c.iter().all(|c| c.status == "Working")
    });
    let view = h.ui.overlay();
    let numbers: Vec<(u8, bool)> = view.drops.iter().map(|d| (d.number, d.numbered)).collect();
    assert_eq!(numbers, [(1, true), (2, true)]);
}

#[test]
fn a_pill_waits_for_its_own_answer_and_a_no_reaches_the_brain() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    h.ui.set_screens(one_screen(), 0);
    h.submit("confirm the delete");
    h.overlay_until("a pill", |o| o.pills.len() == 1);
    let pill = h.ui.overlay().pills[0].clone();
    assert_eq!(
        (
            pill.aid,
            pill.number,
            pill.confirm_id.as_str(),
            pill.summary.as_str(),
            pill.countdown_s
        ),
        (0, 1, "k1", "Delete 12 files", 7.0)
    );
    assert_eq!(h.ui.cards()[0].status, "Waiting for you");
    assert_eq!(h.ui.overlay().drops[0].state, "review");

    // An answer for another pill (one that was replaced) changes nothing.
    h.ui.answer(AssistantId(0), "k0", false);
    assert_eq!(h.ui.overlay().pills.len(), 1);

    // The countdown ran out: expiry answers No.
    h.ui.answer(AssistantId(0), "k1", false);
    assert!(h.ui.overlay().pills.is_empty(), "the pill goes at once");
    let deadline = Instant::now() + WAIT;
    while brain.got("confirm.reply").is_empty() {
        assert!(Instant::now() < deadline, "no confirm.reply");
        thread::sleep(Duration::from_millis(10));
    }
    let reply = &brain.got("confirm.reply")[0]["data"];
    assert_eq!(
        (reply["confirm_id"].as_str(), reply["approved"].as_bool()),
        (Some("k1"), Some(false))
    );

    // A stop while a pill is up: the pill goes with the task.
    let now = h.now();
    h.ui.stop(AssistantId(0), now);
    h.submit("confirm again");
    h.overlay_until("a second pill", |o| o.pills.len() == 1);
    let now = h.now();
    h.ui.stop(AssistantId(0), now);
    assert!(h.ui.overlay().pills.is_empty(), "no pill outlives its task");
}

#[test]
fn a_drop_without_a_place_on_any_screen_rests_on_the_primary_one() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, Mode::DryRun);
    let [w, hh] = FIXTURE_SIZE;
    let screen = |x: f64, primary: bool| QtScreen {
        x,
        y: 0.0,
        w: w as f64,
        h: hh as f64,
        ratio: 1.0,
        primary,
    };
    // The second screen is primary; the drop has no target yet.
    let qt = [screen(0.0, false), screen(w as f64, true)];
    h.ui.set_screens(screens(&qt, "xcb"), freefall_tray::overlay::primary(&qt));
    let drop = h.ui.overlay().drops[0].clone();
    assert_eq!((drop.screen, drop.x), (Some(1), None), "rests on the primary screen");

    // Its target is on screen 0; then screen 0 goes: it rests again.
    h.submit("draw a circle");
    h.overlay_until("placed", |o| o.drops[0].x.is_some());
    assert_eq!(h.ui.overlay().drops[0].screen, Some(0));
    let only = [screen(w as f64, true)];
    h.ui.set_screens(screens(&only, "xcb"), 0);
    let drop = h.ui.overlay().drops[0].clone();
    assert_eq!((drop.screen, drop.x), (Some(0), None), "no screen has its target: home");
}

// ------------------------------------------------------------------ the app's start

#[test]
fn the_app_starts_its_assistants_on_a_running_brain_with_the_fake_backends() {
    let brain = Brain::start();
    let port: u16 = brain
        .url
        .trim_start_matches("ws://127.0.0.1:")
        .trim_end_matches("/v1/session")
        .parse()
        .expect("port");
    // A brain already listens there: the supervisor reuses it, no key needed.
    let supervisor = BrainSupervisor::new(Secrets::in_memory()).with_port(port);
    let settings = Settings {
        provider: "Demo".into(),
        ..Settings::default()
    };
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let wakes = woken.clone();
    let notify = Arc::new(move || {
        wakes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    // Qt's screens: two, the second at 200 %.
    let screens = vec![
        DisplayInfo {
            id: 1,
            width_pt: 1920.0,
            height_pt: 1080.0,
            scale: 1.0,
            origin: [0.0, 0.0],
        },
        DisplayInfo {
            id: 2,
            width_pt: 1280.0,
            height_pt: 720.0,
            scale: 2.0,
            origin: [1920.0, 0.0],
        },
    ];
    let started = launch::launch_with(Backends::Fake, supervisor, settings)(notify, screens.clone()).expect("started");
    let mut ui = started.assistants;
    let begin = Instant::now();
    let until = |ui: &mut Assistants, what: &str, ok: &dyn Fn(&[Card]) -> bool| {
        let deadline = Instant::now() + WAIT;
        loop {
            ui.drain(begin.elapsed().as_secs_f64());
            if ok(&ui.cards()) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {:#?}", ui.cards());
            thread::sleep(Duration::from_millis(10));
        }
    };
    until(&mut ui, "connected", &connected);
    let deadline = Instant::now() + WAIT;
    while brain.got("session.create").is_empty() {
        assert!(Instant::now() < deadline, "no session.create");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        launch::fake_capture_opens(),
        0,
        "connecting opens no capture (no screen sharing dialog at start)"
    );
    let create = &brain.got("session.create")[0]["data"];
    assert_eq!(
        create["displays"],
        serde_json::to_value(&screens).expect("screens"),
        "the first session starts with Qt's screens, not an empty list"
    );
    // A drawing ends at the next frame: the fake capture, on its own
    // thread, opened for the task and sent one.
    ui.submit("draw here", begin.elapsed().as_secs_f64());
    until(&mut ui, "done", &|c| c[0].status == "Done");
    assert_eq!(launch::fake_capture_opens(), 1, "the task opened it");
    assert!(!brain.got("media.frame.meta").is_empty(), "a frame went out");
    let create = &brain.got("session.create")[0]["data"];
    assert_eq!(create["client"], format!("freefall-tray/{}", env!("CARGO_PKG_VERSION")));
    assert_eq!(create["platform"], launch::PLATFORM);
    assert!(
        woken.load(std::sync::atomic::Ordering::Relaxed) > 0,
        "the GUI thread is woken"
    );
    let apps = (started.apps)().expect("apps");
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].name, "Fake app");
}
