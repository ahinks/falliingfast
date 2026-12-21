//! One assistant: a brain session on a thread of its own, driven from the GUI
//! thread through an [`AssistantHandle`].
//!
//! Each assistant thread owns a core `Client` over its own WebSocket. It
//! sleeps until the brain sends something or the GUI asks for something: the
//! transport's reader thread wakes it when something arrived, so an idle
//! assistant runs no timers. While a task runs it sends a frame on every
//! shared capture tick. A lost brain is reported once and
//! retried with a backoff of 0.5 s doubling to 8 s; a request sent while it
//! is away is not kept for later but ends at once, reported as Disconnected.
//!
//! Every event carries a generation. Starting a task or stopping one moves
//! the handle to a new generation, and [`on_event`] ignores events from an
//! older one: a "done" that arrives after a stop, or from an assistant whose
//! id was reused after a close, changes nothing. Connected and Disconnected
//! are about the session, not a task, and always apply.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Accessibility, Backends};
use freefall_client_core::lines::{self, Line};
use freefall_client_core::privacy::ProcessProbe;
use freefall_client_core::protocol::{BrainEvent, ConfirmRequest, KindUsage, Target, TaskUpdated};
use freefall_client_core::safety::{UserEvent, UserEventKind};
use freefall_client_core::session::{ANOTHER_FREEFALL, NOT_OURS};
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{Client, ClientConfig};

use crate::brain::BrainUrl;
use crate::capture::{SharedCapture, next_tick};
use crate::coordinator::{AssistantId, AssistantState, Coordinator};
use crate::lease::{Lease, LeasedAccessibility, LeasedInput, SharedInput};
use crate::overlay::{self, Mark};
use crate::takeover;

/// The first wait before reconnecting to a lost brain; it doubles up to
/// `RECONNECT_MAX`.
pub const RECONNECT_FIRST: Duration = Duration::from_millis(500);
pub const RECONNECT_MAX: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a read waits once something arrived: long enough for
/// the rest of a message already on its way, short enough not to stall.
const READ_WAIT: Duration = Duration::from_millis(1);

#[derive(Debug, Clone, PartialEq)]
pub enum AssistantEvent {
    /// A session is open (again): requests go to the brain now.
    Connected,
    Label(String),
    Say(String),
    /// What the user said (push to talk), with the brain's id for it (a
    /// request made of these words passes it on, so its task counts the
    /// speech) and what transcribing it used.
    Transcript {
        text: String,
        id: Option<String>,
        usage: Option<KindUsage>,
    },
    /// The brain asks before a risky step: show the pill, answer with
    /// [`AssistantHandle::answer_confirm`].
    Confirm(ConfirmRequest),
    /// The pill's answer reached the brain (an answer to a pill the session
    /// no longer waits for is dropped and sends nothing).
    Answered {
        approved: bool,
    },
    /// An ink line to draw (or Clear), in global points.
    Ink(Mark),
    /// Where a command acts, for the drop: in global points (mapped through
    /// the frame the brain looked at), with the brain's display.
    Point(Target),
    /// Boxed: usage made it the largest event by far.
    Task(Box<TaskUpdated>),
    /// The task this assistant was asked to do is over. Its keys and buttons
    /// were let go of first.
    Finished {
        failed: bool,
    },
    Error(String),
    /// The brain could not turn the speech into words (silence, no key, too long).
    AudioFailed(String),
    /// The brain is gone: its task and any pill with it. Reported once per
    /// outage, and again for each request sent during it (which is dropped);
    /// the assistant reconnects by itself.
    Disconnected,
}

/// An event and the generation of the handle it was sent under.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub generation: u64,
    pub event: AssistantEvent,
}

/// Builds the backends for each session the assistant opens (one per
/// connection; a session is reopened after a stop or a lost brain).
pub type MakeBackends = Box<dyn FnMut() -> Backends + Send>;

/// Called on the assistant's thread after each event is sent, so the GUI
/// thread can be woken to read it (it never polls).
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// Asked by the session's user monitor before each command: the user took
/// the pointer from this assistant (Wayland's takeover watch,
/// `takeover::holder_took_over`). The session then hears a pointer move.
pub type TookOver = Arc<dyn Fn() -> bool + Send + Sync>;

