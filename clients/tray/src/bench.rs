//! `freefall-tray --fake --bench`: the app as `scripts/bench.py` drives it.
//!
//! Off unless asked for, and only with core's fake desktop (`--fake`: a
//! fixture frame, no input reaches any app), so a benchmark never acts on
//! the real desktop, whatever its provider. Commands come one per line on
//! stdin, read by a thread that sleeps in the read (an idle app still costs
//! nothing); each goes to the GUI thread through `qt_thread().queue`, the
//! way the global keys and the assistants reach it. What happens comes back
//! as one JSON object per line on stdout, with `ev` and `t_ms`, the
//! milliseconds since the app started.
//!
//! Commands: `tap` (push to talk pressed and let go after 60 ms: a tap),
//! `hold` and `release` (push to talk held, then let go), `say <words>` (a
//! typed request), `hover <assistant> <0|1>`, `private <0|1>` (Private mode on
//! the fake desktop's one app, where the pointer lane runs), `mic <rate>
//! <file>` (what the microphone hears next: raw PCM16 mono), `stop-all`,
//! `counters` (capture opens and grabs), `quit`. The end of stdin quits too.
//!
//! The microphone is a stand-in that hears the last `mic` file, once, or a
//! quiet tone for as long as push to talk is held (the brain's fake speech
//! to text turns that into words);
//! spoken replies are written as `said` events instead of being spoken.

use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use cxx_qt::CxxQtThread;
use cxx_qt_lib::QString;
use serde_json::{Value, json};

use crate::desktop::qobject::Desktop;
use crate::platform::Key;
use crate::ui::qobject::AssistantsModel;
use crate::voice::{self, Kind, MicDevice, Recording, Speaker, Voice, Voicebox};

static ON: AtomicBool = AtomicBool::new(false);
static MODEL: Mutex<Option<CxxQtThread<AssistantsModel>>> = Mutex::new(None);
static DESKTOP: Mutex<Option<CxxQtThread<Desktop>>> = Mutex::new(None);

/// How long a `tap` holds the key: well under a tap's limit.
const TAP_HOLD: Duration = Duration::from_millis(60);

fn clock() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// Turn bench mode on and start reading commands (`main`, before Qt).
pub fn start() {
    clock();
    ON.store(true, Ordering::SeqCst);
    thread::Builder::new()
        .name("bench-commands".into())
        .spawn(read_commands)
        .expect("the bench command thread starts");
}

