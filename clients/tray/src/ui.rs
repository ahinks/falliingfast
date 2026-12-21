//! The popover's side of the Rust core, on the GUI thread.
//!
//! [`Assistants`] holds what the popover shows and does what it asks: it
//! routes requests through the coordinator, starts tasks under the input
//! lease, opens and reopens assistant sessions, applies their events and
//! turns all of it into cards. It touches no Qt, so it is tested without one.
//!
//! It also says what the companion overlay shows ([`OverlayView`]): each
//! assistant's drop, its confirm pill and its ink, placed on Qt's screens.
//!
//! [`qobject::AssistantsModel`] is the QObject QML binds to. It forwards to
//! an `Assistants` and publishes the cards and the overlay as JSON. Assistant
//! threads wake it through `qt_thread().queue`; it never polls, and runs a
//! timer only while an extra assistant counts down to its automatic close.

use std::collections::BTreeMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::{ConfirmRequest, DisplayInfo, Mode, Target as Spot, Verdict};
use serde::Serialize;

use crate::activity::{self, Activity, Source};
use crate::assistant::{AssistantEvent, AssistantHandle, Notify, Outcome, Said, on_event, stop_everything};
use crate::capture::{KnownDisplays, SharedCapture};
use crate::coordinator::{AssistantId, AssistantState, Coordinator, ModeChange, Route};
use crate::engines::{self, Dexter, Engines, Layout};
use crate::lease::{Lease, LeaseDecision};
use crate::mcp_server::{McpError, McpServer};
use crate::overlay::{self, Mark, QtScreen};
use crate::platform::{self, App};
use crate::platform_flags;
use crate::pointer_auto::{self, Choice, Timings};
use crate::secrets::Secrets;
use crate::settings::{self, AutoPick, Look, PointerMode, Settings};
use crate::settings_edit::{self, RestartGate, SettingsController};
use crate::voice::{self, Voice};

/// Every card says this while its brain is away (and the popover's headline).
pub const BRAIN_DISCONNECTED: &str = "Brain disconnected";
/// Private mode sees only the chosen app; without one nothing runs.
pub const NO_APP_CHOSEN: &str = "Choose an app for Private mode first.";
/// The app's own answer to "can you hear me" while the assistant is busy.
pub const HEARD: &str = "Yes, I can hear you.";
/// A card before its first task.
pub const NO_TASK: &str = "No task yet";
/// A tap on Drive while it is locked on this desktop (its real-desktop
/// checks have not passed yet).
pub const DRIVE_LOCKED_HERE: &str = "Drive is not available on this desktop yet.";
/// A tap on Drive before the user agreed to it.
pub const DRIVE_NEEDS_CONSENT: &str = "Drive needs your consent first.";
/// Drive with Private mode where Drive needs the whole screen (Wayland).
pub const DRIVE_NEEDS_FULL_SCREEN: &str =
    "On this desktop Drive works on the whole screen, not in Private mode. Turn Private off to use Drive.";
/// The consent sheet's Allow could not be kept (followed by why).
pub const CONSENT_NOT_SAVED: &str = "Drive's consent could not be saved:";

/// The app a Background or Private session is bound to.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub binding: TargetBinding,
    pub name: String,
}

/// What an assistant's session is opened with. The brain fixes a session's
/// mode at `session.create`, so another spec means another session.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSpec {
    pub mode: Mode,
    /// Set for Background, and for any mode in Private: frames come from
    /// this app only (a Private capture scope).
    pub target: Option<Target>,
}

/// Opens a session for an assistant: its handle and the capture stream it
/// uses (shared with the others on the same stream).
pub type Spawn =
    Box<dyn FnMut(AssistantId, &SessionSpec) -> Result<(AssistantHandle, Arc<SharedCapture>), String> + Send>;

/// One card, as the popover shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    pub aid: u8,
    /// From 1, as on its drop.
    pub number: u8,
    pub title: String,
    pub status: String,
    /// For the status dot: idle, running, approval, waiting, done, stopped,
    /// failed, disconnected.
    pub tone: &'static str,
    pub detail: String,
    pub queued: usize,
    pub busy: bool,
    pub closable: bool,
    /// Its last task ran without a model (the Instant badge).
    pub instant: bool,
}

/// What the overlay shows: a drop per assistant that has something to show,
/// a pill per question waiting for an answer, and the ink. Screens are
/// indexes into Qt's screen list; places are in that screen's logical pixels.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OverlayView {
    pub drops: Vec<DropView>,
    pub pills: Vec<PillView>,
    pub ink: Vec<InkView>,
    /// Some assistant is running a task (the popover closes then).
    pub acting: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DropView {
    pub aid: u8,
    pub number: u8,
    /// More than one assistant is open: drops show their number.
    pub numbered: bool,
    /// None while its last target is on no screen.
    /// Always set (the primary screen when it has no place).
    pub screen: Option<usize>,
    /// Where it points; None before its first target or while that target
    /// is on no screen (it rests near the tray then).
    pub x: Option<f64>,
    pub y: Option<f64>,
    /// How it moves: working, review (waiting for approval), waiting (for
    /// the input), retrying (the brain is away mid-task), error, done, idle.
    pub state: &'static str,
    pub busy: bool,
    pub label: String,
    pub say: String,
    /// Counts what it said, so the same words said again show again.
    pub say_id: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PillView {
    pub aid: u8,
    pub number: u8,
    pub numbered: bool,
    pub confirm_id: String,
    pub summary: String,
    /// The brain's limit; the pill waits the shorter of this and Settings.
    pub countdown_s: f64,
    /// Its drop's screen and place, else the primary screen and no place.
    pub screen: usize,
    pub x: Option<f64>,
    pub y: Option<f64>,
}

/// One ink line on a screen: a circle (x, y, r), an arrow (x, y to x2, y2)
/// or a highlight (x, y, w, h). Unused fields are 0.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InkView {
    pub aid: u8,
    pub kind: &'static str,
    pub screen: usize,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub x2: f64,
    pub y2: f64,
    pub r: f64,
}

/// Ink lines kept per assistant; the oldest go first.
const MAX_MARKS: usize = 64;
/// How long a finished task's ink stays when nothing else clears it.
pub const INK_HOLD_S: f64 = 60.0;

/// One open assistant: its session and what its card and drop show.
struct Slot {
    handle: AssistantHandle,
    /// Which brain session this is, for the Activity view (task ids count
    /// per brain session): a new number at each connection.
    session: u64,
    /// The last task ran without a model.
    instant: bool,
    /// What the brain could read about the last task's instant step: the
    /// card says Done only when a reading showed it.
    verdict: Option<Verdict>,
    capture: Arc<SharedCapture>,
    spec: SessionSpec,
    /// None until its session reports in.
    connected: Option<bool>,
    title: String,
    detail: String,
    /// A request waiting for the input lease.
    waiting: Option<String>,
    /// How the waiting request was said.
    waiting_said: Said,
    /// Where its last command acted, in global points.
    point: Option<Spot>,
    marks: Vec<Mark>,
    /// When a finished task's ink goes (set only once the task ended).
    ink_until: Option<f64>,
    label: String,
    say: String,
    say_id: u32,
    /// The question its pill asks.
    confirm: Option<ConfirmRequest>,
    /// The brain went away while it had a task: it reconnects by itself.
    retrying: bool,
}

impl Slot {
    /// What the card and the drop show from an event. `was_busy`: the
    /// assistant had a task when it came.
    fn show(&mut self, event: &AssistantEvent, was_busy: bool, now: f64) {
        match event {
            AssistantEvent::Connected => {
                // Each connection is a new brain session, which counts its
                // task ids from 1 again (one TaskStore per brain Session).
                self.session = next_session();
                self.connected = Some(true);
                self.retrying = false;
            }
            AssistantEvent::Disconnected => {
                self.connected = Some(false);
                self.retrying |= was_busy;
                self.end_task();
            }
            AssistantEvent::Label(text) => {
                self.detail = text.clone();
                self.label = text.clone();
            }
            AssistantEvent::Say(text) => {
                self.detail = text.clone();
                self.say = text.clone();
                self.say_id = self.say_id.wrapping_add(1);
            }
            AssistantEvent::Error(text) => self.detail = text.clone(),
            AssistantEvent::Confirm(request) => {
                self.detail = request.summary.clone();
                // The session answers an older one No itself.
                self.confirm = Some(request.clone());
            }
            AssistantEvent::Answered { .. } => self.confirm = None,
            AssistantEvent::Task(task) => {
                if !task.title.is_empty() {
                    self.title = task.title.clone();
                }
                if task.usage.is_some() {
                    self.instant = activity::instant(task.usage.as_ref());
                }
                if task.verdict.is_some() {
                    self.verdict = task.verdict.clone();
                }
            }
            AssistantEvent::Point(spot) => self.point = Some(*spot),
            AssistantEvent::Ink(Mark::Clear) => self.clear_ink(),
            AssistantEvent::Ink(mark) => {
                if self.marks.len() == MAX_MARKS {
                    self.marks.remove(0);
                }
                self.marks.push(*mark);
            }
            AssistantEvent::Finished { .. } => {
                // The ink stays to be read: until the next request, a clear,
                // a stop, or INK_HOLD_S.
                self.confirm = None;
                self.label.clear();
                if !self.marks.is_empty() {
                    self.ink_until = Some(now + INK_HOLD_S);
                }
            }
            _ => {}
        }
    }

    /// A request to the brain, saying how it was said.
    fn send(&self, request: &str, said: Said) {
        self.handle.send_said(request, said);
    }

    fn clear_ink(&mut self) {
        self.marks.clear();
        self.ink_until = None;
    }

    /// A stop, a lost brain or the next request: the task's question, label
    /// and drawings go.
    fn end_task(&mut self) {
        self.clear_ink();
        self.confirm = None;
        self.label.clear();
    }
}

pub struct Assistants {
    coordinator: Coordinator,
    lease: Arc<Mutex<Lease>>,
    slots: BTreeMap<AssistantId, Slot>,
    spawn: Spawn,
    /// The mode switch's choice.
    mode: Mode,
    private: bool,
    target: Option<Target>,
    /// A refusal's copy, or why an assistant could not open.
    refusal: Option<String>,
    /// Qt's screens, for the overlay (see `overlay::to_screen`).
    screens: Vec<DisplayInfo>,
    /// Where drops without a place rest (an index into `screens`).
    primary: usize,
    /// The microphone and the speaker.
    voice: Voice,
    /// Assistants whose session is transcribing speech, one entry per
    /// utterance sent and not yet answered.
    awaiting: Vec<AssistantId>,
    /// Drive acts through the whole screen's sharing session (Wayland), so
    /// it cannot run in Private mode.
    drive_needs_full_screen: bool,
    /// A task failed since Settings last asked (the pointer server it used
    /// may have gone).
    failed_task: bool,
    /// The last requests and what they used (memory only).
    activity: Activity,
    /// Spoken requests not started yet, with their transcript: the task
    /// that runs them counts that speech when it runs in the same session.
    spoken: Vec<Spoken>,
}

/// A spoken request on its way to a task.
struct Spoken {
    text: String,
    /// The brain's id for the words and the session that made them.
    transcript: Option<(String, Source)>,
    /// The assistant it was routed to, once known (queued).
    runner: Option<AssistantId>,
}

