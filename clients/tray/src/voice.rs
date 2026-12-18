//! Voice: the microphone while push to talk is held, and spoken replies.
//!
//! The microphone (QtMultimedia's `QAudioSource`) opens when listening
//! starts and closes when it ends; nothing records at any other time. What
//! it heard is converted here to what the brain takes (PCM16, 24 kHz, mono)
//! and goes to the first connected assistant's session with
//! `transcribe_only`; the words that come back are routed like typed ones
//! (`ui::Assistants`).
//!
//! The speech engine (QtTextToSpeech) is created on the first reply. Only the
//! selected assistant speaks, only while Settings say so, and never over the
//! person: a reply that arrives while the microphone is open waits for the
//! key to be let go, listening cuts speech off, and audio from while the
//! assistant was speaking, plus [`TAIL`] after it, is cut from the start of
//! what the microphone heard, so the assistant never hears itself.
//!
//! Everything but the two device backends is plain Rust and tested without
//! Qt, with fake backends ([`MicDevice`], [`Voicebox`]).

use std::time::{Duration, Instant};

use cxx_qt_lib::QString;

use crate::coordinator::AssistantId;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qbytearray.h");
        type QByteArray = cxx_qt_lib::QByteArray;

        include!("freefall-tray/src/voice.h");
        #[namespace = "freefall"]
        #[cxx_name = "voiceMicOpen"]
        fn voice_mic_open() -> QString;
        #[namespace = "freefall"]
        #[cxx_name = "voiceMicClose"]
        fn voice_mic_close() -> QByteArray;
        #[namespace = "freefall"]
        #[cxx_name = "voiceMicRate"]
        fn voice_mic_rate() -> i32;
        #[namespace = "freefall"]
        #[cxx_name = "voiceMicChannels"]
        fn voice_mic_channels() -> i32;
        #[namespace = "freefall"]
        #[cxx_name = "voiceMicKind"]
        fn voice_mic_kind() -> i32;
        /// `callback` runs on the GUI thread when a recording reaches its
        /// longest (the microphone is closed by then).
        #[namespace = "freefall"]
        #[cxx_name = "voiceOnMicFull"]
        fn voice_on_mic_full(callback: fn());
        #[namespace = "freefall"]
        #[cxx_name = "voiceSay"]
        fn voice_say(text: &QString) -> bool;
        #[namespace = "freefall"]
        #[cxx_name = "voiceStopSpeaking"]
        fn voice_stop_speaking();
        #[namespace = "freefall"]
        #[cxx_name = "voiceIdleMs"]
        fn voice_idle_ms() -> i64;
    }
}

/// The brain's audio: PCM16 at this rate, mono.
pub const SAMPLE_RATE: u32 = 24_000;
/// The microphone stays muted this long after the assistant stops speaking.
pub const TAIL: Duration = Duration::from_millis(400);
/// Less than this recorded is no speech.
pub const MIN_SPEECH: Duration = Duration::from_millis(150);

// Everything the voice says about itself, in one place. Refusals of the
// person's own speech are spoken whatever Settings say about replies.
pub const NOT_HEARD: &str = "I did not hear anything.";
/// Speech that nothing can take to the brain.
pub const NOT_CONNECTED_YET: &str = "Brain disconnected. I cannot hear you yet.";
pub const LOST_WHILE_LISTENING: &str = "Brain disconnected before I heard you. Say it again once it is back.";
/// The microphone ran for `voice.cpp`'s longest recording and was closed.
pub const RECORDING_CAP: &str = "Recording stopped at 2 minutes.";
/// Stopped while the words were still being worked out.
pub const STOPPED_LISTENING: &str = "Stopped";
/// Before the reason the microphone did not open.
pub const MIC_UNAVAILABLE: &str = "The microphone is not available.";

// ------------------------------------------------------------------ the microphone

/// How a device's samples are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    U8,
    I16,
    I32,
    F32,
}

impl Kind {
    fn size(self) -> usize {
        match self {
            Kind::U8 => 1,
            Kind::I16 => 2,
            Kind::I32 | Kind::F32 => 4,
        }
    }
}

/// What the microphone heard, raw, in the device's own format.
#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub data: Vec<u8>,
    pub rate: u32,
    pub channels: u16,
    pub kind: Kind,
}

/// An open microphone. Dropping it closes it.
pub trait MicDevice: Send {
    /// Stop recording and let go of the device.
    fn close(&mut self) -> Recording;
}

