//! Voice (`voice::Voice` and the controller's use of it) with real assistant
//! threads against a small scripted brain on the wire, and a fake microphone
//! and speaker: what is said goes to the first connected assistant to be
//! turned into words and is routed like typed text; a spoken stop stops the
//! selected assistant; only the selected assistant speaks; the microphone is
//! open only while the key is held and never hears the assistant; a refusal
//! is shown and spoken. No Qt devices here: they are `voice.cpp`'s.

use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use freefall_client_core::ClientConfig;
use freefall_client_core::backend::{Accessibility, Capture, Frame};
use freefall_client_core::fakes::{FIXTURE_JPEG, FIXTURE_SIZE, FakeAccessibility, FakeProbe};
use freefall_client_core::privacy::{CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{DisplayInfo, Mode};
use freefall_client_core::safety::ConfirmPolicy;
use freefall_tray::assistant::{AssistantHandle, leased_backends};
use freefall_tray::capture::SharedCapture;
use freefall_tray::coordinator::{ALL_BUSY, AssistantId, QUEUE_FULL};
use freefall_tray::lease::{Lease, shared_input};
use freefall_tray::ui::{Assistants, BRAIN_DISCONNECTED, Card, Spawn};
use freefall_tray::voice::{
    Kind, LOST_WHILE_LISTENING, MicDevice, NOT_CONNECTED_YET, NOT_HEARD, RECORDING_CAP, Recording, STOPPED_LISTENING,
    Speaker, TAIL, Voice, Voicebox,
};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(20);

// ------------------------------------------------------------------ a brain on the wire

/// What the brain answers to speech, in order: the words, and what the
/// session then says (if anything).
type Script = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// Opens sessions; a request starting with `hold` runs until stopped, one
/// starting with `say ` says the rest and is done. Speech ending
/// (`transcribe_only`) is answered with the next scripted words.
struct Brain {
    url: String,
    script: Script,
    /// The bytes of audio frames, and each audio end, the brain got.
    audio: Arc<AtomicUsize>,
    ends: Arc<Mutex<Vec<Value>>>,
    /// Each request's data (its text and any transcript id).
    texts: Arc<Mutex<Vec<Value>>>,
}

impl Brain {
    fn start() -> Brain {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("ws://{}/v1/session", listener.local_addr().expect("addr"));
        let brain = Brain {
            url,
            script: Arc::default(),
            audio: Arc::default(),
            ends: Arc::default(),
            texts: Arc::default(),
        };
        let (script, audio, ends) = (brain.script.clone(), brain.audio.clone(), brain.ends.clone());
        let texts = brain.texts.clone();
        let sessions = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let n = sessions.fetch_add(1, Ordering::SeqCst) + 1;
                let (script, audio, ends, texts) = (script.clone(), audio.clone(), ends.clone(), texts.clone());
                thread::spawn(move || serve(stream, n, script, audio, ends, texts));
            }
        });
        brain
    }

    /// The next speech is heard as `words`; the session then says `reply`.
    fn hear(&self, words: &str, reply: Option<&str>) {
        self.script
            .lock()
            .expect("script")
            .push((words.into(), reply.map(Into::into)));
    }
}

