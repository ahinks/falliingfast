//! Capture shared by the assistants. One full screen stream serves every
//! assistant that sees the whole screen; one stream per bound app serves
//! every assistant bound to that app (Private mode is enforced when a frame
//! is grabbed, so an app's frames never come from the full screen stream).
//!
//! Running assistants send a frame once per tick, on ticks every assistant
//! shares ([`next_tick`]). The first to ask in a tick grabs; the others get
//! that frame. Nothing is grabbed unless an assistant asks, so idle
//! assistants cost nothing.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Capture, Frame};
use freefall_client_core::privacy::{CapturePlan, TargetBinding, WindowInfo};
use freefall_client_core::protocol::DisplayInfo;

/// How often a running assistant sends a frame (the core runner's cadence).
pub const TICK: Duration = Duration::from_secs(1);

/// The ticks every assistant shares start here.
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn tick_of(at: Instant) -> u128 {
    at.saturating_duration_since(epoch()).as_nanos() / TICK.as_nanos()
}

/// The start of the tick after `now`. Assistants that send frames on these
/// ticks ask together, so one grab feeds them all.
pub fn next_tick(now: Instant) -> Instant {
    let since = now.saturating_duration_since(epoch());
    let elapsed = since.as_nanos() % TICK.as_nanos();
    // elapsed < TICK, so it fits in u64.
    now + (TICK - Duration::from_nanos(elapsed as u64))
}

/// One capture source and the frame it grabbed last.
pub struct SharedCapture {
    app: Option<TargetBinding>,
    state: Mutex<State>,
}

struct State {
    source: Box<dyn Capture + Send>,
    latest: Option<Latest>,
}

struct Latest {
    tick: u128,
    display: u32,
    plan: CapturePlan,
    frame: Frame,
}

impl SharedCapture {
    /// The full screen stream.
    pub fn full_screen(source: Box<dyn Capture + Send>) -> Arc<SharedCapture> {
        Self::new(source, None)
    }

    /// The stream of one bound app: `source` captures only that app instance.
    pub fn for_app(source: Box<dyn Capture + Send>, app: TargetBinding) -> Arc<SharedCapture> {
        Self::new(source, Some(app))
    }

    fn new(source: Box<dyn Capture + Send>, app: Option<TargetBinding>) -> Arc<SharedCapture> {
        Arc::new(SharedCapture {
            app,
            state: Mutex::new(State { source, latest: None }),
        })
    }

    /// The app this stream is bound to; None for the full screen.
    pub fn app(&self) -> Option<TargetBinding> {
        self.app
    }

    /// Let go of the last frame. Called when no task that uses this stream
    /// runs any more, so no picture of the screen stays in memory between
    /// tasks; the next ask grabs a new one.
    pub fn forget(&self) {
        self.state().latest = None;
    }

    /// A frame is kept for the handles asking in this tick.
    pub fn holds_frame(&self) -> bool {
        self.state().latest.is_some()
    }

    /// One assistant's view of the stream, for its session's backends.
    pub fn handle(self: &Arc<Self>) -> Box<dyn Capture> {
        Box::new(Handle(Arc::clone(self)))
    }

    /// A panic in one assistant's grab must not stop the others capturing.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Handle(Arc<SharedCapture>);

impl Capture for Handle {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.0.state().source.displays()
    }

    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.0.state().source.display_bounds(display)
    }

    fn windows(&self) -> Vec<WindowInfo> {
        self.0.state().source.windows()
    }

    /// The frame grabbed in this tick for the same display and plan, else a
    /// new grab. The lock is held while grabbing, so whoever asks first
    /// grabs and the others wait for that frame.
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let mut state = self.0.state();
        let tick = tick_of(Instant::now());
        if let Some(latest) = &state.latest
            && latest.tick == tick
            && latest.display == display
            && latest.plan == *plan
        {
            return Ok(latest.frame.clone());
        }
        let frame = state.source.grab(display, plan)?;
        state.latest = Some(Latest {
            tick,
            display,
            plan: plan.clone(),
            frame: frame.clone(),
        });
        Ok(frame)
    }
}

/// Opens the capture source for the full screen (None) or for one app, with
/// the app's name when it is known (Wayland keeps the app's window choice
/// under it).
pub type OpenCapture =
    Box<dyn FnMut(Option<TargetBinding>, Option<&str>) -> Result<Box<dyn Capture + Send>, String> + Send>;