/// The usual backends: the shared capture stream, the shared OS input behind
/// the lease, the assistant's own accessibility (acting behind the lease as
/// well) and its process probe.
pub fn leased_backends(
    id: AssistantId,
    capture: Arc<SharedCapture>,
    input: SharedInput,
    lease: Arc<Mutex<Lease>>,
    mut own: impl FnMut() -> (Box<dyn Accessibility>, Box<dyn ProcessProbe>) + Send + 'static,
) -> MakeBackends {
    Box::new(move || {
        let (ax, probe) = own();
        Backends {
            capture: capture.handle(),
            ax: Box::new(LeasedAccessibility::new(ax, lease.clone(), id)),
            input: Box::new(LeasedInput::new(input.clone(), lease.clone(), id)),
            probe,
        }
    })
}

/// The brain and the core client are shared with Freefall, the project this
/// app grew from, and call themselves that; what the user reads here carries
/// this app's name.
fn our_name(text: &str) -> String {
    text.replace("Freefall", "Falling Fast")
}

/// Generations are unique in the process, so a handle never takes one an
/// earlier handle for the same id used.
fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// How a request reached the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    Typed,
    /// Spoken, with this session's transcript id: its task counts the speech.
    Transcript(String),
    /// Spoken, but transcribed by another session: marked voice only.
    Spoken,
}

enum Command {
    /// A request (and how it was said); it starts a task in this generation.
    Text(String, Said, u64),
    Audio(Vec<u8>),
    /// End of push to talk; with a generation it starts a task.
    EndAudio {
        transcribe_only: bool,
        generation: Option<u64>,
    },
    Confirm(String, bool),
    Stop(u64),
}

enum Msg {
    Command(Command),
    /// This connection has something to read.
    Readable(u64),
    Close,
}

/// The GUI thread's side of one assistant. Dropping it ends the assistant's
/// thread (stopping its task first).
pub struct AssistantHandle {
    id: AssistantId,
    tx: Sender<Msg>,
    events: Receiver<Event>,
    generation: Cell<u64>,
    /// Set by a stop, read by the session before each command, so a stop
    /// lands between two commands of a batch.
    stop: Arc<AtomicBool>,
    /// A session with the brain is open now.
    connected: Arc<AtomicBool>,
}

impl AssistantHandle {
    /// A `brain` the app started brings its owner token, proven on each
    /// connection; a plain address is used unverified.
    pub fn spawn(
        id: AssistantId,
        cfg: ClientConfig,
        brain: impl Into<BrainUrl>,
        backends: MakeBackends,
    ) -> AssistantHandle {
        Self::spawn_notifying(id, cfg, brain, backends, Arc::new(|| {}), Arc::new(|| false))
    }