fn serve(
    stream: TcpStream,
    n: usize,
    script: Script,
    audio: Arc<AtomicUsize>,
    ends: Arc<Mutex<Vec<Value>>>,
    texts: Arc<Mutex<Vec<Value>>>,
) {
    let Ok(mut ws) = tungstenite::accept(stream) else {
        return;
    };
    let mut task = 0;
    let mut heard = 0;
    let send = |ws: &mut tungstenite::WebSocket<TcpStream>, kind: &str, data: Value| {
        let env = json!({"type": kind, "id": "e", "session": format!("s_{n}"), "ts": 1.0, "data": data});
        ws.send(tungstenite::Message::text(env.to_string()))
    };
    loop {
        let text = match ws.read() {
            Ok(tungstenite::Message::Text(t)) => t.as_str().to_string(),
            Ok(tungstenite::Message::Binary(frame)) => {
                audio.fetch_add(frame.len(), Ordering::SeqCst);
                continue;
            }
            Ok(_) => continue,
            Err(_) => return,
        };
        let Ok(event) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        let reply = match event["type"].as_str() {
            Some("session.create") => send(
                &mut ws,
                "session.created",
                json!({"session": format!("s_{n}"), "brain": "wire"}),
            ),
            Some("input.text.append") => {
                texts.lock().expect("texts").push(event["data"].clone());
                task += 1;
                let title = event["data"]["text"].as_str().unwrap_or("").to_string();
                if title == "dropsession" {
                    return;
                }
                // Voice when the client names a transcript or says it was spoken.
                let data = &event["data"];
                let voice = data.get("transcript_id").is_some() || data["modality"] == "voice";
                let usage = json!({"model_calls": 1, "elapsed_ms": 10, "instant": false, "scope": ["planner"],
                    "modality": if voice { "voice" } else { "text" }});
                let active = json!({"task_id": task, "state": "active", "title": title, "usage": usage});
                send(&mut ws, "task.updated", active).and_then(|()| match title.strip_prefix("say ") {
                    Some(words) => send(&mut ws, "say", json!({"text": words})).and_then(|()| {
                        send(
                            &mut ws,
                            "task.updated",
                            json!({"task_id": task, "state": "done", "title": title, "usage": usage}),
                        )
                    }),
                    None => Ok(()),
                })
            }
            Some("input.audio.end") => {
                ends.lock().expect("ends").push(event["data"].clone());
                let next = {
                    let mut script = script.lock().expect("script");
                    (!script.is_empty()).then(|| script.remove(0))
                };
                match next {
                    // The brain goes away before it answers.
                    Some((words, _)) if words == "<drop>" => return,
                    // Heard and billed, but nothing was left of it: an empty
                    // transcript, then the brain's error.
                    Some((words, _)) if words == "<empty>" => {
                        heard += 1;
                        let said = json!({"role": "user", "text": "", "final": true,
                            "id": format!("tr_{n}_{heard}"), "usage": {"calls": 1, "audio_s": 0.5}});
                        send(&mut ws, "live.transcript", said).and_then(|()| {
                            send(&mut ws, "error", json!({"code": "audio", "message": "No speech heard"}))
                        })
                    }
                    // The brain could not make words of it.
                    Some((words, _)) if words.starts_with("<error>") => send(
                        &mut ws,
                        "error",
                        json!({"code": "audio", "message": words.trim_start_matches("<error>")}),
                    ),
                    Some((words, reply)) => {
                        heard += 1;
                        let said = json!({"role": "user", "text": words, "final": true,
                            "id": format!("tr_{n}_{heard}"), "usage": {"calls": 1, "audio_s": 0.5}});
                        send(&mut ws, "live.transcript", said).and_then(|()| match reply {
                            Some(text) => send(&mut ws, "say", json!({"text": text})),
                            None => Ok(()),
                        })
                    }
                    None => Ok(()),
                }
            }
            _ => Ok(()),
        };
        if reply.is_err() {
            return;
        }
    }
}

// ------------------------------------------------------------------ fake devices

#[derive(Clone, Default)]
struct Said(Arc<Mutex<Vec<String>>>);

impl Said {
    fn all(&self) -> Vec<String> {
        self.0.lock().expect("said").clone()
    }
    fn spoke(&self, text: &str) -> bool {
        self.all().iter().any(|s| s == text)
    }
}

/// A speaker that writes what it is asked to a log. `quiet` is how long it
/// has been quiet (None: speaking).
struct FakeVoicebox {
    log: Said,
    quiet: Arc<Mutex<Option<Duration>>>,
}

impl Voicebox for FakeVoicebox {
    fn speak(&mut self, text: &str) -> bool {
        self.log.0.lock().expect("said").push(text.into());
        true
    }
    fn stop(&mut self) {
        self.log.0.lock().expect("said").push("<stop>".into());
    }
    fn quiet_for(&self) -> Option<Duration> {
        *self.quiet.lock().expect("quiet")
    }
}