/// Raw samples to PCM16, 24 kHz, mono: channels averaged, then each output
/// sample is the average of the input it covers (the rate need not divide).
pub fn pcm16_24k_mono(rec: &Recording) -> Vec<u8> {
    let (size, channels) = (rec.kind.size(), usize::from(rec.channels.max(1)));
    let frames = rec.data.len() / (size * channels);
    let sample = |at: usize| -> f32 {
        let b = &rec.data[at * size..(at + 1) * size];
        match rec.kind {
            Kind::U8 => (f32::from(b[0]) - 128.0) / 128.0,
            Kind::I16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
            Kind::I32 => (f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 2_147_483_648.0) as f32,
            Kind::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        }
    };
    let mono: Vec<f32> = (0..frames)
        .map(|f| (0..channels).map(|c| sample(f * channels + c)).sum::<f32>() / channels as f32)
        .collect();
    let out = if rec.rate == SAMPLE_RATE || rec.rate == 0 {
        mono
    } else {
        // Input samples per output sample.
        let ratio = f64::from(rec.rate) / f64::from(SAMPLE_RATE);
        let n = (mono.len() as f64 / ratio).floor() as usize;
        (0..n)
            .map(|i| {
                let (from, to) = (i as f64 * ratio, (i as f64 + 1.0) * ratio);
                let (first, last) = (from.floor() as usize, (to.ceil() as usize).min(mono.len()));
                let sum: f64 = (first..last)
                    .map(|k| f64::from(mono[k]) * (to.min(k as f64 + 1.0) - from.max(k as f64)).max(0.0))
                    .sum();
                (sum / (to - from)) as f32
            })
            .collect()
    };
    out.iter()
        .flat_map(|x| ((x * 32768.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes())
        .collect()
}

/// The microphone while push to talk is held.
pub struct Mic {
    device: Option<Box<dyn MicDevice>>,
    mute: Duration,
}

impl Mic {
    /// Open the default microphone (Qt's), asking for PCM16 24 kHz mono.
    pub fn start() -> Result<Mic, String> {
        Mic::open(QtMic::open().map(|d| Box::new(d) as Box<dyn MicDevice>))
    }

    /// As `start`, with another device (tests).
    pub fn open(device: Result<Box<dyn MicDevice>, String>) -> Result<Mic, String> {
        device.map(|device| Mic {
            device: Some(device),
            mute: Duration::ZERO,
        })
    }

    /// The first `mute` of what is heard is dropped (the assistant's own voice).
    pub fn muted(mut self, mute: Duration) -> Mic {
        self.mute = mute;
        self
    }

    /// Close the microphone: what it heard as PCM16 24 kHz mono, without the
    /// muted start.
    pub fn stop(mut self) -> Vec<u8> {
        let Some(mut device) = self.device.take() else {
            return Vec::new();
        };
        let mut pcm = pcm16_24k_mono(&device.close());
        let muted = (self.mute.as_secs_f64() * f64::from(SAMPLE_RATE)).round() as usize * 2;
        pcm.drain(..muted.min(pcm.len()));
        pcm
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        if let Some(mut device) = self.device.take() {
            device.close();
        }
    }
}

static MIC_FULL: std::sync::Mutex<Option<Box<dyn Fn() + Send>>> = std::sync::Mutex::new(None);

/// `then` runs (on the GUI thread) when a recording reaches its longest and
/// the microphone has been closed.
pub fn on_mic_full(then: impl Fn() + Send + 'static) {
    *MIC_FULL.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(then));
    ffi::voice_on_mic_full(|| {
        if let Some(then) = MIC_FULL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            then();
        }
    });
}

/// Qt's microphone: one at a time (the state is in `voice.cpp`).
struct QtMic;

impl QtMic {
    fn open() -> Result<QtMic, String> {
        let error = ffi::voice_mic_open().to_string();
        if error.is_empty() { Ok(QtMic) } else { Err(error) }
    }
}

impl MicDevice for QtMic {
    fn close(&mut self) -> Recording {
        let raw = ffi::voice_mic_close();
        Recording {
            data: Vec::from(&raw),
            rate: u32::try_from(ffi::voice_mic_rate()).unwrap_or(SAMPLE_RATE),
            channels: u16::try_from(ffi::voice_mic_channels()).unwrap_or(1),
            kind: match ffi::voice_mic_kind() {
                0 => Kind::U8,
                2 => Kind::I32,
                3 => Kind::F32,
                _ => Kind::I16,
            },
        }
    }
}