impl Assistants {
    /// The first assistant opens at once, in `mode`.
    pub fn new(mode: Mode, lease: Arc<Mutex<Lease>>, spawn: Spawn) -> Result<Assistants, String> {
        let mut ui = Assistants {
            coordinator: Coordinator::new(mode),
            lease,
            slots: BTreeMap::new(),
            spawn,
            mode,
            private: false,
            target: None,
            refusal: None,
            screens: Vec::new(),
            primary: 0,
            voice: Voice::none(),
            awaiting: Vec::new(),
            drive_needs_full_screen: false,
            failed_task: false,
            activity: Activity::default(),
            spoken: Vec::new(),
        };
        let first = ui.coordinator.selected();
        let spec = ui.spec_for(first);
        ui.open(first, spec)?;
        Ok(ui)
    }

    /// A typed or spoken request.
    pub fn submit(&mut self, text: &str, now: f64) {
        self.request(text, now, false);
    }

    /// How `request`, about to run on `id`, was said: from a transcript of
    /// `id`'s own session (its task counts the speech, and the transcript's
    /// row goes), spoken but heard by another session (voice only), or typed.
    fn said(&mut self, id: AssistantId, request: &str) -> Said {
        let text = request.trim();
        let Some(at) = self
            .spoken
            .iter()
            .position(|p| p.text == text && p.runner.is_none_or(|r| r == id))
        else {
            return Said::Typed;
        };
        let spoken = self.spoken.remove(at);
        let session = self.slots.get(&id).map(|s| s.session);
        match spoken.transcript {
            Some((tid, source)) if source.aid == id.0 && Some(source.session) == session => {
                self.activity.transcript_used(source, &tid);
                Said::Transcript(tid)
            }
            _ => Said::Spoken,
        }
    }

    /// Spoken requests that will not run any more: `id`'s (a stop, a
    /// close), or all of them.
    fn forget_spoken(&mut self, id: Option<AssistantId>) {
        self.spoken.retain(|p| id.is_some_and(|id| p.runner != Some(id)));
    }