/// A microphone that heard `seconds` of a constant tone, 24 kHz mono.
struct FakeMic {
    seconds: f64,
    closed: Arc<AtomicBool>,
}

impl MicDevice for FakeMic {
    fn close(&mut self) -> Recording {
        self.closed.store(true, Ordering::SeqCst);
        let samples = (self.seconds * 24_000.0) as usize;
        Recording {
            data: std::iter::repeat_n(1000i16.to_le_bytes(), samples).flatten().collect(),
            rate: 24_000,
            channels: 1,
            kind: Kind::I16,
        }
    }
}

struct Devices {
    said: Said,
    quiet: Arc<Mutex<Option<Duration>>>,
    opened: Arc<AtomicUsize>,
    closed: Arc<AtomicBool>,
}

impl Devices {
    /// A voice with a speaker (`speak_replies`) and a microphone that hears
    /// `seconds`.
    fn voice(seconds: f64, speak_replies: bool) -> (Voice, Devices) {
        let devices = Devices {
            said: Said::default(),
            quiet: Arc::new(Mutex::new(Some(Duration::from_secs(60)))),
            opened: Arc::default(),
            closed: Arc::default(),
        };
        let speaker = Speaker::new(
            Box::new(FakeVoicebox {
                log: devices.said.clone(),
                quiet: devices.quiet.clone(),
            }),
            speak_replies,
        );
        let (opened, closed) = (devices.opened.clone(), devices.closed.clone());
        let open = Box::new(move || {
            opened.fetch_add(1, Ordering::SeqCst);
            closed.store(false, Ordering::SeqCst);
            Ok(Box::new(FakeMic {
                seconds,
                closed: closed.clone(),
            }) as Box<dyn MicDevice>)
        });
        (Voice::new(speaker, open), devices)
    }
}

// ------------------------------------------------------------------ the controller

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

fn own() -> (Box<dyn Accessibility>, Box<dyn ProcessProbe>) {
    (Box::new(FakeAccessibility::default()), Box::new(FakeProbe::default()))
}

struct Harness {
    ui: Assistants,
    devices: Devices,
    start: Instant,
}