// ------------------------------------------------------------------ the voice

/// What speaks.
pub trait Voicebox: Send {
    /// Speak `text` now, replacing what is being said. False when nothing can
    /// speak (no engine).
    fn speak(&mut self, text: &str) -> bool;
    fn stop(&mut self);
    /// None while speaking; else how long it has been quiet (a long time when
    /// nothing was said).
    fn quiet_for(&self) -> Option<Duration>;
}

/// Qt's text to speech, created on the first reply.
#[derive(Default)]
struct QtVoicebox {
    said_at: Option<Instant>,
    /// The missing engine is told once.
    warned: bool,
}

impl Voicebox for QtVoicebox {
    fn speak(&mut self, text: &str) -> bool {
        let spoke = ffi::voice_say(&QString::from(text));
        if !spoke && !self.warned {
            self.warned = true;
            eprintln!("freefall-tray: no speech engine to speak with");
        }
        self.said_at = spoke.then(Instant::now);
        spoke
    }

    fn stop(&mut self) {
        self.said_at = None;
        ffi::voice_stop_speaking();
    }

    fn quiet_for(&self) -> Option<Duration> {
        // The engine reports Speaking a moment after it was asked to.
        if self.said_at.is_some_and(|at| at.elapsed() < Duration::from_millis(100)) {
            return None;
        }
        u64::try_from(ffi::voice_idle_ms()).ok().map(Duration::from_millis)
    }
}

/// Spoken replies: only the selected assistant's, only when Settings say so.
pub struct Speaker {
    voicebox: Box<dyn Voicebox>,
    selected: AssistantId,
    enabled: bool,
    /// The microphone is open: replies wait.
    listening: bool,
    /// The last reply that came while listening.
    held: Option<String>,
}

impl Speaker {
    pub fn new(voicebox: Box<dyn Voicebox>, enabled: bool) -> Speaker {
        Speaker {
            voicebox,
            selected: AssistantId(0),
            enabled,
            listening: false,
            held: None,
        }
    }

    /// The assistant that speaks.
    pub fn select(&mut self, id: AssistantId) {
        self.selected = id;
    }

    pub fn selected(&self) -> AssistantId {
        self.selected
    }

    /// `id` says `text`. It is spoken when `id` is the selected assistant,
    /// replies are on, and the microphone is shut (else it waits for that).
    /// True when it was spoken now.
    pub fn say(&mut self, id: AssistantId, text: &str) -> bool {
        self.speak(id, text, false)
    }

    /// As `say`, whatever Settings say about replies: for what the person
    /// must hear (their own speech was refused). Still waits for the
    /// microphone to shut.
    pub fn say_forced(&mut self, id: AssistantId, text: &str) -> bool {
        self.speak(id, text, true)
    }

    fn speak(&mut self, id: AssistantId, text: &str, forced: bool) -> bool {
        if id != self.selected || !(self.enabled || forced) || text.trim().is_empty() {
            return false;
        }
        if self.listening {
            self.held = Some(text.to_string());
            return false;
        }
        self.voicebox.speak(text)
    }

    pub fn stop(&mut self) {
        self.held = None;
        self.voicebox.stop();
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        if !on {
            self.stop();
        }
    }

    /// How much of the microphone's start is the assistant's own voice.
    pub fn mute_left(&self) -> Duration {
        match self.voicebox.quiet_for() {
            None => TAIL,
            Some(quiet) => TAIL.saturating_sub(quiet),
        }
    }

    fn listening(&mut self, on: bool) {
        self.listening = on;
        if !on && let Some(text) = self.held.take() {
            self.voicebox.speak(&text);
        }
    }
}

type OpenMic = Box<dyn FnMut() -> Result<Box<dyn MicDevice>, String> + Send>;

/// The microphone and the speaker, for the GUI thread.
pub struct Voice {
    speaker: Speaker,
    open_mic: OpenMic,
    mic: Option<Mic>,
}

impl Voice {
    pub fn new(speaker: Speaker, open_mic: OpenMic) -> Voice {
        Voice {
            speaker,
            open_mic,
            mic: None,
        }
    }

    /// Qt's microphone and speech engine (the engine is created when first used).
    pub fn qt(speak_replies: bool) -> Voice {
        Voice::new(
            Speaker::new(Box::new(QtVoicebox::default()), speak_replies),
            Box::new(|| QtMic::open().map(|d| Box::new(d) as Box<dyn MicDevice>)),
        )
    }