    /// `spoken`: the person said it, so a refusal is said back to them
    /// whatever Settings say about replies.
    /// The assistant that runs it or queues it, if one does.
    fn request(&mut self, text: &str, now: f64, aloud: bool) -> Option<AssistantId> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        self.refusal = None;
        if self.private && self.target.is_none() {
            // Without an app, a Private session would see the whole screen.
            self.refuse_aloud(NO_APP_CHOSEN, aloud);
            return None;
        }
        let taken = match self.coordinator.route(text, None, now) {
            Route::Run(id, request) => {
                self.start(id, request, now);
                Some(id)
            }
            Route::Open(id, request) => {
                // A reused extra starts over: a fresh session, its history gone.
                self.drop_slot(id);
                self.start(id, request, now);
                Some(id)
            }
            Route::AnswerHearing(id) => {
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.detail = HEARD.into();
                }
                None
            }
            Route::Queue(id, _) => Some(id),
            Route::Refuse(copy) => {
                self.refuse_aloud(copy, aloud);
                None
            }
        };
        self.settle();
        taken
    }

    // ------------------------------------------------------------ voice

    /// The microphone and the speaker (the app gives Qt's; until then there
    /// is none).
    pub fn set_voice(&mut self, voice: Voice) {
        self.voice = voice;
    }

    /// Settings' "speak replies" changed.
    pub fn set_speak_replies(&mut self, on: bool) {
        self.voice.speaker().set_enabled(on);
    }

    /// A session is open, so speech can be turned into words.
    pub fn connected(&self) -> bool {
        self.slots.values().any(|s| s.connected == Some(true))
    }

    /// The microphone is open (the popover says "Listening").
    pub fn listening(&self) -> bool {
        self.voice.listening()
    }

    /// Push to talk is held: speech is cut off and the microphone opens.
    pub fn listen(&mut self) {
        self.refusal = None;
        if let Err(e) = self.voice.listen() {
            self.refuse_aloud(&format!("{} {e}", voice::MIC_UNAVAILABLE), true);
        }
    }

    /// Push to talk was let go: the microphone closes and what it heard goes
    /// to the first connected assistant's session to be turned into words;
    /// they come back through `drain` and are routed like typed ones.
    pub fn listen_end(&mut self) {
        if !self.voice.listening() {
            // Stopped while held: nothing was kept.
            return;
        }
        let pcm = self.voice.finish();
        let min = (voice::MIN_SPEECH.as_secs_f64() * f64::from(voice::SAMPLE_RATE)) as usize * 2;
        if pcm.len() < min {
            self.refuse_aloud(voice::NOT_HEARD, true);
            return;
        }
        let first = self.slots.iter().find(|(_, s)| s.connected == Some(true));
        let Some((id, slot)) = first else {
            self.refuse_aloud(voice::NOT_CONNECTED_YET, true);
            return;
        };
        self.refusal = None;
        slot.handle.send_audio(pcm);
        slot.handle.end_audio(true);
        self.awaiting.push(*id);
    }

    /// What the person said, in words: a stop word stops the selected
    /// assistant, anything else is a request.
    /// `transcript`: the brain's id for these words and the session that
    /// made them.
    fn spoken(&mut self, words: &str, transcript: Option<(String, Source)>, now: f64) {
        if voice::is_stop(words) {
            self.refusal = None;
            let selected = self.coordinator.selected();
            self.stop(selected, now);
            return;
        }
        // The words the task gets: without a "meanwhile" cue.
        let text = crate::cue::split(words.trim()).1.trim().to_owned();
        self.spoken.push(Spoken {
            text: text.clone(),
            transcript,
            runner: None,
        });
        let runner = self.request(words, now, true);
        // Still here: queued behind `runner`, or refused (no task takes it).
        if let Some(at) = self.spoken.iter().rposition(|p| p.text == text && p.runner.is_none()) {
            match runner {
                Some(id) => self.spoken[at].runner = Some(id),
                None => {
                    self.spoken.remove(at);
                }
            }
        }
    }

    /// Show `copy` where refusals show, and say it (the selected assistant's
    /// voice): nothing a person asked for is dropped silently.
    /// `forced`: even with replies off (the refusal is of the person's own speech).
    fn refuse_aloud(&mut self, copy: &str, forced: bool) {
        crate::bench::emit("refusal", serde_json::json!({ "text": copy }));
        self.refusal = Some(copy.into());
        let selected = self.coordinator.selected();
        let speaker = self.voice.speaker();
        speaker.select(selected);
        if forced {
            speaker.say_forced(selected, copy);
        } else {
            speaker.say(selected, copy);
        }
    }

    /// The recording reached its longest and the microphone closed: what it
    /// heard goes on, and the person is told why it ended.
    pub fn mic_full(&mut self) {
        if self.voice.listening() {
            self.listen_end();
            self.refuse_aloud(voice::RECORDING_CAP, true);
        }
    }

    /// Close the microphone and keep nothing (the app is quitting).
    pub fn stop_listening(&mut self) {
        self.voice.cancel();
    }

    /// The mode switch. Drive only with the person's consent and Drive
    /// unlocked on this platform; false (and nothing changes) otherwise.
    pub fn set_mode(&mut self, mode: Mode, drive_allowed: bool) -> bool {
        if mode == Mode::Drive && !drive_allowed {
            return false;
        }
        if mode == Mode::Drive && self.private && self.drive_needs_full_screen {
            self.refuse(DRIVE_NEEDS_FULL_SCREEN);
            return false;
        }
        self.mode = mode;
        let id = self.coordinator.selected();
        if self.coordinator.set_mode(id, mode) == ModeChange::Reopen {
            self.reopen_if_idle(id);
        }
        true
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Private mode: every session sees only the chosen app.
    pub fn set_private(&mut self, on: bool) {
        if on && self.mode == Mode::Drive && self.drive_needs_full_screen {
            self.refuse(DRIVE_NEEDS_FULL_SCREEN);
            return;
        }
        self.private = on;
        self.reopen_if_idle(self.coordinator.selected());
    }

    pub fn private(&self) -> bool {
        self.private
    }

    /// Drive acts through the whole screen here (Wayland): Drive and
    /// Private mode refuse each other, saying why.
    pub fn set_drive_needs_full_screen(&mut self, on: bool) {
        self.drive_needs_full_screen = on;
    }

    /// The app for Background and Private sessions.
    pub fn set_target(&mut self, target: Option<Target>) {
        self.target = target;
        self.reopen_if_idle(self.coordinator.selected());
    }

    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// Stop on a card: its task is cancelled and its queue cleared (its
    /// session answers a waiting pill No).
    pub fn stop(&mut self, id: AssistantId, now: f64) {
        self.forget_spoken(Some(id));
        let before = self.awaiting.len();
        self.awaiting.retain(|a| *a != id);
        if self.awaiting.len() != before {
            // Its words are dropped when they arrive: say so.
            self.refusal = Some(voice::STOPPED_LISTENING.into());
        }
        if id == self.coordinator.selected() {
            self.voice.speaker().stop();
        }
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.waiting = None;
            slot.end_task();
            slot.handle.stop(&mut self.coordinator, &self.lease, now);
        }
        self.settle();
    }

    /// Esc twice or Super+Esc:
    /// every task stops, every queue clears, nobody holds input, every pill
    /// is answered No and every drawing goes.
    pub fn stop_all(&mut self, now: f64) {
        self.forget_spoken(None);
        // Nothing is heard or said any more.
        if !self.awaiting.is_empty() {
            self.awaiting.clear();
            self.refusal = Some(voice::STOPPED_LISTENING.into());
        }
        self.voice.cancel();
        self.voice.speaker().stop();
        let handles = self.slots.values().map(|s| &s.handle);
        stop_everything(handles, &mut self.coordinator, &self.lease, now);
        for slot in self.slots.values_mut() {
            slot.waiting = None;
            slot.end_task();
        }
        self.settle();
    }

    /// The drawings of `id` go now (a dismiss).
    pub fn dismiss_ink(&mut self, id: AssistantId) {
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.clear_ink();
        }
    }

    /// Answer whatever `id`'s pill asks now: the keyboard's Approve and
    /// Cancel (Task 12's hotkeys). Nothing when it asks nothing.
    pub fn answer_current(&mut self, id: AssistantId, approved: bool) {
        let current = self
            .slots
            .get(&id)
            .and_then(|s| s.confirm.as_ref())
            .map(|r| r.confirm_id.clone());
        if let Some(confirm_id) = current {
            self.answer(id, &confirm_id, approved);
        }
    }

    /// A pill was answered (its countdown running out answers No). An
    /// answer to a question that is no longer the assistant's changes
    /// nothing.
    pub fn answer(&mut self, id: AssistantId, confirm_id: &str, approved: bool) {
        if let Some(slot) = self.slots.get_mut(&id)
            && slot.confirm.as_ref().is_some_and(|r| r.confirm_id == confirm_id)
        {
            slot.confirm = None;
            slot.handle.answer_confirm(confirm_id, approved);
        }
    }

    /// Qt's screens changed; `primary` is where drops without a place rest.
    pub fn set_screens(&mut self, screens: Vec<DisplayInfo>, primary: usize) {
        self.primary = if primary < screens.len() { primary } else { 0 };
        self.screens = screens;
    }

    /// The × on an extra assistant's card: it closes now. Never the first.
    pub fn close(&mut self, id: AssistantId) {
        self.forget_spoken(Some(id));
        if self.coordinator.close(id) {
            self.drop_slot(id);
            self.settle();
        }
    }

    /// The pointer is over a card: its automatic close waits.
    pub fn hover(&mut self, id: AssistantId, on: bool, now: f64) {
        self.coordinator.set_hovered(id, on, now);
    }

    /// Close the extra assistants whose countdown ran out, and let go of
    /// finished tasks' ink that has stayed long enough.
    pub fn tick(&mut self, now: f64) {
        for id in self.coordinator.tick(now) {
            self.drop_slot(id);
        }
        for slot in self.slots.values_mut() {
            if slot.ink_until.is_some_and(|at| at <= now) {
                slot.clear_ink();
            }
        }
        self.settle();
    }

    /// When `tick` next has something to do (an automatic close or ink
    /// going); None while nothing counts down.
    pub fn next_close_at(&self) -> Option<f64> {
        self.slots
            .values()
            .filter_map(|s| s.ink_until)
            .chain(self.coordinator.next_close_at())
            .min_by(f64::total_cmp)
    }

    /// Apply what the assistants sent.
    pub fn drain(&mut self, now: f64) {
        let ids: Vec<AssistantId> = self.slots.keys().copied().collect();
        let mut heard = Vec::new();
        for id in ids {
            // The slot can change (a reopen) or go while its events apply.
            while let Some(slot) = self.slots.get_mut(&id) {
                let Ok(event) = slot.handle.events().try_recv() else {
                    break;
                };
                let was_busy = self.coordinator.assistant(id).is_some_and(|a| busy(a.state()));
                let outcome = on_event(&slot.handle, &event, &mut self.coordinator, &self.lease, now);
                if outcome == Outcome::Stale {
                    continue;
                }
                slot.show(&event.event, was_busy, now);
                let source = Source {
                    aid: id.0,
                    session: slot.session,
                };
                bench_event(id, source, &event.event);
                match &event.event {
                    AssistantEvent::Task(task) => self.activity.push(source, task),
                    AssistantEvent::Say(text) => {
                        let selected = self.coordinator.selected();
                        self.voice.speaker().select(selected);
                        self.voice.speaker().say(id, text);
                    }
                    AssistantEvent::Transcript { text, id: tid, usage } => {
                        if let Some(tid) = tid {
                            self.activity.push_transcript(source, tid, text, usage.as_ref());
                        }
                        if let Some(at) = self.awaiting.iter().position(|a| *a == id) {
                            self.awaiting.remove(at);
                            if text.trim().is_empty() {
                                // Transcribed (and counted) but nothing was left of
                                // it: said now, no task, no empty request. The
                                // brain's error after it finds this utterance over.
                                self.refuse_aloud(voice::NOT_HEARD, true);
                            } else {
                                heard.push((text.clone(), tid.clone().map(|t| (t, source))));
                            }
                        }
                    }
                    AssistantEvent::AudioFailed(why) => {
                        // The brain could not make words of it (silence, no
                        // key, too long): that ends this utterance.
                        if let Some(at) = self.awaiting.iter().position(|a| *a == id) {
                            self.awaiting.remove(at);
                            self.refuse_aloud(why, true);
                        }
                    }
                    AssistantEvent::Finished { failed: true } => self.failed_task = true,
                    AssistantEvent::Disconnected => {
                        let before = self.awaiting.len();
                        self.awaiting.retain(|a| *a != id);
                        if self.awaiting.len() != before {
                            self.refuse_aloud(voice::LOST_WHILE_LISTENING, true);
                        }
                    }
                    _ => {}
                }
                if let Outcome::RunNext(request) = outcome {
                    self.start(id, request, now);
                }
            }
        }
        for (words, transcript) in heard {
            self.spoken(&words, transcript, now);
        }
        self.settle();
    }

    /// Some assistant has a task: running, queued or waiting for an answer.
    pub fn any_busy(&self) -> bool {
        self.coordinator.assistants().iter().any(|a| busy(a.state()))
    }

    /// Drive's consent was taken back: every assistant that is in Drive (its
    /// session or its mode) stops its task and falls back to Dry run, with a
    /// fresh session when idle. Assistants in other modes keep working.
    pub fn revoke_drive(&mut self, now: f64) {
        if self.mode == Mode::Drive {
            self.mode = Mode::DryRun;
        }
        let in_drive: Vec<AssistantId> = self
            .coordinator
            .assistants()
            .iter()
            .map(|a| a.id())
            .filter(|id| {
                self.slots.get(id).is_some_and(|s| s.spec.mode == Mode::Drive)
                    || self.coordinator.assistant(*id).is_some_and(|a| a.mode() == Mode::Drive)
            })
            .collect();
        for id in in_drive {
            if self.coordinator.assistant(id).is_some_and(|a| busy(a.state())) {
                self.stop(id, now);
            }
            if self.coordinator.set_mode(id, Mode::DryRun) == ModeChange::Reopen {
                self.reopen_if_idle(id);
            }
        }
    }

    /// The Activity view's rows, newest first.
    pub fn activity(&self) -> Vec<activity::Row> {
        self.activity.rows()
    }

    /// The Activity view's Clear.
    pub fn clear_activity(&mut self) {
        self.activity.clear();
    }

    /// Whether a task failed since this was last asked.
    pub fn take_failed_task(&mut self) -> bool {
        std::mem::take(&mut self.failed_task)
    }

    /// Show `why` where refusals show (until the next request).
    pub fn refuse(&mut self, why: &str) {
        crate::bench::emit("refusal", serde_json::json!({ "text": why }));
        self.refusal = Some(why.into());
    }

    /// The last refusal, until the next request.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// The cards, sorted by assistant id.
    pub fn cards(&self) -> Vec<Card> {
        let mut cards: Vec<Card> = self
            .coordinator
            .assistants()
            .iter()
            .enumerate()
            .map(|(at, a)| {
                let slot = self.slots.get(&a.id());
                let connected = slot.and_then(|s| s.connected);
                let (status, tone) = match (a.state(), slot.and_then(|s| s.verdict.as_ref())) {
                    // An ended instant step says what a reading showed.
                    (AssistantState::Completed | AssistantState::Failed, Some(v)) if connected != Some(false) => {
                        activity::verdict_words(v)
                    }
                    (state, _) => {
                        let (status, tone) = status(state, connected);
                        (status.to_string(), tone)
                    }
                };
                let title = slot.map(|s| s.title.as_str()).filter(|t| !t.is_empty());
                Card {
                    aid: a.id().0,
                    number: a.id().0 + 1,
                    title: title.unwrap_or(NO_TASK).to_string(),
                    status,
                    tone,
                    detail: slot.map(|s| s.detail.clone()).unwrap_or_default(),
                    queued: a.queued(),
                    busy: busy(a.state()),
                    closable: at > 0,
                    instant: slot.is_some_and(|s| s.instant),
                }
            })
            .collect();
        cards.sort_by_key(|c| c.aid);
        cards
    }

    /// What the overlay shows now, sorted by assistant id.
    pub fn overlay(&self) -> OverlayView {
        let open = self.coordinator.assistants();
        let numbered = open.len() > 1;
        let mut view = OverlayView::default();
        for a in open {
            let Some(slot) = self.slots.get(&a.id()) else { continue };
            let (aid, number) = (a.id().0, a.id().0 + 1);
            view.acting |= a.state() == AssistantState::Running;
            let placed = slot.point.and_then(|p| overlay::to_screen(p, &self.screens));
            // No target yet, or one on no screen Qt knows: it rests on the
            // primary screen.
            let (screen, x, y) = match &placed {
                Some((screen, at)) => (screen.0, Some(at.x()), Some(at.y())),
                None => (self.primary, None, None),
            };
            view.drops.push(DropView {
                aid,
                number,
                numbered,
                screen: Some(screen),
                x,
                y,
                state: motion(a.state(), slot.retrying),
                busy: busy(a.state()),
                label: slot.label.clone(),
                say: slot.say.clone(),
                say_id: slot.say_id,
            });
            // A pill only while its assistant waits for the answer: whatever
            // path stopped a task (a card's Stop, a stop for everyone, a lost
            // brain), its question does not stay on screen.
            let waiting = a.state() == AssistantState::WaitingForApproval;
            if let Some(request) = slot.confirm.as_ref().filter(|_| waiting) {
                view.pills.push(PillView {
                    aid,
                    number,
                    numbered,
                    confirm_id: request.confirm_id.clone(),
                    summary: request.summary.clone(),
                    countdown_s: request.countdown_s,
                    screen,
                    x,
                    y,
                });
            }
            view.ink
                .extend(slot.marks.iter().filter_map(|m| ink_view(aid, m, &self.screens)));
        }
        view.drops.sort_by_key(|d| d.aid);
        view.pills.sort_by_key(|p| p.aid);
        view
    }

    /// The popover's top line: "Brain disconnected" while any session is
    /// away, else the selected assistant's status.
    pub fn headline(&self) -> &'static str {
        self.headline_and_tone().0
    }

    pub fn headline_and_tone(&self) -> (&'static str, &'static str) {
        if self.slots.values().any(|s| s.connected == Some(false)) {
            return (BRAIN_DISCONNECTED, "disconnected");
        }
        let selected = self.coordinator.selected();
        let state = self
            .coordinator
            .assistant(selected)
            .map_or(AssistantState::Idle, |a| a.state());
        status(state, None)
    }

    // ------------------------------------------------------------ inside

    /// The session `id` must have now: its mode, and the app when bound.
    fn spec_for(&self, id: AssistantId) -> SessionSpec {
        let mode = self.coordinator.assistant(id).map_or(self.mode, |a| a.mode());
        let bound = mode == Mode::Background || self.private;
        SessionSpec {
            mode,
            target: if bound { self.target.clone() } else { None },
        }
    }

    /// Open a session for `id`; an earlier one of its own closes. The card
    /// keeps its title and last words.
    fn open(&mut self, id: AssistantId, spec: SessionSpec) -> Result<(), String> {
        let (handle, capture) = (self.spawn)(id, &spec)?;
        let mut slot = Slot {
            session: next_session(),
            instant: false,
            verdict: None,
            waiting_said: Said::Typed,
            handle,
            capture,
            spec,
            connected: None,
            title: String::new(),
            detail: String::new(),
            waiting: None,
            point: None,
            marks: Vec::new(),
            ink_until: None,
            label: String::new(),
            say: String::new(),
            say_id: 0,
            confirm: None,
            retrying: false,
        };
        if let Some(old) = self.slots.remove(&id) {
            slot.title = old.title;
            slot.detail = old.detail;
            slot.point = old.point;
            old.handle.close(&self.lease);
        }
        self.slots.insert(id, slot);
        Ok(())
    }

    fn drop_slot(&mut self, id: AssistantId) {
        if let Some(slot) = self.slots.remove(&id) {
            slot.handle.close(&self.lease);
        }
    }

    /// An idle assistant whose session no longer fits is reopened now; a
    /// busy one keeps its session until its task ends (`start` checks).
    fn reopen_if_idle(&mut self, id: AssistantId) {
        let idle = self.coordinator.assistant(id).is_some_and(|a| !busy(a.state()));
        let spec = self.spec_for(id);
        if idle
            && self.slots.get(&id).is_some_and(|s| s.spec != spec)
            && let Err(e) = self.open(id, spec)
            && let Some(slot) = self.slots.get_mut(&id)
        {
            slot.detail = e;
        }
    }

    /// Run `request` on `id`, which the coordinator has set running: in a
    /// session that fits its mode, once the input it needs is free.
    fn start(&mut self, id: AssistantId, request: String, now: f64) {
        if self.private && self.target.is_none() {
            // A request queued before Private was turned on, and no app yet.
            self.fail(id, NO_APP_CHOSEN.into(), now);
            return;
        }
        let spec = self.spec_for(id);
        if self.slots.get(&id).is_none_or(|s| s.spec != spec)
            && let Err(e) = self.open(id, spec.clone())
        {
            self.fail(id, e, now);
            return;
        }
        let said = self.said(id, &request);
        let Some(slot) = self.slots.get_mut(&id) else { return };
        slot.title = request.clone();
        slot.detail.clear();
        slot.instant = false;
        slot.verdict = None;
        // The drop flies on from where it was; what it said and drew goes.
        slot.say.clear();
        slot.end_task();
        let binding = spec.target.as_ref().map(|t| t.binding);
        match lock(&self.lease).request(id, spec.mode, binding) {
            LeaseDecision::Wait(copy) => {
                self.coordinator.set_state(id, AssistantState::WaitingForInput);
                slot.detail = copy.to_string();
                slot.waiting = Some(request);
                slot.waiting_said = said;
            }
            LeaseDecision::Granted | LeaseDecision::NotNeeded => {
                slot.waiting = None;
                slot.send(&request, said);
            }
        }
    }

    /// No session could be opened: the task and everything queued behind it
    /// fail, with the reason on the card (or as a refusal for a new one).
    fn fail(&mut self, id: AssistantId, reason: String, now: f64) {
        while self.coordinator.failed(id, now).is_some() {}
        match self.slots.get_mut(&id) {
            Some(slot) => slot.detail = reason,
            None => {
                self.coordinator.close(id);
                self.refusal = Some(reason);
            }
        }
    }

    /// After anything that may have freed input or ended a task: waiting
    /// requests try again, and streams no running task uses let go of their
    /// last frame.
    fn settle(&mut self) {
        let waiting: Vec<AssistantId> = self
            .slots
            .iter()
            .filter(|(_, s)| s.waiting.is_some())
            .map(|(id, _)| *id)
            .collect();
        for id in waiting {
            let still = self
                .coordinator
                .assistant(id)
                .is_some_and(|a| a.state() == AssistantState::WaitingForInput);
            let Some(slot) = self.slots.get_mut(&id) else { continue };
            if !still {
                slot.waiting = None;
                continue;
            }
            let binding = slot.spec.target.as_ref().map(|t| t.binding);
            if matches!(
                lock(&self.lease).request(id, slot.spec.mode, binding),
                LeaseDecision::Wait(_)
            ) {
                continue;
            }
            if let Some(request) = slot.waiting.take() {
                self.coordinator.set_state(id, AssistantState::Running);
                slot.detail.clear();
                let said = std::mem::replace(&mut slot.waiting_said, Said::Typed);
                slot.send(&request, said);
            }
        }
        for slot in self.slots.values() {
            let in_use = self.slots.iter().any(|(id, other)| {
                Arc::ptr_eq(&other.capture, &slot.capture)
                    && self.coordinator.assistant(*id).is_some_and(|a| busy(a.state()))
            });
            if !in_use {
                slot.capture.forget();
            }
        }
    }
}