impl Harness {
    fn new(url: &str, seconds: f64, speak_replies: bool) -> Harness {
        let lease = Arc::new(Mutex::new(Lease::new()));
        let input = shared_input(Box::new(SendInput));
        let screen = SharedCapture::full_screen(Box::new(Fixture));
        let (url, stream, spawn_lease) = (url.to_string(), screen.clone(), lease.clone());
        let spawn: Spawn = Box::new(move |id, spec| {
            let mut cfg = ClientConfig::new("freefall-tray/test");
            cfg.platform = Some("linux".into());
            cfg.confirm = ConfirmPolicy::Ask;
            cfg.mode = spec.mode;
            let backends = leased_backends(id, stream.clone(), input.clone(), spawn_lease.clone(), own);
            Ok((AssistantHandle::spawn(id, cfg, &url, backends), stream.clone()))
        });
        let mut ui = Assistants::new(Mode::DryRun, lease, spawn).expect("first assistant");
        let (voice, devices) = Devices::voice(seconds, speak_replies);
        ui.set_voice(voice);
        let mut h = Harness {
            ui,
            devices,
            start: Instant::now(),
        };
        h.until("connected", |ui, _| ui.connected());
        h
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn submit(&mut self, text: &str) {
        let now = self.now();
        self.ui.submit(text, now);
    }

    /// Push to talk: held and let go.
    fn talk(&mut self) {
        self.ui.listen();
        self.ui.listen_end();
    }

    fn until(&mut self, what: &str, mut ok: impl FnMut(&Assistants, &[Card]) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            let now = self.now();
            self.ui.drain(now);
            let cards = self.ui.cards();
            if ok(&self.ui, &cards) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {cards:#?}");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn card(cards: &[Card], aid: u8) -> &Card {
    cards
        .iter()
        .find(|c| c.aid == aid)
        .unwrap_or_else(|| panic!("no card {aid}: {cards:#?}"))
}

// ------------------------------------------------------------------ tests

#[test]
fn spoken_text_routes_like_typed() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    h.submit("hold one");
    brain.hear("meanwhile open files", None);
    assert_eq!(
        h.devices.opened.load(Ordering::SeqCst),
        0,
        "the microphone is shut until the key is held"
    );
    h.ui.listen();
    assert!(h.ui.listening());
    assert_eq!(h.devices.opened.load(Ordering::SeqCst), 1);
    h.ui.listen_end();
    assert!(!h.ui.listening());
    assert!(
        h.devices.closed.load(Ordering::SeqCst),
        "and shut again when it is let go"
    );
    // The words came back from the first assistant's session and opened a second assistant.
    h.until("a second assistant on the spoken request", |_, c| {
        c.len() == 2 && card(c, 1).title == "open files"
    });
    assert_eq!(card(&h.ui.cards(), 0).title, "hold one");
    // The audio went to the brain as PCM, and only the words were asked for.
    assert!(brain.audio.load(Ordering::SeqCst) >= 24_000, "0.5 s of PCM16 24 kHz");
    assert_eq!(
        brain.ends.lock().expect("ends").as_slice(),
        [json!({"transcribe_only": true})]
    );
}

#[test]
fn spoken_requests_carry_their_transcript_and_speech_alone_keeps_its_row() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    // Run by the session that heard it: the task counts the speech.
    brain.hear("say hello", None);
    h.talk();
    h.until("the spoken task", |_, c| card(c, 0).title == "say hello");
    h.until("its request", |_, _| !brain.texts.lock().expect("texts").is_empty());
    assert_eq!(
        brain.texts.lock().expect("texts")[0],
        json!({"text": "say hello", "transcript_id": "tr_1_1"})
    );
    h.until("its row", |ui, _| ui.activity().iter().any(|r| r.title == "say hello"));
    assert!(
        h.ui.activity().iter().all(|r| r.state != "Speech only, no task"),
        "the task's own row counts the speech"
    );
    // A stop word starts no task: its speech keeps a row of its own.
    brain.hear("Stop.", None);
    h.talk();
    h.until("the stop's row", |ui, _| {
        ui.activity()
            .iter()
            .any(|r| r.title == "Stop." && r.state == "Speech only, no task" && r.modality == "Voice")
    });
    // Typed requests carry no transcript.
    h.submit("hold typed");
    h.until("typed request", |_, _| brain.texts.lock().expect("texts").len() == 2);
    assert_eq!(brain.texts.lock().expect("texts")[1], json!({"text": "hold typed"}));
}

#[test]
fn a_spoken_request_run_by_another_assistant_is_still_voice() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    h.submit("hold one");
    h.until("the first one busy", |_, c| card(c, 0).busy);
    // Heard by the first assistant's session, run by a second one.
    brain.hear("meanwhile say hi", None);
    h.talk();
    h.until("a second assistant on the spoken request", |_, c| {
        c.len() == 2 && card(c, 1).title == "say hi"
    });
    h.until("its request", |_, _| brain.texts.lock().expect("texts").len() == 2);
    // No transcript id the second session could know; voice said outright.
    assert_eq!(
        brain.texts.lock().expect("texts")[1],
        json!({"text": "say hi", "modality": "voice"})
    );
    h.until("its row says Voice", |ui, _| {
        ui.activity()
            .iter()
            .any(|r| r.title == "say hi" && r.modality == "Voice")
    });
    // The speech itself stays on its own row (the first session counted it).
    assert!(h.ui.activity().iter().any(|r| r.state == "Speech only, no task"));
    // The typed one stays typed.
    let typed = h.ui.activity().into_iter().find(|r| r.title == "hold one").unwrap();
    assert_eq!(typed.modality, "Text");
}

#[test]
fn a_stopped_spoken_request_leaves_no_voice_label_behind() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    h.submit("hold one");
    h.until("busy", |_, c| card(c, 0).busy);
    // Spoken while the first one works: it waits in the first one's queue.
    brain.hear("hold two", None);
    h.talk();
    h.until("queued", |_, c| card(c, 0).queued == 1);
    // Stop: the queue goes, and so does the spoken request.
    let now = h.now();
    h.ui.stop(AssistantId(0), now);
    h.until("stopped", |_, c| !card(c, 0).busy);
    h.submit("hold two");
    h.until("typed request", |_, _| brain.texts.lock().expect("texts").len() == 2);
    assert_eq!(brain.texts.lock().expect("texts")[1], json!({"text": "hold two"}));
}

