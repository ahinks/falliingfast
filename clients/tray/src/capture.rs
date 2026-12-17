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
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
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

/// Opens the capture source for the full screen (None) or for one app.
pub type OpenCapture = Box<dyn FnMut(Option<TargetBinding>) -> Result<Box<dyn Capture + Send>, String>>;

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
        if let Some(shared) = self.live.get(&app).and_then(Weak::upgrade) {
            return Ok(shared);
        }
        self.live.retain(|_, stream| stream.strong_count() > 0);
        let source = (self.open)(app)?;
        let shared = match app {
            Some(binding) => SharedCapture::for_app(source, binding),
            None => SharedCapture::full_screen(source),
        };
        self.live.insert(app, Arc::downgrade(&shared));
        Ok(shared)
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
        let mut captures = Captures::new(Box::new(move |app| {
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
        let mut captures = Captures::new(Box::new(move |_| {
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
}