    /// No microphone, no speech.
    pub fn none() -> Voice {
        Voice::new(
            Speaker::new(Box::new(NoVoicebox), false),
            Box::new(|| Err("There is no microphone.".into())),
        )
    }

    /// Open the microphone. Speech is cut off first, and what it covers is
    /// cut from the start of the recording.
    pub fn listen(&mut self) -> Result<(), String> {
        if self.mic.is_some() {
            return Ok(());
        }
        let mute = self.speaker.mute_left();
        self.speaker.stop();
        let mic = Mic::open((self.open_mic)())?.muted(mute);
        self.mic = Some(mic);
        self.speaker.listening(true);
        Ok(())
    }

    /// Close the microphone: what it heard (PCM16 24 kHz mono). Empty when it
    /// was not open. A reply that waited is spoken now.
    pub fn finish(&mut self) -> Vec<u8> {
        let pcm = self.mic.take().map(Mic::stop).unwrap_or_default();
        self.speaker.listening(false);
        pcm
    }

    /// Close the microphone and throw away what it heard.
    pub fn cancel(&mut self) {
        self.mic = None;
        self.speaker.held = None;
        self.speaker.listening(false);
    }

    /// The microphone is open.
    pub fn listening(&self) -> bool {
        self.mic.is_some()
    }

    pub fn speaker(&mut self) -> &mut Speaker {
        &mut self.speaker
    }
}

struct NoVoicebox;

impl Voicebox for NoVoicebox {
    fn speak(&mut self, _text: &str) -> bool {
        false
    }
    fn stop(&mut self) {}
    fn quiet_for(&self) -> Option<Duration> {
        Some(Duration::from_secs(3600))
    }
}

/// Spoken words that stop the selected assistant (what is said, lowercased
/// and without punctuation).
pub fn is_stop(words: &str) -> bool {
    let words: String = words
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = words.split_whitespace().collect();
    matches!(
        words.as_slice(),
        ["stop"] | ["stop", "that" | "it" | "please" | "now"] | ["please", "stop"] | ["stop", "that", "please"]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(samples: &[i16], rate: u32, channels: u16) -> Recording {
        Recording {
            data: samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
            rate,
            channels,
            kind: Kind::I16,
        }
    }

    fn samples(pcm: &[u8]) -> Vec<i16> {
        pcm.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
    }

    #[test]
    fn what_the_device_gives_becomes_pcm16_24k_mono() {
        // Already the brain's format: untouched.
        assert_eq!(
            samples(&pcm16_24k_mono(&rec(&[1, -2, 32767, -32768], 24_000, 1))),
            [1, -2, 32767, -32768]
        );
        // 48 kHz stereo: channels averaged, then pairs.
        let stereo = rec(&[100, 300, 200, 400, -100, -300, -200, -400], 48_000, 2);
        assert_eq!(samples(&pcm16_24k_mono(&stereo)), [250, -250]);
        // 16 kHz up to 24 kHz: two input samples cover three output ones.
        let up = samples(&pcm16_24k_mono(&rec(&[0, 3000, 6000, 9000], 16_000, 1)));
        assert_eq!(up.len(), 6);
        assert!(up.windows(2).all(|w| w[0] <= w[1]), "{up:?}");
        // Other sample types.
        let float = Recording {
            data: [0.5f32, -0.5].iter().flat_map(|s| s.to_le_bytes()).collect(),
            rate: 24_000,
            channels: 1,
            kind: Kind::F32,
        };
        assert_eq!(samples(&pcm16_24k_mono(&float)), [16384, -16384]);
        let bytes = Recording {
            data: vec![128, 255, 0],
            rate: 24_000,
            channels: 1,
            kind: Kind::U8,
        };
        assert_eq!(samples(&pcm16_24k_mono(&bytes)), [0, 32512, -32768]);
        // A half frame at the end is not a sample.
        assert!(pcm16_24k_mono(&rec(&[1, 2, 3], 24_000, 2)).len() == 2);
    }

    #[test]
    fn stop_words() {
        for yes in ["stop", "Stop.", "stop it", "Stop that!", "please stop", "stop now"] {
            assert!(is_stop(yes), "{yes}");
        }
        for no in ["", "stop the music app", "don't stop", "open files", "stopwatch"] {
            assert!(!is_stop(no), "{no}");
        }
    }
}