#[test]
fn spoken_stop_stops_the_selected_assistant() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    h.submit("hold one");
    h.submit("meanwhile hold two");
    h.until("two assistants running", |_, c| {
        c.len() == 2 && c.iter().all(|c| c.busy)
    });
    // The second is the selected one (the request just went to it).
    brain.hear("Stop.", None);
    h.talk();
    h.until("only the second one stopped", |_, c| c.len() == 2 && !card(c, 1).busy);
    assert!(card(&h.ui.cards(), 0).busy, "the first keeps working");
    assert_eq!(h.ui.refusal(), None);
    // Said while nothing is selected-busy, "stop" is no request: no card got a task called stop.
    assert!(h.ui.cards().iter().all(|c| !c.title.to_lowercase().contains("stop")));
}

#[test]
fn only_the_selected_assistant_speaks() {
    // The unit: the speaker.
    let said = Said::default();
    let quiet = Arc::new(Mutex::new(Some(Duration::from_secs(60))));
    let mut speaker = Speaker::new(
        Box::new(FakeVoicebox {
            log: said.clone(),
            quiet,
        }),
        true,
    );
    speaker.select(AssistantId(1));
    assert!(!speaker.say(AssistantId(0), "from the first"));
    assert!(speaker.say(AssistantId(1), "from the second"));
    assert!(!speaker.say(AssistantId(2), "from the third"));
    assert_eq!(said.all(), ["from the second"]);
    speaker.set_enabled(false);
    assert!(!speaker.say(AssistantId(1), "replies are off"));
    assert_eq!(
        said.all(),
        ["from the second", "<stop>"],
        "turning replies off also stops what is said"
    );

    // The controller: assistant 1 is selected and says something; assistant
    // 0's session says something too, and it is shown but not spoken.
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    h.submit("hold one");
    h.submit("meanwhile say hello from two");
    let said = h.devices.said.clone();
    h.until("the selected assistant spoke", |_, _| said.spoke("hello from two"));
    brain.hear("stop", Some("noted by one"));
    h.talk();
    h.until("the first assistant's words showed", |_, c| {
        card(c, 0).detail == "noted by one"
    });
    assert!(!h.devices.said.spoke("noted by one"), "{:?}", h.devices.said.all());
}

#[test]
fn mic_is_muted_while_speaking() {
    // While the assistant is speaking, listening cuts it off, and the start
    // of the recording (its own voice, and the tail after it) is dropped.
    for (quiet, dropped) in [
        (None, TAIL),
        (Some(Duration::from_millis(100)), Duration::from_millis(300)),
        (Some(Duration::from_millis(400)), Duration::ZERO),
        (Some(Duration::from_secs(60)), Duration::ZERO),
    ] {
        let (mut voice, devices) = Devices::voice(1.0, true);
        *devices.quiet.lock().expect("quiet") = quiet;
        voice.listen().expect("opens");
        let pcm = voice.finish();
        let kept = 48_000 - (dropped.as_secs_f64() * 48_000.0) as usize;
        assert_eq!(pcm.len(), kept, "quiet for {quiet:?}");
        assert_eq!(
            devices.said.all().first().map(String::as_str),
            Some("<stop>"),
            "speech is cut off"
        );
    }

    // A reply that comes while the key is held waits for it, then is spoken.
    let (mut voice, devices) = Devices::voice(1.0, true);
    voice.listen().expect("opens");
    voice.speaker().select(AssistantId(0));
    assert!(!voice.speaker().say(AssistantId(0), "first"));
    assert!(!voice.speaker().say(AssistantId(0), "second"));
    assert_eq!(devices.said.all(), ["<stop>"], "nothing is said over the person");
    voice.finish();
    assert_eq!(
        devices.said.all(),
        ["<stop>", "second"],
        "the latest reply is said once the microphone is shut"
    );

    // Stopped while held: nothing is kept and the microphone is shut.
    let (mut voice, devices) = Devices::voice(1.0, true);
    voice.listen().expect("opens");
    voice.cancel();
    assert!(!voice.listening());
    assert!(devices.closed.load(Ordering::SeqCst));
    assert!(voice.finish().is_empty());
}