    /// As `spawn`; `notify` runs after each event is sent, and `took_over`
    /// tells the session the user took the pointer back.
    pub fn spawn_notifying(
        id: AssistantId,
        cfg: ClientConfig,
        brain: impl Into<BrainUrl>,
        backends: MakeBackends,
        notify: Notify,
        took_over: TookOver,
    ) -> AssistantHandle {
        let (tx, rx) = channel();
        let (events_tx, events) = channel();
        let generation = next_generation();
        let stop = Arc::new(AtomicBool::new(false));
        let connected = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            cfg,
            brain: brain.into(),
            make: backends,
            rx,
            wake: tx.clone(),
            events: events_tx.clone(),
            notify: notify.clone(),
            stop: stop.clone(),
            took_over,
            connected: connected.clone(),
            serial: 0,
        };
        let started = thread::Builder::new()
            .name(format!("assistant-{}", id.0))
            .spawn(move || worker.run(generation));
        if let Err(e) = started {
            let _ = events_tx.send(Event {
                generation,
                event: AssistantEvent::Error(format!("the assistant could not start: {e}")),
            });
            notify();
        }
        AssistantHandle {
            id,
            tx,
            events,
            generation: Cell::new(generation),
            stop,
            connected,
        }
    }

    pub fn id(&self) -> AssistantId {
        self.id
    }

    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// The generation events are sent under now.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    /// True for events sent under the handle's current generation.
    pub fn is_current(&self, generation: u64) -> bool {
        self.generation.get() == generation
    }

    /// A session with the brain is open now. The GUI's view follows the
    /// Connected and Disconnected events; this answers at once.
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    fn new_generation(&self) -> u64 {
        let generation = next_generation();
        self.generation.set(generation);
        generation
    }

    fn send(&self, command: Command) {
        // A closed channel means the thread ended; the handle just goes quiet.
        let _ = self.tx.send(Msg::Command(command));
    }

    /// Send a request; its task runs in a new generation. A request sent
    /// while the brain is away is dropped and answered with Disconnected.
    pub fn send_text(&self, text: &str) {
        let generation = self.new_generation();
        self.send(Command::Text(text.to_string(), Said::Typed, generation));
    }

    /// A request, saying how it was said: from this session's transcript
    /// (its task counts that speech), or spoken elsewhere (marked voice).
    pub fn send_said(&self, text: &str, said: Said) {
        let generation = self.new_generation();
        self.send(Command::Text(text.to_string(), said, generation));
    }

    /// Push-to-talk audio, PCM16 24 kHz mono.
    pub fn send_audio(&self, pcm: Vec<u8>) {
        self.send(Command::Audio(pcm));
    }

    /// End push to talk. `transcribe_only` asks for the words alone
    /// (`AssistantEvent::Transcript`); otherwise the speech is a request and
    /// starts a task.
    pub fn end_audio(&self, transcribe_only: bool) {
        let generation = (!transcribe_only).then(|| self.new_generation());
        self.send(Command::EndAudio {
            transcribe_only,
            generation,
        });
    }

    /// Answer the pill. The task runs on (or ends, after a No). An answer to
    /// a pill the session no longer waits for is dropped; one that reaches
    /// the brain comes back as `Answered`, which [`on_event`] applies.
    pub fn answer_confirm(&self, confirm_id: &str, approved: bool) {
        self.send(Command::Confirm(confirm_id.to_string(), approved));
    }

    /// Stop this assistant: its task is cancelled and its queue cleared
    /// (coordinator), its input grant is released (lease), then its thread
    /// lets go of its keys and answers a pending pill No.
    pub fn stop(&self, coordinator: &mut Coordinator, lease: &Mutex<Lease>, now: f64) {
        coordinator.stop(self.id, now);
        lock(lease).release(self.id);
        self.cancel();
    }

    /// The thread's part of a stop. Events sent before it are stale from now on.
    fn cancel(&self) {
        let generation = self.new_generation();
        self.stop.store(true, Ordering::SeqCst);
        self.send(Command::Stop(generation));
    }

    /// The × on its card: release its input grant, then end its thread (which
    /// stops a running task and lets go of its keys).
    pub fn close(self, lease: &Mutex<Lease>) {
        lock(lease).release(self.id);
    }
}

impl Drop for AssistantHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Close);
    }
}

/// Esc twice, Super+Esc or a spoken stop: every assistant stops. Every task
/// is cancelled and every queue cleared, nobody holds input any more, then
/// each thread lets go of its keys and answers its pill No.
pub fn stop_everything<'a>(
    assistants: impl IntoIterator<Item = &'a AssistantHandle> + Clone,
    coordinator: &mut Coordinator,
    lease: &Mutex<Lease>,
    now: f64,
) {
    for a in assistants.clone() {
        coordinator.stop(a.id, now);
    }
    lock(lease).stop_all();
    for a in assistants {
        a.cancel();
    }
}

/// What applying an event asks of the caller.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// From an older generation: ignore it (do not show it either).
    Stale,
    Applied,
    /// The task ended and this queued request is the assistant's next: send it.
    RunNext(String),
}