/// The open streams: at most one for the full screen and one per bound app.
/// A stream opens when the first assistant needs it and closes when the last
/// assistant using it lets go.
pub struct Captures {
    open: OpenCapture,
    live: HashMap<Option<TargetBinding>, Weak<SharedCapture>>,
}

impl Captures {
    pub fn new(open: OpenCapture) -> Captures {
        Captures {
            open,
            live: HashMap::new(),
        }
    }

    /// The stream for `app` (None: the full screen), shared with every
    /// assistant using it now.
    pub fn get(&mut self, app: Option<TargetBinding>) -> Result<Arc<SharedCapture>, String> {
        self.get_named(app, None)
    }

    /// As `get`, with the app's name.
    pub fn get_named(&mut self, app: Option<TargetBinding>, name: Option<&str>) -> Result<Arc<SharedCapture>, String> {
        if let Some(shared) = self.live.get(&app).and_then(Weak::upgrade) {
            return Ok(shared);
        }
        self.live.retain(|_, stream| stream.strong_count() > 0);
        let source = (self.open)(app, name)?;
        let shared = match app {
            Some(binding) => SharedCapture::for_app(source, binding),
            None => SharedCapture::full_screen(source),
        };
        self.live.insert(app, Arc::downgrade(&shared));
        Ok(shared)
    }
}

// ------------------------------------------------------------------ a source on its own thread

/// Opens a capture source on the thread that makes it, each time a task
/// needs it after it closed.
pub type OpenSource = Box<dyn FnMut() -> Result<Box<dyn Capture>, String> + Send>;

/// Sources opened, process-wide (each open on Wayland is a screen sharing
/// session from the portal), and frames grabbed from them: what the idle
/// budgets (tests/idle.rs) and the benchmark (scripts/bench.py) count.
static OPENS: AtomicU64 = AtomicU64::new(0);
static GRABS: AtomicU64 = AtomicU64::new(0);

/// Capture sources opened (tried) since the app started.
pub fn opens() -> u64 {
    OPENS.load(Ordering::Relaxed)
}

/// Frames grabbed from a source since the app started.
pub fn grabs() -> u64 {
    GRABS.load(Ordering::Relaxed)
}

/// A source that grabbed nothing for this long closes: no task has run for
/// a minute (a running task grabs every tick; asking for the windows or a
/// display's bounds does not keep it open). On Wayland that ends the portal
/// session, so the recording indicator goes off; the next task opens it
/// again, without a dialog thanks to the portal's restore token.
pub const IDLE_CLOSE: Duration = Duration::from_secs(60);

/// A running task grabs every tick; a grab after a longer quiet is the next
/// task's. A source that failed to open (a declined dialog) is tried again
/// then, and not on every frame of the task that saw it fail.
pub const NEW_TASK_GAP: Duration = Duration::from_secs(3);

enum Ask {
    Displays(Sender<Vec<DisplayInfo>>),
    Bounds(u32, Sender<Option<[f64; 4]>>),
    Windows(Sender<Vec<WindowInfo>>),
    Grab(u32, CapturePlan, Sender<Result<Frame, String>>),
}

/// The desktop's displays as the app already knows them (Qt's screens), so a
/// session can start before its capture has opened.
pub type KnownDisplays = Arc<Mutex<Vec<DisplayInfo>>>;

/// A capture source that lives on a thread of its own: the platform's
/// sources may hold objects that must stay on the thread that made them
/// (COM on Windows), and opening one may wait for the user (the screen
/// sharing portal on Wayland). It opens on that thread only when a task
/// first needs it (a grab, the windows, a display's bounds); until then a
/// session's start gets the `known` displays, so connecting an assistant
/// never opens it. Whoever asks while it opens waits. A source that failed
/// to open answers with its error for the rest of that task and is tried
/// again by the next ([`NEW_TASK_GAP`]). After [`IDLE_CLOSE`] without a grab
/// it closes, and the next task opens it again. The thread sleeps between
/// asks and ends with the last handle.
pub fn on_own_thread(open: OpenSource, known: KnownDisplays) -> Box<dyn Capture + Send> {
    on_own_thread_timed(open, known, IDLE_CLOSE, NEW_TASK_GAP)
}