#[test]
fn speech_refused_when_full_is_shown_and_spoken() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    h.submit("hold one");
    for n in 0..3 {
        h.submit(&format!("hold queued {n}"));
    }
    brain.hear("hold more", None);
    h.talk();
    h.until("the refusal is shown", |ui, _| ui.refusal() == Some(QUEUE_FULL));
    assert!(h.devices.said.spoke(QUEUE_FULL), "{:?}", h.devices.said.all());

    h.submit("meanwhile hold two");
    h.submit("meanwhile hold three");
    assert_eq!(h.ui.refusal(), None);
    brain.hear("meanwhile hold four", None);
    h.talk();
    h.until("the other refusal is shown", |ui, _| ui.refusal() == Some(ALL_BUSY));
    assert!(h.devices.said.spoke(ALL_BUSY), "{:?}", h.devices.said.all());
}

#[test]
fn speech_that_cannot_be_used_is_said_not_dropped() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.05, true);
    // Too short to be speech.
    h.talk();
    assert_eq!(h.ui.refusal(), Some(NOT_HEARD));
    assert!(h.devices.said.spoke(NOT_HEARD));
    assert_eq!(brain.audio.load(Ordering::SeqCst), 0, "nothing was sent");

    // Replies off: a refusal of the person's own speech is still said (they
    // just spoke and may not be looking), a normal reply is not.
    let mut quiet = Harness::new(&brain.url, 0.05, false);
    quiet.talk();
    assert_eq!(quiet.ui.refusal(), Some(NOT_HEARD));
    assert!(quiet.devices.said.spoke(NOT_HEARD), "{:?}", quiet.devices.said.all());
    quiet.submit("say hello from one");
    let said = quiet.devices.said.clone();
    quiet.until("the reply showed", |_, c| card(c, 0).detail == "hello from one");
    assert!(!said.spoke("hello from one"), "replies are off: {:?}", said.all());
    // A typed refusal obeys the setting too.
    let before = said.all().len();
    quiet.submit("hold one");
    for n in 0..4 {
        quiet.submit(&format!("hold queued {n}"));
    }
    assert_eq!(quiet.ui.refusal(), Some(QUEUE_FULL));
    assert_eq!(said.all().len(), before, "typed refusals stay silent with replies off");
}

#[test]
fn the_brain_failing_to_hear_ends_the_wait_and_is_said() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    brain.hear("<error>No speech heard", None);
    h.talk();
    h.until("the reason is shown", |ui, _| ui.refusal() == Some("No speech heard"));
    assert!(h.devices.said.spoke("No speech heard"));
    // The utterance is over: a later loss of the brain is not blamed on it.
    h.submit("dropsession");
    h.until("the brain is away", |_, c| card(c, 0).status == BRAIN_DISCONNECTED);
    assert_ne!(h.ui.refusal(), Some(LOST_WHILE_LISTENING));
    assert!(!h.devices.said.spoke(LOST_WHILE_LISTENING));
}

#[test]
fn an_empty_transcript_is_said_once_and_starts_nothing() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    brain.hear("<empty>", None);
    h.talk();
    h.until("nothing heard is said", |ui, _| ui.refusal() == Some(NOT_HEARD));
    // The brain's own error comes after it: said once, not twice.
    h.submit("hold after");
    h.until("the next request went", |_, _| {
        !brain.texts.lock().expect("texts").is_empty()
    });
    assert_eq!(
        brain.texts.lock().expect("texts").as_slice(),
        [json!({"text": "hold after"})],
        "no task from the empty words"
    );
    let heard: Vec<String> = h.devices.said.all().into_iter().filter(|s| s != "<stop>").collect();
    assert_eq!(heard, [NOT_HEARD], "one message, no empty one");
    assert_eq!(card(&h.ui.cards(), 0).title, "hold after");
    // What transcribing it used still shows, on its own row.
    let row =
        h.ui.activity()
            .into_iter()
            .find(|r| r.state == "Speech only, no task")
            .expect("a speech-only row");
    assert_eq!((row.title.as_str(), row.modality), ("Nothing heard", "Voice"));
}