/// Apply an assistant's event to the coordinator and the lease, on the GUI
/// thread: a pill is waiting for approval, an approved one runs on; a
/// finished or lost task ends (and frees its input grant), handing over the
/// next queued request.
pub fn on_event(
    handle: &AssistantHandle,
    event: &Event,
    coordinator: &mut Coordinator,
    lease: &Mutex<Lease>,
    now: f64,
) -> Outcome {
    // The session's own news applies whatever task it came in.
    let lifecycle = matches!(event.event, AssistantEvent::Connected | AssistantEvent::Disconnected);
    if !lifecycle && !handle.is_current(event.generation) {
        return Outcome::Stale;
    }
    let id = handle.id;
    let next = match &event.event {
        AssistantEvent::Confirm(_) => {
            coordinator.set_state(id, AssistantState::WaitingForApproval);
            None
        }
        AssistantEvent::Answered { approved: true } => {
            coordinator.set_state(id, AssistantState::Running);
            None
        }
        AssistantEvent::Finished { failed } => {
            lock(lease).release(id);
            if *failed {
                coordinator.failed(id, now)
            } else {
                coordinator.finished(id, now)
            }
        }
        AssistantEvent::Disconnected => {
            lock(lease).release(id);
            coordinator.failed(id, now)
        }
        _ => None,
    };
    next.map_or(Outcome::Applied, Outcome::RunNext)
}

fn lock(lease: &Mutex<Lease>) -> MutexGuard<'_, Lease> {
    lease.lock().unwrap_or_else(PoisonError::into_inner)
}

// ------------------------------------------------------------------ the thread

struct Worker {
    cfg: ClientConfig,
    brain: BrainUrl,
    make: MakeBackends,
    rx: Receiver<Msg>,
    /// For the transports' reader threads.
    wake: Sender<Msg>,
    events: Sender<Event>,
    notify: Notify,
    stop: Arc<AtomicBool>,
    took_over: TookOver,
    connected: Arc<AtomicBool>,
    /// Numbers connections, so the reader of an old one wakes nothing.
    serial: u64,
}

/// One open session.
struct Session {
    client: Client<WsTransport>,
    serial: u64,
    /// A `Readable` is on its way: more data needs no second one.
    woken: Arc<AtomicBool>,
    task: Task,
    next_frame: Instant,
    /// The task ids this session has heard of: the brain repeats earlier
    /// tasks' last reports, and only a new one can answer a request.
    seen: std::collections::HashSet<String>,
}

/// The task running in the session.
#[derive(Default)]
struct Task {
    /// A request went out and the brain has not named its task yet.
    asked: bool,
    id: Option<String>,
    /// This assistant asked for it (not the brain on its own, for an outside
    /// AI): only then is its end reported.
    requested: bool,
    failed: bool,
}

impl Task {
    fn running(&self) -> bool {
        self.asked || self.id.is_some()
    }
}

enum End {
    Closed,
    /// Stopped: open a fresh session at once (a stopped session never acts again).
    Reopen,
    Lost,
}

/// After `serve` or a command: go on, or end the session this way.
type Flow = Result<(), End>;

impl Worker {
    fn run(mut self, first_generation: u64) {
        let generation = Rc::new(Cell::new(first_generation));
        let mut backoff = RECONNECT_FIRST;
        let (mut reported, mut explained) = (false, false);
        loop {
            match self.connect(&generation) {
                Ok(mut session) => {
                    backoff = RECONNECT_FIRST;
                    (reported, explained) = (false, false);
                    self.connected.store(true, Ordering::SeqCst);
                    self.emit(&generation, AssistantEvent::Connected);
                    let end = self.serve(&mut session, &generation);
                    // The client lets go of its keys before anyone hears the brain is gone.
                    drop(session);
                    match end {
                        End::Closed => return,
                        End::Reopen => continue,
                        End::Lost => {
                            self.disconnected(&generation);
                            reported = true;
                        }
                    }
                }
                Err(why) => {
                    // A brain that is not ours does not get better by
                    // waiting: say it once, the user has to act.
                    if !explained && (why.starts_with(NOT_OURS) || why == ANOTHER_FREEFALL) {
                        self.emit(&generation, AssistantEvent::Error(why));
                        explained = true;
                    }
                    if !reported {
                        self.disconnected(&generation);
                        reported = true;
                    }
                }
            }
            if !self.wait(backoff, &generation) {
                return;
            }
            backoff = (backoff * 2).min(RECONNECT_MAX);
        }
    }

