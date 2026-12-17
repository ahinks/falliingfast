//! The popover's side of the Rust core, on the GUI thread.
//!
//! [`Assistants`] holds what the popover shows and does what it asks: it
//! routes requests through the coordinator, starts tasks under the input
//! lease, opens and reopens assistant sessions, applies their events and
//! turns all of it into cards. It touches no Qt, so it is tested without one.
//!
//! [`qobject::AssistantsModel`] is the QObject QML binds to. It forwards to
//! an `Assistants` and publishes the cards as JSON. Assistant threads wake it
//! through `qt_thread().queue`; it never polls, and runs a timer only while an
//! extra assistant counts down to its automatic close.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::Mode;
use serde::Serialize;

use crate::assistant::{AssistantEvent, AssistantHandle, Notify, Outcome, on_event};
use crate::capture::SharedCapture;
use crate::coordinator::{AssistantId, AssistantState, Coordinator, ModeChange, Route};
use crate::lease::{Lease, LeaseDecision};
use crate::platform_flags;
use crate::settings::{self, Look, Settings};

/// Every card says this while its brain is away (and the popover's headline).
pub const BRAIN_DISCONNECTED: &str = "Brain disconnected";
/// Private mode sees only the chosen app; without one nothing runs.
pub const NO_APP_CHOSEN: &str = "Choose an app for Private mode first.";
/// The app's own answer to "can you hear me" while the assistant is busy.
pub const HEARD: &str = "Yes, I can hear you.";
/// A card before its first task.
pub const NO_TASK: &str = "No task yet";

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
}

/// One open assistant: its session and what its card shows.
struct Slot {
    handle: AssistantHandle,
    capture: Arc<SharedCapture>,
    spec: SessionSpec,
    /// None until its session reports in.
    connected: Option<bool>,
    title: String,
    detail: String,
    /// A request waiting for the input lease.
    waiting: Option<String>,
}