#[test]
fn a_spoken_stop_with_nothing_running_starts_no_task_and_keeps_its_speech_row() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    brain.hear("stop", None);
    h.talk();
    h.until("the stop's row", |ui, _| {
        ui.activity()
            .iter()
            .any(|r| r.title == "stop" && r.state == "Speech only, no task")
    });
    h.until("settled", |_, c| !card(c, 0).busy);
    assert!(brain.texts.lock().expect("texts").is_empty(), "no task");
    assert_eq!(h.ui.refusal(), None, "nothing to refuse");
    assert_eq!(card(&h.ui.cards(), 0).title, "No task yet");
}

#[test]
fn a_recording_that_reaches_its_longest_closes_the_microphone_and_says_so() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    brain.hear("hold more", None);
    h.ui.listen();
    h.ui.mic_full();
    assert!(!h.ui.listening());
    assert!(h.devices.closed.load(Ordering::SeqCst));
    assert_eq!(h.ui.refusal(), Some(RECORDING_CAP));
    assert!(h.devices.said.spoke(RECORDING_CAP));
    // What it heard still goes on.
    h.until("heard", |_, c| card(c, 0).title == "hold more");
    // Letting go afterwards does nothing more.
    h.ui.listen_end();
}

#[test]
fn stopping_the_assistant_that_is_transcribing_says_stopped() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    // The brain does not answer.
    h.talk();
    let now = h.now();
    h.ui.stop(AssistantId(0), now);
    assert_eq!(h.ui.refusal(), Some(STOPPED_LISTENING));
}

#[test]
fn a_brain_that_is_not_there_is_said_too() {
    // No session is connected yet (nothing listens at this address).
    let lease = Arc::new(Mutex::new(Lease::new()));
    let input = shared_input(Box::new(SendInput));
    let screen = SharedCapture::full_screen(Box::new(Fixture));
    let (stream, spawn_lease) = (screen.clone(), lease.clone());
    let spawn: Spawn = Box::new(move |id, spec| {
        let mut cfg = ClientConfig::new("freefall-tray/test");
        cfg.mode = spec.mode;
        let backends = leased_backends(id, stream.clone(), input.clone(), spawn_lease.clone(), own);
        Ok((
            AssistantHandle::spawn(id, cfg, "ws://127.0.0.1:1/none", backends),
            stream.clone(),
        ))
    });
    let mut ui = Assistants::new(Mode::DryRun, lease, spawn).expect("first assistant");
    let (voice, devices) = Devices::voice(0.5, true);
    ui.set_voice(voice);
    ui.listen();
    ui.listen_end();
    assert_eq!(ui.refusal(), Some(NOT_CONNECTED_YET));
    assert!(devices.said.spoke(NOT_CONNECTED_YET));
}

#[test]
fn a_brain_lost_before_it_answers_is_said_too() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    brain.hear("<drop>", None);
    h.talk();
    h.until("the loss is shown", |ui, _| ui.refusal() == Some(LOST_WHILE_LISTENING));
    assert!(h.devices.said.spoke(LOST_WHILE_LISTENING), "{:?}", h.devices.said.all());
}

#[test]
fn stopping_everything_shuts_the_microphone_and_the_speaker() {
    let brain = Brain::start();
    let mut h = Harness::new(&brain.url, 0.5, true);
    h.ui.listen();
    assert!(h.ui.listening());
    let now = h.now();
    h.ui.stop_all(now);
    assert!(!h.ui.listening());
    assert!(h.devices.closed.load(Ordering::SeqCst));
    // Letting go afterwards sends nothing.
    h.ui.listen_end();
    assert_eq!(brain.audio.load(Ordering::SeqCst), 0);
    assert!(h.ui.refusal().is_none());
}