    fn emit(&self, generation: &Cell<u64>, event: AssistantEvent) {
        let event = match event {
            AssistantEvent::Error(why) => AssistantEvent::Error(our_name(&why)),
            AssistantEvent::AudioFailed(why) => AssistantEvent::AudioFailed(our_name(&why)),
            other => other,
        };
        // The handle is gone: its Close is queued and ends the thread.
        if self
            .events
            .send(Event {
                generation: generation.get(),
                event,
            })
            .is_ok()
        {
            (self.notify)();
        }
    }

    fn disconnected(&self, generation: &Cell<u64>) {
        self.connected.store(false, Ordering::SeqCst);
        self.emit(generation, AssistantEvent::Disconnected);
    }

    /// Wait out a reconnect delay. A request that comes meanwhile is not
    /// kept: its task ends at once as Disconnected, so no card shows it
    /// running on a brain that is not there. False when the assistant was
    /// closed.
    fn wait(&mut self, delay: Duration, generation: &Cell<u64>) -> bool {
        let until = Instant::now() + delay;
        loop {
            let msg = match self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(msg) => msg,
                Err(RecvTimeoutError::Timeout) => return true,
                Err(RecvTimeoutError::Disconnected) => return false,
            };
            match msg {
                Msg::Close => return false,
                Msg::Readable(_) => {}
                Msg::Command(Command::Stop(g)) => {
                    generation.set(g);
                    self.stop.store(false, Ordering::SeqCst);
                }
                // No session: no pill to answer, no one to hear the audio.
                Msg::Command(Command::Confirm(..) | Command::Audio(_)) => {}
                Msg::Command(Command::Text(_, _, g)) => {
                    generation.set(g);
                    self.disconnected(generation);
                }
                Msg::Command(Command::EndAudio { generation: g, .. }) => {
                    if let Some(g) = g {
                        generation.set(g);
                    }
                    self.disconnected(generation);
                }
            }
        }
    }

    fn connect(&mut self, generation: &Rc<Cell<u64>>) -> Result<Session, String> {
        self.serial += 1;
        let woken = Arc::new(AtomicBool::new(false));
        let (wake, serial, waking) = (self.wake.clone(), self.serial, woken.clone());
        let transport = WsTransport::connect_waking(self.brain.as_str(), CONNECT_TIMEOUT, move || {
            if !waking.swap(true, Ordering::SeqCst) {
                let _ = wake.send(Msg::Readable(serial));
            }
        })?;
        // Read once the brain answers: a restarted one has a new token, set
        // before it could listen.
        let mut cfg = self.cfg.clone();
        cfg.owner_token = self.brain.owner_token();
        // The real mouse and keyboard only for the brain this app started: a
        // program that merely answers on the port has proven nothing.
        cfg.drive_consent &= cfg.owner_token.is_some();
        let mut client = Client::new(cfg, transport, (self.make)());
        let (events, notify, ink_generation) = (self.events.clone(), self.notify.clone(), generation.clone());
        client.set_overlay(Box::new(move |ink, _target, mapping| {
            // A clear needs no frame; a line without its frame's mapping
            // has no place on screen.
            let Some(mark) = overlay::mark_for(*ink, mapping.as_ref()) else {
                return false;
            };
            let sent = events
                .send(Event {
                    generation: ink_generation.get(),
                    event: AssistantEvent::Ink(mark),
                })
                .is_ok();
            if sent {
                notify();
            }
            sent
        }));
        let (stop, took_over, clock) = (self.stop.clone(), self.took_over.clone(), Instant::now());
        client.set_user_monitor(Box::new(move || {
            if stop.swap(false, Ordering::SeqCst) {
                // A stop reaches the session as Esc twice: the rest of the batch
                // is refused, keys are let go of, the brain is told.
                esc_twice(0.0).to_vec()
            } else if took_over() {
                // As the user moving the pointer on Windows and X11: the rest
                // of the batch is refused, keys are let go of, the brain is told.
                takeover::user_moved(clock.elapsed().as_secs_f64())
            } else {
                Vec::new()
            }
        }));
        client.start(CONNECT_TIMEOUT)?;
        Ok(Session {
            client,
            serial: self.serial,
            woken,
            task: Task::default(),
            next_frame: Instant::now(),
            seen: std::collections::HashSet::new(),
        })
    }

    fn serve(&mut self, s: &mut Session, generation: &Cell<u64>) -> End {
        // Messages that came with session.created.
        if let Err(end) = self.drain(s, generation) {
            return end;
        }
        loop {
            // The next frame, or commands held back by a `wait` line.
            let frame = s.task.running().then_some(s.next_frame);
            let msg = match frame.into_iter().chain(s.client.due()).min() {
                Some(at) => match self.rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return End::Closed,
                },
                // Idle: sleep until the brain or the GUI has something.
                None => match self.rx.recv() {
                    Ok(msg) => Some(msg),
                    Err(_) => return End::Closed,
                },
            };
            let flow = match msg {
                Some(Msg::Close) => {
                    if s.task.running() || s.client.pending_confirm().is_some() {
                        self.stop_task(s);
                    }
                    return End::Closed;
                }
                Some(Msg::Readable(serial)) if serial == s.serial => self.drain(s, generation),
                Some(Msg::Readable(_)) => Ok(()),
                Some(Msg::Command(command)) => self.command(s, command, generation),
                None => Ok(()),
            };
            if let Err(end) = flow {
                return end;
            }
            if s.client.due().is_some_and(|at| Instant::now() >= at)
                && let Err(end) = self.drain(s, generation)
            {
                return end;
            }
            if s.task.running() && Instant::now() >= s.next_frame {
                self.capture(s, generation);
            }
        }
    }

    fn command(&mut self, s: &mut Session, command: Command, generation: &Cell<u64>) -> Flow {
        let lost = |_: String| End::Lost;
        match command {
            Command::Text(text, said, g) => {
                generation.set(g);
                self.start_task(s, generation);
                match said {
                    Said::Typed => s.client.send_text(&text),
                    Said::Transcript(id) => s.client.send_text_from_transcript(&text, &id),
                    Said::Spoken => s.client.send_spoken_text(&text),
                }
                .map_err(lost)
            }
            Command::Audio(pcm) => s.client.send_audio(&pcm).map_err(lost),
            Command::EndAudio {
                transcribe_only,
                generation: g,
            } => {
                if let Some(g) = g {
                    generation.set(g);
                    self.start_task(s, generation);
                }
                s.client.end_audio(transcribe_only).map_err(lost)
            }
            Command::Confirm(id, approved) => {
                let pending = s.client.pending_confirm().is_some_and(|r| r.confirm_id == id);
                if pending {
                    s.client.answer_confirm(&id, approved).map_err(lost)?;
                    self.emit(generation, AssistantEvent::Answered { approved });
                }
                Ok(())
            }
            Command::Stop(g) => {
                let reopen = s.task.running() || s.client.pending_confirm().is_some();
                if reopen {
                    self.stop_task(s);
                }
                self.stop.store(false, Ordering::SeqCst);
                generation.set(g);
                if reopen { Err(End::Reopen) } else { Ok(()) }
            }
        }
    }

    /// A request goes out: the brain gets a frame with it, and more on every
    /// tick until the task ends.
    fn start_task(&self, s: &mut Session, generation: &Cell<u64>) {
        s.task = Task {
            asked: true,
            requested: true,
            ..Task::default()
        };
        self.capture(s, generation);
    }

    /// Send a frame now and plan the next one on the shared tick. A capture
    /// that fails is reported; a lost brain shows up on the socket.
    fn capture(&self, s: &mut Session, generation: &Cell<u64>) {
        if let Err(e) = s.client.capture_once() {
            self.emit(generation, AssistantEvent::Error(format!("no frame: {e}")));
        }
        s.next_frame = next_tick(Instant::now());
    }

    /// Esc twice for the session (unless a stop already reached it mid-batch):
    /// the brain stops the task, the client lets go of its keys. Then a
    /// pending pill is answered No.
    fn stop_task(&self, s: &mut Session) {
        if !s.client.stopped() {
            for event in esc_twice(s.client.now()) {
                let _ = s.client.on_user_event(event);
            }
        }
        if let Some(id) = s.client.pending_confirm().map(|r| r.confirm_id.clone()) {
            let _ = s.client.answer_confirm(&id, false);
        }
    }

    /// Read everything that arrived, and go on with commands whose `wait` is over.
    fn drain(&self, s: &mut Session, generation: &Cell<u64>) -> Flow {
        // Before reading: what arrives from here on wakes us again.
        s.woken.store(false, Ordering::SeqCst);
        while let Some(event) = s.client.pump(READ_WAIT).map_err(|_| End::Lost)? {
            self.brain_event(s, event, generation);
        }
        Ok(())
    }

    fn brain_event(&self, s: &mut Session, event: BrainEvent, generation: &Cell<u64>) {
        let emit = |e| self.emit(generation, e);
        match event {
            BrainEvent::Label(l) => emit(AssistantEvent::Label(l.label)),
            BrainEvent::Say(say) => emit(AssistantEvent::Say(say.text)),
            BrainEvent::Transcript(t) if t.role == "user" => emit(AssistantEvent::Transcript {
                text: t.text,
                id: t.id,
                usage: t.usage,
            }),
            BrainEvent::ConfirmRequest(r) => emit(AssistantEvent::Confirm(r)),
            BrainEvent::Commands(c) => {
                // Ink went to the overlay as it ran; the drop follows the rest.
                for cmd in c
                    .cmds
                    .iter()
                    .filter(|cmd| !matches!(lines::parse(&cmd.line), Ok(Line::Ink(_))))
                {
                    let mapping = cmd.frame_seq.or(cmd.seq).and_then(|seq| s.client.mapping(seq));
                    if let Some(target) = cmd.target.zip(mapping).and_then(|(t, m)| overlay::to_global(t, &m)) {
                        emit(AssistantEvent::Point(target));
                    }
                }
            }
            BrainEvent::Error(e) if e.code == "audio" => emit(AssistantEvent::AudioFailed(e.message)),
            BrainEvent::Error(e) => {
                emit(AssistantEvent::Error(e.message));
                if s.task.running() {
                    s.task.failed = true;
                    if s.task.id.is_none() {
                        // Refused before a task existed.
                        self.finish(s, generation);
                    }
                }
            }
            BrainEvent::TaskUpdated(t) => {
                let ended = matches!(t.state.as_str(), "done" | "stopped");
                if t.state == "active" && s.task.id.is_none() {
                    // Ours, or one the brain started itself (an outside AI over
                    // MCP): either way it needs frames while it runs.
                    if !s.task.running() {
                        s.next_frame = Instant::now();
                    }
                    s.task.asked = false;
                    s.task.id = Some(t.task_id.to_string());
                } else if ended && s.task.asked && s.task.id.is_none() && !s.seen.contains(&t.task_id.to_string()) {
                    // The answer to our request, over before it was ever
                    // active (an instant command): it ends here, and no
                    // more frames are sent for it. An earlier task's report
                    // repeated is no answer.
                    s.task.asked = false;
                    s.task.id = Some(t.task_id.to_string());
                }
                s.seen.insert(t.task_id.to_string());
                let ours = s.task.id == Some(t.task_id.to_string());
                let failed = t.state == "stopped";
                emit(AssistantEvent::Task(Box::new(t)));
                if ours && ended {
                    s.task.failed |= failed;
                    self.finish(s, generation);
                }
            }
            BrainEvent::Transcript(_)
            | BrainEvent::SessionCreated(_)
            | BrainEvent::AxQuery(_)
            | BrainEvent::Other(_) => {}
        }
    }

    /// The task is over: let go of its keys before the GUI frees its grant.
    fn finish(&self, s: &mut Session, generation: &Cell<u64>) {
        s.client.release_input();
        let Task { requested, failed, .. } = std::mem::take(&mut s.task);
        if requested {
            self.emit(generation, AssistantEvent::Finished { failed });
        }
    }
}

/// Esc pressed twice from `t`: how a stop reaches a session, from the GUI or
/// mid-batch.
fn esc_twice(t: f64) -> [UserEvent; 2] {
    [t, t + 0.1].map(|t| UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    })
}