/// As `on_own_thread`, with its two times (tests).
pub fn on_own_thread_timed(
    mut open: OpenSource,
    known: KnownDisplays,
    idle: Duration,
    new_task: Duration,
) -> Box<dyn Capture + Send> {
    let (tx, rx) = channel::<Ask>();
    let serve = move || {
        let mut source: Option<Result<Box<dyn Capture>, String>> = None;
        // The last grab, or when the source opened.
        let mut grabbed = Instant::now();
        loop {
            // Open: until asked, or closed once nothing grabbed for `idle`.
            // Closed or failed: sleep until asked.
            let ask = match &source {
                Some(Ok(_)) => match rx.recv_timeout(idle.saturating_sub(grabbed.elapsed())) {
                    Ok(ask) => ask,
                    Err(RecvTimeoutError::Timeout) => {
                        source = None;
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                _ => match rx.recv() {
                    Ok(ask) => ask,
                    Err(_) => return,
                },
            };
            if let Ask::Displays(reply) = &ask
                && source.is_none()
            {
                let _ = reply.send(known.lock().unwrap_or_else(PoisonError::into_inner).clone());
                continue;
            }
            let grab = matches!(ask, Ask::Grab(..));
            if grab && matches!(source, Some(Err(_))) && grabbed.elapsed() >= new_task {
                source = None;
            }
            let opening = source.is_none();
            if opening {
                OPENS.fetch_add(1, Ordering::Relaxed);
            }
            let source = source.get_or_insert_with(&mut open);
            // Stamped once the open returned: the user may take a while to
            // answer its dialog, and that wait is neither idle nor a gap
            // between tasks.
            if grab || opening {
                grabbed = Instant::now();
            }
            // A closed reply channel is an asker that gave up: nothing to do.
            match (source, ask) {
                (Ok(s), Ask::Displays(reply)) => drop(reply.send(s.displays())),
                (Ok(s), Ask::Bounds(display, reply)) => drop(reply.send(s.display_bounds(display))),
                (Ok(s), Ask::Windows(reply)) => drop(reply.send(s.windows())),
                (Ok(s), Ask::Grab(display, plan, reply)) => {
                    let frame = s.grab(display, &plan);
                    if frame.is_ok() {
                        GRABS.fetch_add(1, Ordering::Relaxed);
                    }
                    drop(reply.send(frame))
                }
                (Err(_), Ask::Displays(reply)) => drop(reply.send(Vec::new())),
                (Err(_), Ask::Bounds(_, reply)) => drop(reply.send(None)),
                (Err(_), Ask::Windows(reply)) => drop(reply.send(Vec::new())),
                (Err(e), Ask::Grab(_, _, reply)) => drop(reply.send(Err(e.clone()))),
            }
        }
    };
    let started = thread::Builder::new().name("capture".into()).spawn(serve);
    Box::new(Threaded {
        tx,
        failed: started.err().map(|e| format!("the capture could not start: {e}")),
    })
}

struct Threaded {
    tx: Sender<Ask>,
    failed: Option<String>,
}

impl Threaded {
    fn ask<T>(&self, ask: impl FnOnce(Sender<T>) -> Ask) -> Option<T> {
        let (reply, answer) = channel();
        self.tx.send(ask(reply)).ok()?;
        answer.recv().ok()
    }
}

impl Capture for Threaded {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.ask(Ask::Displays).unwrap_or_default()
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.ask(|reply| Ask::Bounds(display, reply)).flatten()
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.ask(Ask::Windows).unwrap_or_default()
    }
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let plan = plan.clone();
        self.ask(|reply| Ask::Grab(display, plan, reply))
            .unwrap_or_else(|| Err("the capture stopped".into()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use freefall_client_core::fakes::FIXTURE_SIZE;

    use super::*;

    const APP: TargetBinding = TargetBinding { pid: 7, start_time: 1 };

    /// A source that counts its grabs (core's fake capture is not `Send`).
    struct Counting(Arc<AtomicUsize>);

    impl Capture for Counting {
        fn displays(&self) -> Vec<DisplayInfo> {
            Vec::new()
        }
        fn display_bounds(&self, _display: u32) -> Option<[f64; 4]> {
            Some([0.0, 0.0, 1280.0, 800.0])
        }
        fn windows(&self) -> Vec<WindowInfo> {
            Vec::new()
        }
        fn grab(&mut self, _display: u32, _plan: &CapturePlan) -> Result<Frame, String> {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Frame {
                jpeg: vec![n as u8],
                width: FIXTURE_SIZE[0],
                height: FIXTURE_SIZE[1],
                owner: None,
            })
        }
    }

    fn plan(x: f64) -> CapturePlan {
        CapturePlan {
            region: [x, 0.0, 1280.0, 800.0],
            keep: None,
            windows: None,
        }
    }

    /// Waits until a tick has just started, so a test's grabs share one.
    fn start_of_a_tick() {
        thread::sleep(next_tick(Instant::now()) - Instant::now());
    }

    #[test]
    fn handles_asking_in_one_tick_share_one_grab() {
        let grabs = Arc::new(AtomicUsize::new(0));
        let shared = SharedCapture::full_screen(Box::new(Counting(grabs.clone())));
        start_of_a_tick();
        let barrier = Arc::new(Barrier::new(3));
        let frames: Vec<Vec<u8>> = (0..3)
            .map(|_| {
                let barrier = barrier.clone();
                let shared = shared.clone();
                // A handle is not Send: each thread makes its own, as an assistant does.
                thread::spawn(move || {
                    let mut handle = shared.handle();
                    barrier.wait();
                    handle.grab(1, &plan(0.0)).expect("grab").jpeg
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|t| t.join().expect("thread"))
            .collect();
        assert_eq!(grabs.load(Ordering::SeqCst), 1, "one grab, whoever asked first");
        assert!(frames.iter().all(|f| *f == frames[0]), "every handle sees that frame");
    }

    #[test]
    fn a_new_tick_or_another_plan_grabs_again() {
        let grabs = Arc::new(AtomicUsize::new(0));
        let shared = SharedCapture::for_app(Box::new(Counting(grabs.clone())), APP);
        assert_eq!(shared.app(), Some(APP));
        start_of_a_tick();
        let (mut a, mut b) = (shared.handle(), shared.handle());
        a.grab(1, &plan(0.0)).expect("grab");
        b.grab(1, &plan(0.0)).expect("grab");
        assert_eq!(grabs.load(Ordering::SeqCst), 1);
        b.grab(1, &plan(10.0)).expect("grab");
        b.grab(2, &plan(10.0)).expect("grab");
        assert_eq!(
            grabs.load(Ordering::SeqCst),
            3,
            "another region or display is another frame"
        );
        start_of_a_tick();
        a.grab(2, &plan(10.0)).expect("grab");
        assert_eq!(grabs.load(Ordering::SeqCst), 4, "the next tick grabs a fresh frame");
    }

    #[test]
    fn a_forgotten_frame_is_not_handed_out_again() {
        let grabs = Arc::new(AtomicUsize::new(0));
        let shared = SharedCapture::full_screen(Box::new(Counting(grabs.clone())));
        start_of_a_tick();
        let mut handle = shared.handle();
        handle.grab(1, &plan(0.0)).expect("grab");
        shared.forget();
        handle.grab(1, &plan(0.0)).expect("grab");
        assert_eq!(
            grabs.load(Ordering::SeqCst),
            2,
            "the same tick grabs again: the old frame is gone"
        );
    }

    #[test]
    fn next_tick_is_shared_and_ahead() {
        // Start a quarter into a tick, so `now + 1 ms` cannot cross into the next one.
        let now = next_tick(Instant::now()) + TICK / 4;
        let tick = next_tick(now);
        assert!(tick > now && tick - now <= TICK);
        assert_eq!(
            next_tick(now + Duration::from_millis(1)),
            tick,
            "every caller in a tick gets the same next one"
        );
        assert_eq!(tick_of(tick), tick_of(now) + 1);
    }

    #[test]
    fn one_stream_per_app_while_someone_uses_it() {
        let opened = Arc::new(Mutex::new(Vec::new()));
        let log = opened.clone();
        let mut captures = Captures::new(Box::new(move |app, _name| {
            log.lock().expect("log").push(app);
            Ok(Box::new(Counting(Arc::new(AtomicUsize::new(0)))) as Box<dyn Capture + Send>)
        }));
        let first = captures.get(Some(APP)).expect("open");
        let second = captures.get(Some(APP)).expect("open");
        assert!(
            Arc::ptr_eq(&first, &second),
            "two assistants on one app share its stream"
        );
        let screen = captures.get(None).expect("open");
        assert_eq!(screen.app(), None);
        assert_eq!(*opened.lock().expect("log"), [Some(APP), None]);
        drop((first, second));
        let again = captures.get(Some(APP)).expect("open");
        assert_eq!(again.app(), Some(APP));
        assert_eq!(
            *opened.lock().expect("log"),
            [Some(APP), None, Some(APP)],
            "closed when the last one let go, opened again when needed"
        );
        assert!(Arc::ptr_eq(&screen, &captures.get(None).expect("open")));
    }

    #[test]
    fn a_failed_open_is_reported_and_retried() {
        let mut tries = 0;
        let mut captures = Captures::new(Box::new(move |_, _| {
            tries += 1;
            if tries == 1 {
                Err("the portal said no".into())
            } else {
                Ok(Box::new(Counting(Arc::new(AtomicUsize::new(0)))) as Box<dyn Capture + Send>)
            }
        }));
        assert_eq!(captures.get(None).err().as_deref(), Some("the portal said no"));
        assert!(captures.get(None).is_ok());
    }

    #[test]
    fn handles_pass_the_source_through() {
        let shared = SharedCapture::full_screen(Box::new(Counting(Arc::new(AtomicUsize::new(0)))));
        let handle = shared.handle();
        assert_eq!(handle.display_bounds(1), Some([0.0, 0.0, 1280.0, 800.0]));
        assert!(handle.windows().is_empty() && handle.displays().is_empty());
    }

    /// Not `Send` (an `Rc`), and it checks it is used where it was made.
    struct Pinned(std::rc::Rc<thread::ThreadId>);

    impl Capture for Pinned {
        fn displays(&self) -> Vec<DisplayInfo> {
            vec![DisplayInfo {
                id: 1,
                width_pt: 1280.0,
                height_pt: 800.0,
                scale: 1.0,
                origin: [0.0, 0.0],
            }]
        }
        fn display_bounds(&self, _display: u32) -> Option<[f64; 4]> {
            Some([0.0, 0.0, 1280.0, 800.0])
        }
        fn windows(&self) -> Vec<WindowInfo> {
            Vec::new()
        }
        fn grab(&mut self, _display: u32, _plan: &CapturePlan) -> Result<Frame, String> {
            if *self.0 != thread::current().id() {
                return Err("used away from its thread".into());
            }
            Ok(Frame {
                jpeg: vec![1],
                width: 2,
                height: 2,
                owner: None,
            })
        }
    }

    fn known() -> KnownDisplays {
        Arc::new(Mutex::new(vec![DisplayInfo {
            id: 1,
            width_pt: 1920.0,
            height_pt: 1080.0,
            scale: 1.0,
            origin: [0.0, 0.0],
        }]))
    }

    #[test]
    fn a_source_on_its_own_thread_stays_there_and_a_failed_open_answers_every_grab() {
        let open: OpenSource =
            Box::new(|| Ok(Box::new(Pinned(std::rc::Rc::new(thread::current().id()))) as Box<dyn Capture>));
        let mut source = on_own_thread(open, known());
        let asked_from = thread::spawn(move || {
            assert_eq!(source.display_bounds(1), Some([0.0, 0.0, 1280.0, 800.0]));
            assert_eq!(source.displays()[0].width_pt, 1280.0, "the source's own, once open");
            source.grab(1, &plan(0.0))
        });
        assert_eq!(asked_from.join().expect("asker").map(|f| f.jpeg), Ok(vec![1]));

        let mut broken = on_own_thread(Box::new(|| Err("the user said no".to_string())), known());
        assert_eq!(broken.displays().len(), 1, "known until a task needs the capture");
        assert!(broken.windows().is_empty());
        assert!(broken.displays().is_empty(), "failed to open");
        for _ in 0..2 {
            assert_eq!(
                broken.grab(1, &plan(0.0)).map(|f| f.jpeg),
                Err("the user said no".to_string())
            );
        }
    }

    /// A source that counts how many are open.
    struct Counted(Arc<AtomicUsize>);

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Capture for Counted {
        fn displays(&self) -> Vec<DisplayInfo> {
            Vec::new()
        }
        fn display_bounds(&self, _display: u32) -> Option<[f64; 4]> {
            None
        }
        fn windows(&self) -> Vec<WindowInfo> {
            Vec::new()
        }
        fn grab(&mut self, _display: u32, _plan: &CapturePlan) -> Result<Frame, String> {
            Ok(Frame {
                jpeg: vec![1],
                width: 2,
                height: 2,
                owner: None,
            })
        }
    }

    #[test]
    fn an_idle_source_closes_and_opens_again_for_the_next_task() {
        let (opens, open_now) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (counted, live) = (opens.clone(), open_now.clone());
        let open: OpenSource = Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            live.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Counted(live.clone())) as Box<dyn Capture>)
        });
        let idle = Duration::from_millis(300);
        let mut source = on_own_thread_timed(open, known(), idle, idle);
        // A task grabs on every tick: the source stays open.
        for _ in 0..4 {
            assert!(source.grab(1, &plan(0.0)).is_ok());
            thread::sleep(idle / 2);
        }
        assert!(source.grab(1, &plan(0.0)).is_ok());
        let last_grab = Instant::now();
        assert_eq!((opens.load(Ordering::SeqCst), open_now.load(Ordering::SeqCst)), (1, 1));
        // Asking for the windows is no task: it does not keep it open.
        for _ in 0..2 {
            thread::sleep(idle / 3);
            assert!(source.windows().is_empty());
        }
        thread::sleep((last_grab + idle + idle / 6).saturating_duration_since(Instant::now()));
        assert_eq!(
            open_now.load(Ordering::SeqCst),
            0,
            "closed a minute after the last grab"
        );
        assert_eq!(source.displays()[0].width_pt, 1920.0, "the known displays again");
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        // The next task opens it again.
        assert!(source.grab(1, &plan(0.0)).is_ok());
        assert_eq!((opens.load(Ordering::SeqCst), open_now.load(Ordering::SeqCst)), (2, 1));
    }

    #[test]
    fn a_failed_open_is_tried_again_by_the_next_task() {
        let tries = Arc::new(AtomicUsize::new(0));
        let counted = tries.clone();
        let gap = Duration::from_millis(150);
        let mut refused = on_own_thread_timed(
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Err("the user said no".to_string())
            }),
            known(),
            Duration::from_secs(60),
            gap,
        );
        // One task's frames: one dialog, not one per frame.
        for _ in 0..4 {
            assert!(refused.grab(1, &plan(0.0)).is_err());
            thread::sleep(gap / 3);
        }
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        // The next task asks again, long before the idle close.
        thread::sleep(gap * 2);
        assert!(refused.grab(1, &plan(0.0)).is_err());
        assert_eq!(tries.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_slow_dialog_is_neither_a_new_task_nor_idle() {
        let gap = Duration::from_millis(100);
        let tries = Arc::new(AtomicUsize::new(0));
        let counted = tries.clone();
        // The user takes longer than the gap to decline the dialog.
        let mut declined = on_own_thread_timed(
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                thread::sleep(gap * 2);
                Err("the user said no".to_string())
            }),
            known(),
            Duration::from_secs(60),
            gap,
        );
        for _ in 0..4 {
            assert!(declined.grab(1, &plan(0.0)).is_err());
            thread::sleep(gap / 2);
        }
        assert_eq!(tries.load(Ordering::SeqCst), 1, "one dialog for the task's frames");

        // The user takes longer than the idle time to accept it.
        let idle = Duration::from_millis(100);
        let (opens, open_now) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (counted, live) = (opens.clone(), open_now.clone());
        let mut accepted = on_own_thread_timed(
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                thread::sleep(idle * 2);
                live.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(Counted(live.clone())) as Box<dyn Capture>)
            }),
            known(),
            idle,
            Duration::from_secs(3),
        );
        assert!(accepted.grab(1, &plan(0.0)).is_ok());
        thread::sleep(idle / 2);
        assert_eq!(open_now.load(Ordering::SeqCst), 1, "still open after its first frame");
        assert!(accepted.grab(1, &plan(0.0)).is_ok());
        assert_eq!(opens.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_source_opens_only_when_a_task_needs_it() {
        let opens = Arc::new(AtomicUsize::new(0));
        let counted = opens.clone();
        let open: OpenSource = Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Pinned(std::rc::Rc::new(thread::current().id()))) as Box<dyn Capture>)
        });
        let mut source = on_own_thread(open, known());
        // A session's start asks for the displays: the known ones, no open.
        assert_eq!(source.displays()[0].width_pt, 1920.0);
        assert_eq!(source.displays()[0].width_pt, 1920.0);
        assert_eq!(opens.load(Ordering::SeqCst), 0, "connecting opens nothing");
        assert!(source.grab(1, &plan(0.0)).is_ok());
        assert!(source.grab(1, &plan(0.0)).is_ok());
        assert_eq!(opens.load(Ordering::SeqCst), 1, "the first task opens it, once");
    }
}