/// What an assistant reported, for the benchmark (nothing unless it runs).
fn bench_event(id: AssistantId, source: Source, event: &AssistantEvent) {
    if !crate::bench::on() {
        return;
    }
    let (aid, session) = (id.0, source.session);
    match event {
        AssistantEvent::Connected => crate::bench::emit("connected", serde_json::json!({ "aid": aid })),
        AssistantEvent::Disconnected => crate::bench::emit("disconnected", serde_json::json!({ "aid": aid })),
        AssistantEvent::Task(task) => crate::bench::emit(
            "task",
            serde_json::json!({ "aid": aid, "session": session, "task": &**task }),
        ),
        AssistantEvent::Transcript { text, id, usage } => crate::bench::emit(
            "transcript",
            serde_json::json!({ "aid": aid, "session": session, "text": text, "id": id, "usage": usage }),
        ),
        AssistantEvent::Finished { failed } => {
            crate::bench::emit("finished", serde_json::json!({ "aid": aid, "failed": failed }))
        }
        _ => {}
    }
}

fn busy(state: AssistantState) -> bool {
    matches!(
        state,
        AssistantState::Queued
            | AssistantState::Running
            | AssistantState::WaitingForApproval
            | AssistantState::WaitingForInput
    )
}

/// How a drop moves (Airglide's motion states, on Freefall's drop).
fn motion(state: AssistantState, retrying: bool) -> &'static str {
    if retrying {
        return "retrying";
    }
    match state {
        AssistantState::Queued | AssistantState::Running => "working",
        AssistantState::WaitingForApproval => "review",
        AssistantState::WaitingForInput => "waiting",
        AssistantState::Failed => "error",
        AssistantState::Completed => "done",
        AssistantState::Idle | AssistantState::Cancelled => "idle",
    }
}

/// An ink line on the screen its anchor is on, sized for that screen.
fn ink_view(aid: u8, mark: &Mark, screens: &[DisplayInfo]) -> Option<InkView> {
    let on = |x: f64, y: f64| overlay::to_screen(Spot { x, y, display: None }, screens);
    let scale = |screen: usize| screens.get(screen).map_or(1.0, overlay::scale_of);
    let mut view = InkView {
        aid,
        kind: "",
        screen: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
        x2: 0.0,
        y2: 0.0,
        r: 0.0,
    };
    let (screen, at) = match *mark {
        Mark::Circle { x, y, r } => {
            let (screen, at) = on(x, y)?;
            view.kind = "circle";
            view.r = r / scale(screen.0);
            (screen, at)
        }
        Mark::Arrow { x1, y1, x2, y2 } => {
            let (screen, at) = on(x1, y1)?;
            let k = scale(screen.0);
            view.kind = "arrow";
            view.x2 = at.x() + (x2 - x1) / k;
            view.y2 = at.y() + (y2 - y1) / k;
            (screen, at)
        }
        Mark::Highlight { x, y, w, h } => {
            let (screen, at) = on(x, y)?;
            let k = scale(screen.0);
            view.kind = "highlight";
            view.w = w / k;
            view.h = h / k;
            (screen, at)
        }
        Mark::Clear => return None,
    };
    view.screen = screen.0;
    view.x = at.x();
    view.y = at.y();
    Some(view)
}

/// A card's status and tone.
fn status(state: AssistantState, connected: Option<bool>) -> (&'static str, &'static str) {
    if connected == Some(false) {
        return (BRAIN_DISCONNECTED, "disconnected");
    }
    match state {
        AssistantState::Idle => ("Ready", "idle"),
        AssistantState::Queued | AssistantState::Running => ("Working", "running"),
        AssistantState::WaitingForApproval => ("Waiting for you", "approval"),
        AssistantState::WaitingForInput => ("Waiting", "waiting"),
        AssistantState::Completed => ("Done", "done"),
        AssistantState::Cancelled => ("Stopped", "stopped"),
        AssistantState::Failed => ("Failed", "failed"),
    }
}

/// A number for each brain session an assistant opens (see `Slot::session`).
fn next_session() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn lock_dexter(dexter: &Mutex<Dexter>) -> MutexGuard<'_, Dexter> {
    dexter.lock().unwrap_or_else(PoisonError::into_inner)
}

fn lock(lease: &Mutex<Lease>) -> MutexGuard<'_, Lease> {
    lease.lock().unwrap_or_else(PoisonError::into_inner)
}

fn mode_from(name: &str) -> Option<Mode> {
    [Mode::DryRun, Mode::Guide, Mode::Background, Mode::Drive]
        .into_iter()
        .find(|m| m.as_str() == name)
}

/// The target picker's list: `[{pid, start, name}]`, `start` as a string.
fn apps_json(apps: &[App]) -> String {
    let list: Vec<serde_json::Value> = apps
        .iter()
        .map(|a| {
            serde_json::json!({
                "pid": a.binding.pid,
                "start": a.binding.start_time.to_string(),
                "name": a.name,
            })
        })
        .collect();
    serde_json::Value::from(list).to_string()
}

fn allowed_here(settings: &Settings, drive_platform: bool) -> bool {
    settings.drive_consent && drive_platform
}

fn look_name(look: Look) -> &'static str {
    match look {
        Look::FollowSystem => "FollowSystem",
        Look::LiquidGlass => "LiquidGlass",
        Look::SmokedGlass => "SmokedGlass",
    }
}

// ------------------------------------------------------------------ starting

/// Settings changed: what the app does with them. Returns at once.
pub type SettingsChanged = Box<dyn Fn(Settings) + Send>;

/// Apps with a window, for the target picker.
pub type Apps = Box<dyn Fn() -> Result<Vec<App>, String> + Send>;

/// The assistants, started, and what the app does with them later.
pub struct Started {
    pub assistants: Assistants,
    /// Applies Settings at once (Drive's consent for new sessions).
    pub settings_changed: SettingsChanged,
    /// Makes the brain the app started match Settings (restarts it when its
    /// model, a key or the pointer changed). Called only when no assistant
    /// has a task.
    pub brain_changed: SettingsChanged,
    pub apps: Apps,
    /// Qt's screens for a session's start, before its capture opens; the
    /// model keeps them up to date.
    pub displays: KnownDisplays,
}

/// Why the assistants did not start, in plain words, and whether Settings
/// is where to fix it (a missing key).
#[derive(Debug, Clone, PartialEq)]
pub struct Offline {
    pub message: String,
    pub opens_settings: bool,
    /// The provider's key is missing: Settings says so for whichever
    /// provider is chosen, until it has its key.
    pub missing_key: bool,
}

/// Starts the brain and the first assistant, off the GUI thread (starting a
/// brain blocks). `Notify` wakes the GUI thread after each assistant event;
/// the displays are Qt's screens, which every session starts with until its
/// capture opens (the first session included).
pub type Launch = Box<dyn FnOnce(Notify, Vec<DisplayInfo>) -> Result<Started, Offline> + Send>;

static LAUNCH: Mutex<Option<Launch>> = Mutex::new(None);

/// Makes the launch again after the first could not start (a missing key
/// that Settings has since been given).
type Relaunch = Box<dyn Fn() -> Launch + Send>;

static RELAUNCH: Mutex<Option<Relaunch>> = Mutex::new(None);

/// How the app starts its assistants, handed over by `main` before the UI
/// loads. Without it (the self-test, renders, and until the platform
/// backends are wired in) the popover stays offline.
pub fn install(launch: Launch) {
    *LAUNCH.lock().unwrap_or_else(PoisonError::into_inner) = Some(launch);
}

/// As `install`, and starting again when Settings change after the
/// assistants could not start (the first start used up `install`'s).
pub fn install_retry(again: impl Fn() -> Launch + Send + 'static) {
    *RELAUNCH.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(again));
}