impl Slot {
    /// What the card shows from an event.
    fn show(&mut self, event: &AssistantEvent) {
        match event {
            AssistantEvent::Connected => self.connected = Some(true),
            AssistantEvent::Disconnected => self.connected = Some(false),
            AssistantEvent::Label(text) | AssistantEvent::Say(text) | AssistantEvent::Error(text) => {
                self.detail = text.clone()
            }
            AssistantEvent::Confirm(request) => self.detail = request.summary.clone(),
            AssistantEvent::Task(task) if !task.title.is_empty() => self.title = task.title.clone(),
            _ => {}
        }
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
        };
        let first = ui.coordinator.selected();
        let spec = ui.spec_for(first);
        ui.open(first, spec)?;
        Ok(ui)
    }

    /// A typed (or, from Task 13, spoken) request.
    pub fn submit(&mut self, text: &str, now: f64) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.refusal = None;
        if self.private && self.target.is_none() {
            // Without an app, a Private session would see the whole screen.
            self.refusal = Some(NO_APP_CHOSEN.into());
            return;
        }
        match self.coordinator.route(text, None, now) {
            Route::Run(id, request) => self.start(id, request, now),
            Route::Open(id, request) => {
                // A reused extra starts over: a fresh session, its history gone.
                self.drop_slot(id);
                self.start(id, request, now);
            }
            Route::AnswerHearing(id) => {
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.detail = HEARD.into();
                }
            }
            Route::Queue(..) => {}
            Route::Refuse(copy) => self.refusal = Some(copy.into()),
        }
        self.settle();
    }

    /// The mode switch. Drive only with the person's consent and Drive
    /// unlocked on this platform; false (and nothing changes) otherwise.
    pub fn set_mode(&mut self, mode: Mode, drive_allowed: bool) -> bool {
        if mode == Mode::Drive && !drive_allowed {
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
        self.private = on;
        self.reopen_if_idle(self.coordinator.selected());
    }

    pub fn private(&self) -> bool {
        self.private
    }

    /// The app for Background and Private sessions.
    pub fn set_target(&mut self, target: Option<Target>) {
        self.target = target;
        self.reopen_if_idle(self.coordinator.selected());
    }

    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// Stop on a card: its task is cancelled and its queue cleared.
    pub fn stop(&mut self, id: AssistantId, now: f64) {
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.waiting = None;
            slot.handle.stop(&mut self.coordinator, &self.lease, now);
        }
        self.settle();
    }

    /// The × on an extra assistant's card: it closes now. Never the first.
    pub fn close(&mut self, id: AssistantId) {
        if self.coordinator.close(id) {
            self.drop_slot(id);
            self.settle();
        }
    }

    /// The pointer is over a card: its automatic close waits.
    pub fn hover(&mut self, id: AssistantId, on: bool, now: f64) {
        self.coordinator.set_hovered(id, on, now);
    }

    /// Close the extra assistants whose countdown ran out.
    pub fn tick(&mut self, now: f64) {
        for id in self.coordinator.tick(now) {
            self.drop_slot(id);
        }
        self.settle();
    }

    /// When `tick` next has something to do; None while no countdown runs.
    pub fn next_close_at(&self) -> Option<f64> {
        self.coordinator.next_close_at()
    }

    /// Apply what the assistants sent.
    pub fn drain(&mut self, now: f64) {
        let ids: Vec<AssistantId> = self.slots.keys().copied().collect();
        for id in ids {
            // The slot can change (a reopen) or go while its events apply.
            while let Some(slot) = self.slots.get_mut(&id) {
                let Ok(event) = slot.handle.events().try_recv() else {
                    break;
                };
                let outcome = on_event(&slot.handle, &event, &mut self.coordinator, &self.lease, now);
                if outcome == Outcome::Stale {
                    continue;
                }
                slot.show(&event.event);
                if let Outcome::RunNext(request) = outcome {
                    self.start(id, request, now);
                }
            }
        }
        self.settle();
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
                let (status, tone) = status(a.state(), connected);
                let title = slot.map(|s| s.title.as_str()).filter(|t| !t.is_empty());
                Card {
                    aid: a.id().0,
                    number: a.id().0 + 1,
                    title: title.unwrap_or(NO_TASK).to_string(),
                    status: status.to_string(),
                    tone,
                    detail: slot.map(|s| s.detail.clone()).unwrap_or_default(),
                    queued: a.queued(),
                    busy: busy(a.state()),
                    closable: at > 0,
                }
            })
            .collect();
        cards.sort_by_key(|c| c.aid);
        cards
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
            handle,
            capture,
            spec,
            connected: None,
            title: String::new(),
            detail: String::new(),
            waiting: None,
        };
        if let Some(old) = self.slots.remove(&id) {
            slot.title = old.title;
            slot.detail = old.detail;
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
        let Some(slot) = self.slots.get_mut(&id) else { return };
        slot.title = request.clone();
        slot.detail.clear();
        let binding = spec.target.as_ref().map(|t| t.binding);
        match lock(&self.lease).request(id, spec.mode, binding) {
            LeaseDecision::Wait(copy) => {
                self.coordinator.set_state(id, AssistantState::WaitingForInput);
                slot.detail = copy.to_string();
                slot.waiting = Some(request);
            }
            LeaseDecision::Granted | LeaseDecision::NotNeeded => {
                slot.waiting = None;
                slot.handle.send_text(&request);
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
                slot.handle.send_text(&request);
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

fn busy(state: AssistantState) -> bool {
    matches!(
        state,
        AssistantState::Queued
            | AssistantState::Running
            | AssistantState::WaitingForApproval
            | AssistantState::WaitingForInput
    )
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

fn lock(lease: &Mutex<Lease>) -> MutexGuard<'_, Lease> {
    lease.lock().unwrap_or_else(PoisonError::into_inner)
}

fn mode_from(name: &str) -> Option<Mode> {
    [Mode::DryRun, Mode::Guide, Mode::Background, Mode::Drive]
        .into_iter()
        .find(|m| m.as_str() == name)
}

fn look_name(look: Look) -> &'static str {
    match look {
        Look::FollowSystem => "FollowSystem",
        Look::LiquidGlass => "LiquidGlass",
        Look::SmokedGlass => "SmokedGlass",
    }
}

// ------------------------------------------------------------------ starting

/// Starts the brain and the first assistant, off the GUI thread (starting a
/// brain blocks). `Notify` wakes the GUI thread after each assistant event.
pub type Launch = Box<dyn FnOnce(Notify) -> Result<Assistants, String> + Send>;

static LAUNCH: Mutex<Option<Launch>> = Mutex::new(None);

/// How the app starts its assistants, handed over by `main` before the UI
/// loads. Without it (the self-test, renders, and until the platform
/// backends are wired in) the popover stays offline.
pub fn install(launch: Launch) {
    *LAUNCH.lock().unwrap_or_else(PoisonError::into_inner) = Some(launch);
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
        /// Settings value; `next_close_ms` is -1 while no countdown runs.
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
    ui: Option<Assistants>,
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
            ui: None,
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
    }]
}

impl cxx_qt::Initialize for qobject::AssistantsModel {
    fn initialize(self: Pin<&mut Self>) {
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
        let Some(launch) = LAUNCH.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return;
        };
        let qt = self.qt_thread();
        let waker = qt.clone();
        let notify: Notify = Arc::new(move || {
            // The GUI thread is gone when this fails: nothing left to wake.
            let _ = waker.queue(|model| model.drain());
        });
        thread::spawn(move || {
            let started = launch(notify);
            let _ = qt.queue(move |mut model| {
                match started {
                    Ok(ui) => {
                        model.as_mut().rust_mut().ui = Some(ui);
                        // The assistants may have reported (Connected, or a
                        // brain that is down) before this ran; their wake-up
                        // found no `ui` then. Apply what waits now.
                        model.drain();
                    }
                    Err(e) => {
                        model.as_mut().rust_mut().offline = e;
                        model.publish();
                    }
                }
            });
        });
    }

    fn submit(mut self: Pin<&mut Self>, text: &QString) {
        let now = self.now();
        match self.as_mut().rust_mut().ui.as_mut() {
            Some(ui) => ui.submit(&text.to_string(), now),
            None => self.as_mut().rust_mut().offline = BRAIN_DISCONNECTED.into(),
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

    fn set_private(mut self: Pin<&mut Self>, on: bool) {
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

    fn hover(mut self: Pin<&mut Self>, id: i32, on: bool) {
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

    /// An assistant sent something.
    fn drain(mut self: Pin<&mut Self>) {
        let now = self.now();
        if let Some(ui) = self.as_mut().rust_mut().ui.as_mut() {
            ui.drain(now);
        }
        self.publish();
    }

    /// Hand the current view to QML; only what changed is announced.
    fn publish(mut self: Pin<&mut Self>) {
        let now = self.now();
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