/// Bench mode is on.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// One event line on stdout (nothing unless bench mode is on).
pub fn emit(event: &str, data: Value) {
    if !on() {
        return;
    }
    let mut line = match data {
        Value::Object(map) => Value::Object(map),
        Value::Null => json!({}),
        other => json!({ "data": other }),
    };
    line["ev"] = json!(event);
    line["t_ms"] = json!((clock().elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0);
    let mut out = std::io::stdout().lock();
    // A closed stdout (the bench went away) is nothing to report to.
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// The QObjects the commands go to, as QML creates them.
pub fn register_model(qt: CxxQtThread<AssistantsModel>) {
    if on() {
        *MODEL.lock().unwrap_or_else(PoisonError::into_inner) = Some(qt);
    }
}

pub fn register_desktop(qt: CxxQtThread<Desktop>) {
    if on() {
        *DESKTOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(qt);
    }
}

fn to_model(f: impl FnOnce(std::pin::Pin<&mut AssistantsModel>) + Send + 'static) -> bool {
    let qt = MODEL.lock().unwrap_or_else(PoisonError::into_inner).clone();
    qt.is_some_and(|qt| qt.queue(f).is_ok())
}

fn to_desktop(f: impl FnOnce(std::pin::Pin<&mut Desktop>) + Send + 'static) -> bool {
    let qt = DESKTOP.lock().unwrap_or_else(PoisonError::into_inner).clone();
    qt.is_some_and(|qt| qt.queue(f).is_ok())
}

fn key(down: bool, what: &'static str) -> bool {
    to_desktop(move |desktop| {
        emit(what, Value::Null);
        let key = if down {
            Key::TalkDown { activation_token: None }
        } else {
            Key::TalkUp
        };
        desktop.on_key(key);
    })
}

fn read_commands() {
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim().to_string();
        let (command, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        let rest = rest.trim().to_string();
        let sent = match command {
            "" => continue,
            "tap" => {
                key(true, "tap-down") && {
                    thread::sleep(TAP_HOLD);
                    key(false, "tap-up")
                }
            }
            "hold" => key(true, "hold-down"),
            "release" => key(false, "hold-up"),
            "say" => to_model(move |model| {
                emit("say", json!({ "text": rest }));
                model.submit(&QString::from(rest.as_str()));
            }),
            "hover" => {
                let mut words = rest.split_whitespace();
                let id = words.next().and_then(|w| w.parse::<i32>().ok());
                let on = words.next() == Some("1");
                match id {
                    Some(id) => to_model(move |model| model.hover(id, on)),
                    None => false,
                }
            }
            "private" => {
                let on = rest == "1";
                to_model(move |mut model| {
                    if on {
                        let app = freefall_client_core::runner::FAKE_TARGET;
                        let start = QString::from(app.start_time.to_string().as_str());
                        model
                            .as_mut()
                            .set_target(app.pid as i32, &start, &QString::from("Fake app"));
                    }
                    model.set_private(on);
                })
            }
            "mic" => match rest
                .split_once(' ')
                .map(|(rate, file)| (rate.parse(), std::fs::read(file)))
            {
                Some((Ok(rate), Ok(pcm))) => {
                    *HEARD.lock().unwrap_or_else(PoisonError::into_inner) = Some((rate, pcm));
                    true
                }
                _ => false,
            },
            "stop-all" => to_model(|model| model.stop_all()),
            "counters" => {
                emit("counters", counters());
                true
            }
            "quit" => break,
            _ => false,
        };
        if !sent {
            emit("unknown", json!({ "command": line }));
        }
    }
    emit("quit", counters());
    // Quit as the tray menu's Quit does (the app's own cleanup runs); a
    // GUI thread that does not answer is ended after a while.
    if to_model(|model| model.bench_quit()) {
        thread::sleep(Duration::from_secs(10));
    }
    std::process::exit(0);
}

fn counters() -> Value {
    json!({
        "capture_opens": crate::capture::opens(),
        "grabs": crate::capture::grabs(),
        "fake_capture_opens": crate::launch::fake_capture_opens(),
    })
}

// ------------------------------------------------------------------ voice

/// The stand-in microphone and speaker.
pub fn voice(speak_replies: bool) -> Voice {
    Voice::new(
        Speaker::new(Box::new(Written), speak_replies),
        Box::new(|| Ok(Box::new(Tone { opened: Instant::now() }) as Box<dyn MicDevice>)),
    )
}

/// What the microphone hears next, instead of the tone: sample rate, PCM16 mono.
static HEARD: Mutex<Option<(u32, Vec<u8>)>> = Mutex::new(None);

/// Hears the `mic` file, or a quiet 220 Hz tone for as long as it is open.
struct Tone {
    opened: Instant,
}

impl MicDevice for Tone {
    fn close(&mut self) -> Recording {
        if let Some((rate, data)) = HEARD.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let seconds = data.len() as f64 / 2.0 / f64::from(rate.max(1));
            emit("mic-closed", json!({ "seconds": seconds }));
            return Recording {
                data,
                rate,
                channels: 1,
                kind: Kind::I16,
            };
        }
        let samples = (self.opened.elapsed().as_secs_f64() * f64::from(voice::SAMPLE_RATE)) as usize;
        let rate = f64::from(voice::SAMPLE_RATE);
        let data = (0..samples)
            .flat_map(|i| {
                let x = (i as f64 * 220.0 * std::f64::consts::TAU / rate).sin();
                ((x * 2000.0) as i16).to_le_bytes()
            })
            .collect();
        emit("mic-closed", json!({ "seconds": samples as f64 / rate }));
        Recording {
            data,
            rate: voice::SAMPLE_RATE,
            channels: 1,
            kind: Kind::I16,
        }
    }
}

/// Writes what would be spoken.
struct Written;

impl Voicebox for Written {
    fn speak(&mut self, text: &str) -> bool {
        emit("said", json!({ "text": text }));
        true
    }
    fn stop(&mut self) {}
    fn quiet_for(&self) -> Option<Duration> {
        Some(Duration::from_secs(3600))
    }
}