// ------------------------------------------------------------------ the QObject

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    #[auto_cxx_name]
    extern "RustQt" {
        /// What the popover shows. Cards are JSON (see `Card`); `mode` is
        /// "dry-run", "guide", "background" or "drive"; `look` is the
        /// Settings value; `next_close_ms` is -1 while nothing counts down
        /// (an extra assistant's automatic close, a finished task's ink).
        /// `overlay` is JSON (see `OverlayView`); `confirm_seconds` is the
        /// Settings countdown for the pill, clamped.
        #[qobject]
        #[qml_element]
        #[qproperty(QString, cards, READ, NOTIFY)]
        #[qproperty(QString, headline, READ, NOTIFY)]
        #[qproperty(QString, headline_tone, READ, NOTIFY)]
        #[qproperty(QString, refusal, READ, NOTIFY)]
        #[qproperty(QString, mode, READ, NOTIFY)]
        #[qproperty(bool, private_mode, READ, NOTIFY)]
        #[qproperty(QString, target_name, READ, NOTIFY)]
        #[qproperty(bool, drive_consent, READ, NOTIFY)]
        #[qproperty(bool, drive_platform, READ, NOTIFY)]
        #[qproperty(QString, look, READ, NOTIFY)]
        #[qproperty(i32, next_close_ms, READ, NOTIFY)]
        #[qproperty(QString, overlay, READ, NOTIFY)]
        #[qproperty(f64, confirm_seconds, READ, NOTIFY)]
        /// What the Settings window shows, as JSON (settings_edit.rs): empty
        /// while the window is closed. It never holds a key or the token.
        #[qproperty(QString, settings_view, READ, NOTIFY)]
        /// The microphone is open (push to talk is held and recording).
        #[qproperty(bool, listening, READ, NOTIFY)]
        /// The Activity view's rows as JSON (activity.rs `Row`), newest first.
        #[qproperty(QString, activity, READ, NOTIFY)]
        type AssistantsModel = super::AssistantsModelRust;

        /// Start the brain and the first assistant (once).
        #[qinvokable]
        fn start(self: Pin<&mut AssistantsModel>);

        #[qinvokable]
        fn submit(self: Pin<&mut AssistantsModel>, text: &QString);

        #[qinvokable]
        fn set_mode(self: Pin<&mut AssistantsModel>, mode: &QString);

        #[qinvokable]
        fn set_private(self: Pin<&mut AssistantsModel>, on: bool);

        #[qinvokable]
        fn stop(self: Pin<&mut AssistantsModel>, id: i32);

        #[qinvokable]
        fn close(self: Pin<&mut AssistantsModel>, id: i32);

        #[qinvokable]
        fn hover(self: Pin<&mut AssistantsModel>, id: i32, on: bool);

        /// The countdown timer fired.
        #[qinvokable]
        fn tick(self: Pin<&mut AssistantsModel>);

        /// A pill's answer; its countdown running out answers No.
        #[qinvokable]
        fn answer(self: Pin<&mut AssistantsModel>, id: i32, confirm_id: &QString, approved: bool);

        /// The keyboard's Approve and Cancel for `id`'s pill (Task 12's
        /// hotkeys call these).
        #[qinvokable]
        fn approve(self: Pin<&mut AssistantsModel>, id: i32);

        #[qinvokable]
        fn cancel(self: Pin<&mut AssistantsModel>, id: i32);

        /// Esc twice, Super+Esc or a spoken stop: everything stops.
        #[qinvokable]
        fn stop_all(self: Pin<&mut AssistantsModel>);

        /// Push to talk is held: open the microphone.
        #[qinvokable]
        fn listen_start(self: Pin<&mut AssistantsModel>);

        /// Push to talk was let go: close it and send what it heard.
        #[qinvokable]
        fn listen_end(self: Pin<&mut AssistantsModel>);

        /// The app is quitting: close the microphone, keep nothing.
        #[qinvokable]
        fn listen_cancel(self: Pin<&mut AssistantsModel>);

        /// The app runs for the benchmark (`--fake --bench`, bench.rs).
        #[qinvokable]
        fn bench_on(self: &AssistantsModel) -> bool;

        /// A moment the benchmark times (`popover-frame`), as a bench event.
        #[qinvokable]
        fn bench_note(self: &AssistantsModel, what: &QString);

        /// The benchmark is done with the app: QML quits it as Quit does.
        #[qsignal]
        fn bench_quit(self: Pin<&mut AssistantsModel>);

        /// `id`'s drawings go now.
        #[qinvokable]
        fn dismiss_ink(self: Pin<&mut AssistantsModel>, id: i32);

        /// The Activity view's Clear: the list is forgotten.
        #[qinvokable]
        fn clear_activity(self: Pin<&mut AssistantsModel>);

        /// Read Settings again (when the popover opens, and after Settings
        /// saves): the look, Drive consent and the pill's countdown apply at
        /// once, and the brain the app started restarts if its own settings
        /// changed.
        #[qinvokable]
        fn refresh_settings(self: Pin<&mut AssistantsModel>);

        /// The Settings window opened: keys' state is read (off the GUI
        /// thread) and the view is sent. `settings_closed` empties it again.
        #[qinvokable]
        fn settings_opened(self: Pin<&mut AssistantsModel>);

        #[qinvokable]
        fn settings_closed(self: Pin<&mut AssistantsModel>);

        /// One edit from the Settings window (`field`, `value` as
        /// settings_edit.rs reads them): saved, then applied to the running app.
        #[qinvokable]
        fn settings_set(self: Pin<&mut AssistantsModel>, field: &QString, value: &QString);

        /// A key typed in Settings (`kind`: provider, openai, dexter:N) goes
        /// to the keyring and nowhere else.
        #[qinvokable]
        fn save_key(self: Pin<&mut AssistantsModel>, kind: &QString, key: &QString);

        #[qinvokable]
        fn remove_key(self: Pin<&mut AssistantsModel>, kind: &QString);

        /// A Copy button: puts the text on the clipboard (the MCP token only
        /// ever leaves this way).
        #[qinvokable]
        fn copy_text(self: Pin<&mut AssistantsModel>, kind: &QString);

        /// "Test now": times every Dexter server again.
        #[qinvokable]
        fn test_pointer(self: Pin<&mut AssistantsModel>);

        /// "New token" for the HTTP server for other apps.
        #[qinvokable]
        fn new_mcp_token(self: Pin<&mut AssistantsModel>);

        /// The app is quitting: the HTTP server for other apps and Dexter-1 stop.
        #[qinvokable]
        fn shutdown(self: Pin<&mut AssistantsModel>);

        /// Local engines (`kind`: "dexter" or "small"): download and install
        /// (the size was shown first), cancel a download (nothing is kept),
        /// remove Dexter-1 or stop using the small pointer model.
        #[qinvokable]
        fn engine_install(self: Pin<&mut AssistantsModel>, kind: &QString);

        #[qinvokable]
        fn engine_cancel(self: Pin<&mut AssistantsModel>, kind: &QString);

        #[qinvokable]
        fn engine_remove(self: Pin<&mut AssistantsModel>, kind: &QString);

        /// A tap on the locked Drive segment: why it is locked.
        #[qinvokable]
        fn drive_locked(self: Pin<&mut AssistantsModel>);

        /// The consent sheet's Allow: the consent is saved in Settings (it
        /// can be taken back there), and the selected assistant switches to
        /// Drive.
        #[qinvokable]
        fn give_drive_consent(self: Pin<&mut AssistantsModel>);

        /// List the apps with a window for the target picker, off the GUI
        /// thread (asking the accessibility bus may take a while);
        /// `apps_listed` brings them.
        #[qinvokable]
        fn list_apps(self: Pin<&mut AssistantsModel>);

        /// The apps: JSON `[{pid, start, name}]` (`start` is a string:
        /// Windows' are too big for a JS number).
        #[qsignal]
        fn apps_listed(self: Pin<&mut AssistantsModel>, json: QString);

        /// The app Background and Private act on, from `apps`.
        #[qinvokable]
        fn set_target(self: Pin<&mut AssistantsModel>, pid: i32, start: &QString, name: &QString);

        /// The assistants could not start and Settings is where to fix it
        /// (a missing key): the Settings window opens with the message.
        #[qsignal]
        fn settings_needed(self: Pin<&mut AssistantsModel>);

        /// Qt's screens: JSON `[{x, y, w, h, ratio, primary}]`
        /// (Screen.virtualX, virtualY, width, height, devicePixelRatio, and
        /// whether it is the primary screen) and Qt's platform name.
        #[qinvokable]
        fn set_screens(self: Pin<&mut AssistantsModel>, screens: &QString, platform: &QString);
    }

    impl cxx_qt::Threading for AssistantsModel {}
    impl cxx_qt::Initialize for AssistantsModel {}
}

pub struct AssistantsModelRust {
    cards: QString,
    headline: QString,
    headline_tone: QString,
    refusal: QString,
    mode: QString,
    private_mode: bool,
    target_name: QString,
    drive_consent: bool,
    drive_platform: bool,
    look: QString,
    next_close_ms: i32,
    overlay: QString,
    confirm_seconds: f64,
    settings_view: QString,
    listening: bool,
    activity: QString,
    ui: Option<Assistants>,
    /// From the start: applies changed Settings, lists apps.
    settings_changed: Option<SettingsChanged>,
    brain_changed: Option<SettingsChanged>,
    /// What the Settings window shows and does.
    controller: SettingsController,
    /// Brain changes wait here until no assistant has a task.
    gate: RestartGate,
    /// The Local engines section's state.
    engines: Engines,
    /// Where Dexter-1 is installed (None: no data folder).
    engines_layout: Option<Layout>,
    /// The installed Dexter-1 server; threads start it, quit stops it.
    dexter: Option<Arc<Mutex<Dexter>>>,
    window_open: bool,
    /// The assistants are being started (off the GUI thread).
    starting: bool,
    apps: Option<Arc<Mutex<Apps>>>,
    /// Qt's screens for sessions whose capture has not opened yet.
    displays: Option<KnownDisplays>,
    /// The Settings last read.
    settings: Settings,
    /// Kept for the assistants when they start.
    screens: Vec<DisplayInfo>,
    primary: usize,
    /// Shown as the refusal while there are no assistants.
    offline: String,
    started: bool,
    clock: Instant,
}

impl Default for AssistantsModelRust {
    fn default() -> Self {
        let settings = settings::settings_path()
            .and_then(|p| Settings::load(&p).ok())
            .unwrap_or_default();
        let engines_layout = settings::engines_dir().map(|d| Layout::new(d.join("dexter")));
        AssistantsModelRust {
            cards: QString::default(),
            headline: QString::from(BRAIN_DISCONNECTED),
            headline_tone: QString::from("disconnected"),
            refusal: QString::default(),
            mode: QString::from(Mode::DryRun.as_str()),
            private_mode: false,
            target_name: QString::default(),
            drive_consent: settings.drive_consent,
            drive_platform: platform_flags::drive_enabled_here(),
            look: QString::from(look_name(settings.look)),
            next_close_ms: -1,
            overlay: QString::default(),
            confirm_seconds: settings.confirm_countdown(),
            settings_view: QString::default(),
            listening: false,
            activity: QString::from("[]"),
            ui: None,
            settings_changed: None,
            brain_changed: None,
            controller: SettingsController::new(Secrets::os()),
            gate: RestartGate::default(),
            engines: Engines::new(
                engines::Torch::Cpu,
                None,
                None,
                engines_layout.as_ref().and_then(engines::installed),
            ),
            dexter: engines_layout
                .clone()
                .map(|layout| Arc::new(Mutex::new(Dexter::new(layout)))),
            engines_layout,
            window_open: false,
            starting: false,
            apps: None,
            displays: None,
            settings,
            screens: Vec::new(),
            primary: 0,
            offline: String::new(),
            started: false,
            clock: Instant::now(),
        }
    }
}

/// Before the assistants start: one card for the first assistant.
fn offline_cards() -> Vec<Card> {
    vec![Card {
        aid: 0,
        number: 1,
        title: NO_TASK.into(),
        status: BRAIN_DISCONNECTED.into(),
        tone: "disconnected",
        detail: String::new(),
        queued: 0,
        busy: false,
        closable: false,
        instant: false,
    }]
}

impl cxx_qt::Initialize for qobject::AssistantsModel {
    fn initialize(self: Pin<&mut Self>) {
        crate::bench::register_model(self.qt_thread());
        self.publish();
    }
}

impl qobject::AssistantsModel {
    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    fn start(mut self: Pin<&mut Self>) {
        if self.started {
            return;
        }
        self.as_mut().rust_mut().started = true;
        let first = LAUNCH.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(launch) = first.or_else(|| {
            RELAUNCH
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|again| again())
        }) else {
            return;
        };
        self.as_mut().rust_mut().starting = true;
        let qt = self.qt_thread();
        let waker = qt.clone();
        let notify: Notify = Arc::new(move || {
            // The GUI thread is gone when this fails: nothing left to wake.
            let _ = waker.queue(|model| model.drain());
        });
        // Qt's screens are known by now (Main sets them before `start`).
        let screens = self.screens.clone();
        thread::spawn(move || {
            let started = launch(notify, screens);
            let _ = qt.queue(move |mut model| {
                match started {
                    Ok(Started {
                        mut assistants,
                        settings_changed,
                        brain_changed,
                        apps,
                        displays,
                    }) => {
                        assistants.set_screens(model.screens.clone(), model.primary);
                        let speak = model.settings.speak_replies;
                        assistants.set_voice(if crate::bench::on() {
                            crate::bench::voice(speak)
                        } else {
                            Voice::qt(speak)
                        });
                        assistants.set_drive_needs_full_screen(platform::drive_needs_full_screen());
                        let again = model.qt_thread();
                        voice::on_mic_full(move || {
                            let _ = again.queue(|model| model.mic_full());
                        });
                        *displays.lock().unwrap_or_else(PoisonError::into_inner) = model.screens.clone();
                        let mut rust = model.as_mut().rust_mut();
                        rust.displays = Some(displays);
                        rust.ui = Some(assistants);
                        rust.settings_changed = Some(settings_changed);
                        rust.brain_changed = Some(brain_changed);
                        rust.starting = false;
                        rust.controller.started();
                        rust.apps = Some(Arc::new(Mutex::new(apps)));
                        // The assistants may have reported (Connected, or a
                        // brain that is down) before this ran; their wake-up
                        // found no `ui` then. Apply what waits now.
                        model.as_mut().drain();
                        // Other AIs on from last time; the servers timed.
                        if model.settings.mcp_http {
                            model.as_mut().mcp_start(false);
                        }
                        if model.settings.pointer == PointerMode::Auto {
                            model.as_mut().time_servers();
                        }
                    }
                    Err(offline) => {
                        eprintln!("freefall-tray: not started: {}", offline.message);
                        model.as_mut().rust_mut().starting = false;
                        // A missing key is said for whichever provider is chosen
                        // (and goes once its key is saved); anything else as it is.
                        if offline.missing_key {
                            model.as_mut().rust_mut().controller.expect_a_key();
                        } else {
                            model.as_mut().rust_mut().controller.say(&offline.message);
                        }
                        model.as_mut().rust_mut().offline = offline.message;
                        model.as_mut().publish();
                        if offline.opens_settings {
                            model.settings_needed();
                        }
                    }
                }
            });
        });
    }

    pub(crate) fn submit(mut self: Pin<&mut Self>, text: &QString) {
        let now = self.now();
        match self.as_mut().rust_mut().ui.as_mut() {
            Some(ui) => ui.submit(&text.to_string(), now),
            None => self.as_mut().rust_mut().offline = BRAIN_DISCONNECTED.into(),
        }
        self.publish();
    }

    fn listen_start(mut self: Pin<&mut Self>) {
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.listen();
        }
        self.publish();
    }

    fn listen_end(mut self: Pin<&mut Self>) {
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.listen_end();
        }
        self.publish();
    }

    fn bench_on(&self) -> bool {
        crate::bench::on()
    }

    fn bench_note(&self, what: &QString) {
        crate::bench::emit(&what.to_string(), serde_json::Value::Null);
    }

    fn listen_cancel(mut self: Pin<&mut Self>) {
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.stop_listening();
        }
        self.publish();
    }

    /// The recording reached its longest (see `voice::on_mic_full`).
    fn mic_full(mut self: Pin<&mut Self>) {
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.mic_full();
        }
        self.publish();
    }

    fn set_mode(mut self: Pin<&mut Self>, mode: &QString) {
        let Some(mode) = mode_from(&mode.to_string()) else {
            return;
        };
        let allowed = self.drive_consent && self.drive_platform;
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.set_mode(mode, allowed);
        }
        self.publish();
    }

    pub(crate) fn set_private(mut self: Pin<&mut Self>, on: bool) {
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.set_private(on);
        }
        self.publish();
    }

    fn stop(mut self: Pin<&mut Self>, id: i32) {
        let now = self.now();
        if let (Some(ui), Ok(id)) = (self.as_mut().rust_mut().ui.as_mut(), u8::try_from(id)) {
            ui.stop(AssistantId(id), now);
        }
        self.publish();
    }

    fn close(mut self: Pin<&mut Self>, id: i32) {
        if let (Some(ui), Ok(id)) = (self.as_mut().rust_mut().ui.as_mut(), u8::try_from(id)) {
            ui.close(AssistantId(id));
        }
        self.publish();
    }

    pub(crate) fn hover(mut self: Pin<&mut Self>, id: i32, on: bool) {
        let now = self.now();
        if let (Some(ui), Ok(id)) = (self.as_mut().rust_mut().ui.as_mut(), u8::try_from(id)) {
            ui.hover(AssistantId(id), on, now);
        }
        self.publish();
    }

    fn tick(mut self: Pin<&mut Self>) {
        let now = self.now();
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.tick(now);
        }
        self.publish();
    }

    fn answer(mut self: Pin<&mut Self>, id: i32, confirm_id: &QString, approved: bool) {
        if let (Some(ui), Ok(id)) = (self.as_mut().rust_mut().ui.as_mut(), u8::try_from(id)) {
            ui.answer(AssistantId(id), &confirm_id.to_string(), approved);
        }
        self.publish();
    }

    fn approve(mut self: Pin<&mut Self>, id: i32) {
        if let (Some(ui), Ok(id)) = (self.as_mut().rust_mut().ui.as_mut(), u8::try_from(id)) {
            ui.answer_current(AssistantId(id), true);
        }
        self.publish();
    }

    fn cancel(mut self: Pin<&mut Self>, id: i32) {
        if let (Some(ui), Ok(id)) = (self.as_mut().rust_mut().ui.as_mut(), u8::try_from(id)) {
            ui.answer_current(AssistantId(id), false);
        }
        self.publish();
    }

    pub(crate) fn stop_all(mut self: Pin<&mut Self>) {
        let now = self.now();
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.stop_all(now);
        }
        self.publish();
    }

    fn dismiss_ink(mut self: Pin<&mut Self>, id: i32) {
        if let (Some(ui), Ok(id)) = (self.as_mut().rust_mut().ui.as_mut(), u8::try_from(id)) {
            ui.dismiss_ink(AssistantId(id));
        }
        self.publish();
    }

    fn clear_activity(mut self: Pin<&mut Self>) {
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.clear_activity();
        }
        self.publish();
    }

    fn refresh_settings(mut self: Pin<&mut Self>) {
        let Some(read) = settings::settings_path().map(|p| Settings::load(&p)) else {
            return;
        };
        let mut settings = match read {
            Ok(settings) => settings,
            Err(e) => {
                // Shown where refusals are; the old settings stay.
                self.as_mut().tell(&format!("Settings could not be read: {e}"));
                return;
            }
        };
        // The server Auto picked is never in the file.
        settings.auto_pointer = self.settings.auto_pointer.clone();
        if settings == self.settings {
            return;
        }
        let look = QString::from(look_name(settings.look));
        if self.look != look {
            self.as_mut().rust_mut().look = look;
            self.as_mut().look_changed();
        }
        if self.drive_consent != settings.drive_consent {
            self.as_mut().rust_mut().drive_consent = settings.drive_consent;
            self.as_mut().drive_consent_changed();
        }
        let seconds = settings.confirm_countdown();
        if self.confirm_seconds != seconds {
            self.as_mut().rust_mut().confirm_seconds = seconds;
            self.as_mut().confirm_seconds_changed();
        }
        let now = self.now();
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.set_speak_replies(settings.speak_replies);
        }
        // Consent taken back: Drive's tasks end and its assistants fall back
        // to Dry run (others keep working). Where Drive is only locked on
        // this desktop nothing is running in it, so the mode alone falls back.
        if !settings.drive_consent
            && let Some(ui) = self.as_mut().rust_mut().ui.as_mut()
        {
            ui.revoke_drive(now);
        } else if !allowed_here(&settings, self.drive_platform)
            && let Some(ui) = self.as_mut().rust_mut().ui.as_mut()
            && ui.mode() == Mode::Drive
        {
            ui.set_mode(Mode::DryRun, false);
        }
        if let Some(changed) = &self.settings_changed {
            changed(settings.clone());
        }
        let brain = settings_edit::brain_differs(&self.settings, &settings);
        self.as_mut().rust_mut().settings = settings;
        if brain {
            self.as_mut().brain_offer();
        }
        self.as_mut().retry_start();
        self.stop_unused_dexter();
        self.as_mut().publish_settings();
        self.publish();
    }

    /// The brain the app started should match Settings: now when no
    /// assistant has a task, else when the last one is done.
    fn brain_offer(mut self: Pin<&mut Self>) {
        let busy = self.ui.as_ref().is_some_and(Assistants::any_busy);
        let settings = self.settings.clone();
        if let Some(now) = self.as_mut().rust_mut().gate.offer(settings, busy)
            && let Some(changed) = &self.brain_changed
        {
            changed(now);
        }
    }

    /// Called as assistants finish: a waiting brain change goes ahead.
    fn brain_if_idle(mut self: Pin<&mut Self>) {
        if !self.gate.waiting() {
            return;
        }
        let busy = self.ui.as_ref().is_some_and(Assistants::any_busy);
        if let Some(now) = self.as_mut().rust_mut().gate.idle(busy)
            && let Some(changed) = &self.brain_changed
        {
            changed(now);
        }
    }

    /// The assistants never started (a missing key or settings that could not
    /// be read) and Settings changed: try again.
    fn retry_start(mut self: Pin<&mut Self>) {
        if self.ui.is_none() && self.started && !self.starting {
            self.as_mut().rust_mut().started = false;
            self.start();
        }
    }

    // ---------------------------------------------------------- the Settings window

    fn settings_opened(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().window_open = true;
        self.as_mut().publish_settings();
        // The keyring may be locked and ask the person: off the GUI thread.
        let secrets = self.controller.secrets().clone();
        let accounts = SettingsController::key_accounts(&self.settings);
        let (half, installing) = (self.engines_layout.clone(), self.engines.installing());
        let qt = self.qt_thread();
        thread::spawn(move || {
            let (flags, error) = settings_edit::read_keys(&secrets, &accounts);
            // What Local engines needs to say its sizes and offer its buttons.
            let torch = engines::pick_torch(&engines::Hardware::detect());
            // An install the app quit in the middle of goes now (it would
            // only start over anyway).
            if let Some(layout) = &half {
                engines::wipe_half_install(layout, &installing);
            }
            let (uv, ollama) = (engines::find_program("uv"), engines::find_ollama());
            let _ = qt.queue(move |mut model| {
                model.as_mut().rust_mut().controller.keys_read(flags, error);
                model.as_mut().rust_mut().engines.found(torch, uv, ollama);
                model.publish_settings();
            });
        });
    }

    fn settings_closed(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().window_open = false;
        self.as_mut().publish_settings();
    }

    /// Sends the Settings window its view (nothing while it is closed).
    fn publish_settings(mut self: Pin<&mut Self>) {
        let json = if self.window_open {
            let mut view = self.controller.view(&self.settings, self.drive_platform);
            view["engines"] = self.engines.view(&self.settings);
            view.to_string()
        } else {
            String::new()
        };
        let json = QString::from(json.as_str());
        if self.settings_view != json {
            self.as_mut().rust_mut().settings_view = json;
            self.as_mut().settings_view_changed();
        }
    }

    fn settings_set(self: Pin<&mut Self>, field: &QString, value: &QString) {
        self.edit_settings(&field.to_string(), &value.to_string(), false);
    }

    /// One edit: loaded from the file, edited, saved and applied. An edit that
    /// moves a key in the keyring waits for that, on a thread, and comes
    /// back here with `after_keys`.
    fn edit_settings(mut self: Pin<&mut Self>, field: &str, value: &str, after_keys: bool) {
        let Some(path) = settings::settings_path() else {
            self.as_mut().rust_mut().controller.say("There is no settings folder.");
            return self.publish_settings();
        };
        let mut edited = match Settings::load(&path) {
            Ok(settings) => settings,
            Err(e) => {
                self.as_mut()
                    .rust_mut()
                    .controller
                    .say(&format!("Settings could not be read: {e}"));
                return self.publish_settings();
            }
        };
        let controller = &mut self.as_mut().rust_mut().controller;
        let effects = if after_keys {
            controller.apply_after_keys(&mut edited, field, value)
        } else {
            controller.apply(&mut edited, field, value)
        };
        let Ok(effects) = effects else {
            return self.publish_settings();
        };
        if let Some(op) = effects.key_op {
            let secrets = self.controller.secrets().clone();
            let (field, value) = (field.to_owned(), value.to_owned());
            let qt = self.qt_thread();
            thread::spawn(move || {
                let result = op.run(&secrets);
                let _ = qt.queue(move |mut model| match result {
                    Ok(()) => model.edit_settings(&field, &value, true),
                    Err(why) => {
                        model.as_mut().rust_mut().controller.say(&why);
                        model.publish_settings();
                    }
                });
            });
            return;
        }
        // The entry at login first: when it cannot be changed the switch stays as it was.
        if let Some(on) = effects.login
            && let Err(e) = settings::apply_start_at_login(on)
        {
            edited.start_at_login = !on;
            self.as_mut().rust_mut().controller.say(&e);
        }
        if let Err(e) = edited.save(&path) {
            self.as_mut().rust_mut().controller.say(&e);
            return self.publish_settings();
        }
        match effects.mcp {
            Some(true) => self.as_mut().mcp_start(false),
            Some(false) => self.as_mut().rust_mut().controller.mcp_stop(),
            None => {}
        }
        // Applies what changed to the running app, and publishes the view.
        self.as_mut().refresh_settings();
        if effects.time_servers {
            self.as_mut().time_servers();
        }
        self.publish_settings();
    }

    fn save_key(self: Pin<&mut Self>, kind: &QString, key: &QString) {
        self.key_work(&kind.to_string(), Some(key.to_string()));
    }

    fn remove_key(self: Pin<&mut Self>, kind: &QString) {
        self.key_work(&kind.to_string(), None);
    }

    /// Saves or removes a key in the keyring on a thread, then lets the
    /// brain pick it up (it restarts when no assistant has a task).
    fn key_work(mut self: Pin<&mut Self>, kind: &str, key: Option<String>) {
        let settings = self.settings.clone();
        let job = self
            .as_mut()
            .rust_mut()
            .controller
            .key_job(&settings, kind, key.as_deref());
        let Ok(job) = job else {
            return self.publish_settings();
        };
        let qt = self.qt_thread();
        let server_key = kind.starts_with("dexter:");
        thread::spawn(move || {
            let result = job.run();
            let _ = qt.queue(move |mut model| {
                let saved = result.is_ok();
                model.as_mut().rust_mut().controller.key_done(result);
                if saved {
                    model.as_mut().brain_offer();
                    model.as_mut().retry_start();
                    // A server's key may be what lets it answer: time Auto again.
                    if server_key {
                        model.as_mut().time_servers();
                    }
                }
                model.publish_settings();
            });
        });
    }

    fn copy_text(mut self: Pin<&mut Self>, kind: &QString) {
        match self.controller.copy_text(&kind.to_string()) {
            Ok(text) => {
                let kind = kind.to_string();
                crate::app::copy_to_clipboard(&QString::from(text.as_str()), settings_edit::clipboard_clear_ms(&kind));
                self.as_mut().rust_mut().controller.say("");
            }
            Err(why) => self.as_mut().rust_mut().controller.say(&why),
        }
        self.publish_settings();
    }

    fn shutdown(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().controller.mcp_stop();
        // A download stops too; its thread then removes what it fetched.
        self.engines.dexter_cancel();
        self.engines.small_cancel();
        if let Some(dexter) = &self.dexter {
            lock_dexter(dexter).close();
        }
    }

    /// A Dexter-1 server the app started goes when nothing uses it: the
    /// pointer mode left Auto, or Auto points elsewhere. Not while a check
    /// may be starting it (Auto's timing, or the one after an install).
    fn stop_unused_dexter(&self) {
        if settings::uses_local_dexter(&self.settings) || self.controller.testing() || self.engines.dexter_busy() {
            return;
        }
        if let Some(dexter) = self.dexter.clone() {
            // Its lock is held only for moments, but never on the GUI thread.
            thread::spawn(move || lock_dexter(&dexter).stop());
        }
    }

    fn engine_install(mut self: Pin<&mut Self>, kind: &QString) {
        match kind.to_string().as_str() {
            "dexter" => self.as_mut().install_dexter(),
            "small" => self.as_mut().pull_small(),
            _ => {}
        }
        self.publish_settings();
    }

    fn engine_cancel(self: Pin<&mut Self>, kind: &QString) {
        match kind.to_string().as_str() {
            "dexter" => self.engines.dexter_cancel(),
            "small" => self.engines.small_cancel(),
            _ => {}
        }
    }

    fn engine_remove(mut self: Pin<&mut Self>, kind: &QString) {
        match kind.to_string().as_str() {
            "dexter" => {
                let Some(dexter) = self.dexter.clone() else { return };
                if self.engines.dexter_busy() {
                    return;
                }
                // Auto's check may be starting it: wait for that.
                if self.controller.testing() {
                    self.as_mut()
                        .rust_mut()
                        .controller
                        .say("Wait until the servers are tested, then remove Dexter-1.");
                    return self.publish_settings();
                }
                let qt = self.qt_thread();
                thread::spawn(move || {
                    let result = lock_dexter(&dexter).remove();
                    let _ = qt.queue(move |mut model| {
                        model.as_mut().rust_mut().engines.dexter_removed(result);
                        model.as_mut().publish_settings();
                        // Auto may have been using it.
                        model.time_servers();
                    });
                });
            }
            "small" => self.as_mut().edit_settings("local_pointer", "", false),
            _ => {}
        }
        self.publish_settings();
    }

    /// Installs Dexter-1 on a thread, then starts it and times one step:
    /// too slow says so and offers removal; fast stays for Auto.
    fn install_dexter(mut self: Pin<&mut Self>) {
        let (Some(layout), Some(dexter)) = (self.engines_layout.clone(), self.dexter.clone()) else {
            self.as_mut()
                .rust_mut()
                .controller
                .say("There is no folder to install engines in.");
            return;
        };
        let Ok((plan, cancel)) = self.as_mut().rust_mut().engines.dexter_begin(layout.clone()) else {
            return;
        };
        let secrets = self.controller.secrets().clone();
        let qt = self.qt_thread();
        thread::spawn(move || {
            let ticks = qt.clone();
            let result = engines::install(
                &plan,
                &|p| {
                    let _ = ticks.queue(move |mut model| {
                        model.as_mut().rust_mut().engines.dexter_progress(p);
                        model.publish_settings();
                    });
                },
                &cancel,
            );
            let ok = result.is_ok();
            let _ = qt.queue(move |mut model| {
                model.as_mut().rust_mut().engines.dexter_installed(result);
                model.publish_settings();
            });
            if !ok {
                return;
            }
            let timing = engines::start_shared(&dexter).and_then(|url| {
                let here = pointer_auto::Candidate {
                    name: settings::THIS_PC.into(),
                    url,
                    allow_cleartext: false,
                };
                let command = crate::brain::brain_command();
                let mut got = pointer_auto::time_all(&command, &secrets, &[here], engines::FIRST_TIMING);
                got.pop().map_or_else(|| Err("no answer".into()), |(_, r)| r)
            });
            if let Ok(ms) = timing {
                let _ = engines::record_step_ms(&layout, ms);
            }
            if engines::verdict(timing.clone()).offers_removal() {
                lock_dexter(&dexter).stop();
            }
            let _ = qt.queue(move |mut model| {
                model.as_mut().rust_mut().engines.dexter_timed(timing);
                model.as_mut().publish_settings();
                model.time_servers();
            });
        });
    }

    /// `ollama pull` for the small pointer model on a thread; when it is
    /// there, Auto gets it as its second tier.
    fn pull_small(mut self: Pin<&mut Self>) {
        let Ok(cancel) = self.as_mut().rust_mut().engines.small_begin() else {
            return;
        };
        let ollama = self.engines.ollama().map(Path::to_path_buf);
        let qt = self.qt_thread();
        thread::spawn(move || {
            let ticks = qt.clone();
            let result = engines::ollama_pull(
                ollama.as_deref(),
                engines::SMALL_POINTER_MODEL,
                engines::ollama_models_dir().as_deref(),
                &|p| {
                    let _ = ticks.queue(move |mut model| {
                        model.as_mut().rust_mut().engines.small_progress(p);
                        model.publish_settings();
                    });
                },
                &cancel,
            );
            let _ = qt.queue(move |mut model| {
                let ok = result.is_ok();
                model.as_mut().rust_mut().engines.small_done(result);
                if ok {
                    model
                        .as_mut()
                        .edit_settings("local_pointer", engines::SMALL_POINTER_SPEC, false);
                }
                model.publish_settings();
            });
        });
    }

    fn test_pointer(self: Pin<&mut Self>) {
        self.time_servers();
    }

    /// Times every Dexter server on threads, then (when none is fast
    /// enough) the local pointer, and applies Auto's pick.
    fn time_servers(mut self: Pin<&mut Self>) {
        if !self.as_mut().rust_mut().controller.timing_begin() {
            return;
        }
        self.as_mut().publish_settings();
        let candidates = pointer_auto::candidates(&self.settings);
        let spec = self.settings.local_pointer.clone();
        let local_env = settings::local_pointer_env(&self.settings, &spec);
        let secrets = self.controller.secrets().clone();
        let server = self.dexter.clone();
        let auto = self.settings.pointer == PointerMode::Auto;
        let qt = self.qt_thread();
        thread::spawn(move || {
            let command = crate::brain::brain_command();
            // Dexter-1 installed here: started for the check unless the
            // install found this PC too slow (that time stands for it).
            let installed = server.as_ref().and_then(|d| lock_dexter(d).installed());
            let slow_here = installed
                .as_ref()
                .and_then(|i| i.step_ms)
                .filter(|ms| *ms >= pointer_auto::LIMIT_MS);
            let start_error = match (&server, &installed, slow_here) {
                (Some(d), Some(_), None) => engines::start_shared(d).err(),
                _ => None,
            };
            let mut dexter = pointer_auto::time_all(&command, &secrets, &candidates, pointer_auto::TIMEOUT);
            for (candidate, result) in &mut dexter {
                if candidate.url != settings::LOOPBACK_DEXTER_URL || result.is_ok() {
                    continue;
                }
                if let Some(ms) = slow_here {
                    *result = Ok(ms);
                } else if let Some(why) = &start_error {
                    *result = Err(why.clone());
                }
            }
            let mut timings = Timings { dexter, local: None };
            if !spec.is_empty() && matches!(pointer_auto::choose(&timings, pointer_auto::LIMIT_MS), Choice::None(_)) {
                let ms = pointer_auto::time_local(&command, &spec, &local_env, pointer_auto::TIMEOUT);
                timings.local = Some((spec, ms));
            }
            // Ours runs only while Auto uses it.
            let ours = auto
                && matches!(
                    pointer_auto::choose(&timings, pointer_auto::LIMIT_MS),
                    Choice::Server { candidate, .. } if candidate.url == settings::LOOPBACK_DEXTER_URL
                );
            if !ours && let Some(d) = &server {
                lock_dexter(d).stop();
            }
            let _ = qt.queue(move |model| model.timed(timings));
        });
    }

    fn timed(mut self: Pin<&mut Self>, timings: Timings) {
        let choice = self.as_mut().rust_mut().controller.timing_done(timings);
        let pick = match choice {
            Choice::Server { candidate, .. } => Some(AutoPick::Dexter(candidate)),
            Choice::Local { spec, .. } => Some(AutoPick::Local(spec)),
            Choice::None(_) => None,
        };
        if self.settings.auto_pointer != pick {
            self.as_mut().rust_mut().settings.auto_pointer = pick;
            if self.settings.pointer == PointerMode::Auto {
                self.as_mut().brain_offer();
            }
        }
        self.stop_unused_dexter();
        self.publish_settings();
    }

    fn new_mcp_token(self: Pin<&mut Self>) {
        self.mcp_start(true);
    }

    /// Starts the HTTP server for other apps on a thread (the token is made
    /// or read from the keyring there); the switch turns back off if it cannot.
    fn mcp_start(mut self: Pin<&mut Self>, fresh_token: bool) {
        let job = self.as_mut().rust_mut().controller.mcp_job(fresh_token);
        self.as_mut().publish_settings();
        let qt = self.qt_thread();
        thread::spawn(move || {
            let result = job.run();
            let _ = qt.queue(move |model| model.mcp_started(result));
        });
    }

    fn mcp_started(mut self: Pin<&mut Self>, result: Result<McpServer, McpError>) {
        let path = settings::settings_path();
        let loaded = path.as_deref().and_then(|p| Settings::load(p).ok());
        // The switch may have been turned off while the server started.
        let wanted = loaded.as_ref().is_some_and(|s| s.mcp_http);
        match result {
            Ok(server) if !wanted => {
                drop(server);
                self.as_mut().rust_mut().controller.mcp_stop();
            }
            result => {
                let mut saved = loaded.unwrap_or_else(|| self.settings.clone());
                self.as_mut().rust_mut().controller.mcp_started(&mut saved, result);
                // A start that failed turns the switch back off, in the file too.
                if wanted
                    && !saved.mcp_http
                    && let Some(path) = path
                    && saved.save(&path).is_ok()
                {
                    self.as_mut().refresh_settings();
                }
            }
        }
        self.publish_settings();
    }

    fn drive_locked(self: Pin<&mut Self>) {
        let why = if !self.drive_platform {
            DRIVE_LOCKED_HERE
        } else {
            DRIVE_NEEDS_CONSENT
        };
        self.tell(why);
    }

    fn give_drive_consent(mut self: Pin<&mut Self>) {
        let saved = settings::settings_path()
            .ok_or_else(|| "there is no settings folder".to_string())
            .and_then(|path| Settings::consent_to_drive(&path));
        if let Err(e) = saved {
            return self.tell(&format!("{CONSENT_NOT_SAVED} {e}"));
        }
        // The saved file is read as Settings always are, so new sessions,
        // the brain and the mode switch all learn it.
        self.as_mut().refresh_settings();
        let allowed = self.drive_consent && self.drive_platform;
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.set_mode(Mode::Drive, allowed);
        }
        self.publish();
    }

    /// Show `why` where refusals show.
    fn tell(mut self: Pin<&mut Self>, why: &str) {
        match self.as_mut().rust_mut().ui.as_mut() {
            Some(ui) => ui.refuse(why),
            None => self.as_mut().rust_mut().offline = why.into(),
        }
        self.publish();
    }

    fn list_apps(self: Pin<&mut Self>) {
        let apps = self.apps.clone();
        let qt = self.qt_thread();
        thread::spawn(move || {
            let list = match apps {
                Some(apps) => (apps.lock().unwrap_or_else(PoisonError::into_inner))().unwrap_or_else(|e| {
                    eprintln!("freefall-tray: no apps to choose from: {e}");
                    Vec::new()
                }),
                None => Vec::new(),
            };
            let json = apps_json(&list);
            let _ = qt.queue(move |model| model.apps_listed(QString::from(json.as_str())));
        });
    }

    pub(crate) fn set_target(mut self: Pin<&mut Self>, pid: i32, start: &QString, name: &QString) {
        let (Ok(pid), Ok(start_time)) = (u32::try_from(pid), start.to_string().parse::<u64>()) else {
            return;
        };
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.set_target(Some(Target {
                binding: TargetBinding { pid, start_time },
                name: name.to_string(),
            }));
        }
        self.publish();
    }

    fn set_screens(mut self: Pin<&mut Self>, screens: &QString, platform: &QString) {
        let qt: Vec<QtScreen> = serde_json::from_str(&screens.to_string()).unwrap_or_default();
        let primary = overlay::primary(&qt);
        let screens = overlay::screens(&qt, &platform.to_string());
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.set_screens(screens.clone(), primary);
        }
        if let Some(known) = &self.displays {
            *known.lock().unwrap_or_else(PoisonError::into_inner) = screens.clone();
        }
        let mut model = self.as_mut().rust_mut();
        model.screens = screens;
        model.primary = primary;
        self.publish();
    }

    /// An assistant sent something.
    fn drain(mut self: Pin<&mut Self>) {
        let now = self.now();
        let mut failed = false;
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.drain(now);
            failed = ui.take_failed_task();
        }
        self.as_mut().publish();
        // A brain change that waited for the last task goes ahead.
        self.as_mut().brain_if_idle();
        // A task failed while Auto's server was in use: it may be gone, so
        // the next one (or none) is picked.
        if failed && self.settings.pointer == PointerMode::Auto && self.settings.auto_pointer.is_some() {
            self.time_servers();
        }
    }

    /// Hand the current view to QML; only what changed is announced.
    fn publish(mut self: Pin<&mut Self>) {
        let now = self.now();
        let view = self.ui.as_ref().map(Assistants::overlay).unwrap_or_default();
        let overlay = QString::from(serde_json::to_string(&view).unwrap_or_else(|_| "{}".into()).as_str());
        if self.overlay != overlay {
            self.as_mut().rust_mut().overlay = overlay;
            self.as_mut().overlay_changed();
        }
        let rows = self.ui.as_ref().map(Assistants::activity).unwrap_or_default();
        let activity = QString::from(serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into()).as_str());
        if self.activity != activity {
            self.as_mut().rust_mut().activity = activity;
            self.as_mut().activity_changed();
        }
        let listening = self.ui.as_ref().is_some_and(Assistants::listening);
        if self.listening != listening {
            self.as_mut().rust_mut().listening = listening;
            self.as_mut().listening_changed();
        }
        let (cards, (headline, tone), refusal, mode, private, target, next) = match &self.ui {
            Some(ui) => (
                ui.cards(),
                ui.headline_and_tone(),
                ui.refusal().unwrap_or("").to_string(),
                ui.mode().as_str(),
                ui.private(),
                ui.target().map(|t| t.name.clone()).unwrap_or_default(),
                ui.next_close_at()
                    .map_or(-1, |at| ((at - now).max(0.0) * 1000.0).ceil() as i32),
            ),
            None => (
                offline_cards(),
                (BRAIN_DISCONNECTED, "disconnected"),
                self.offline.clone(),
                Mode::DryRun.as_str(),
                false,
                String::new(),
                -1,
            ),
        };
        let json = QString::from(serde_json::to_string(&cards).unwrap_or_else(|_| "[]".into()).as_str());
        if self.cards != json {
            self.as_mut().rust_mut().cards = json;
            self.as_mut().cards_changed();
        }
        let headline = QString::from(headline);
        if self.headline != headline {
            self.as_mut().rust_mut().headline = headline;
            self.as_mut().headline_changed();
        }
        let tone = QString::from(tone);
        if self.headline_tone != tone {
            self.as_mut().rust_mut().headline_tone = tone;
            self.as_mut().headline_tone_changed();
        }
        let refusal = QString::from(refusal.as_str());
        if self.refusal != refusal {
            self.as_mut().rust_mut().refusal = refusal;
            self.as_mut().refusal_changed();
        }
        let mode = QString::from(mode);
        if self.mode != mode {
            self.as_mut().rust_mut().mode = mode;
            self.as_mut().mode_changed();
        }
        if self.private_mode != private {
            self.as_mut().rust_mut().private_mode = private;
            self.as_mut().private_mode_changed();
        }
        let target = QString::from(target.as_str());
        if self.target_name != target {
            self.as_mut().rust_mut().target_name = target;
            self.as_mut().target_name_changed();
        }
        if self.next_close_ms != next {
            self.as_mut().rust_mut().next_close_ms = next;
            self.as_mut().next_close_ms_changed();
        }
    }
}
