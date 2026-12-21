//! Linux: KWin's blur (KWindowEffects), the global keys through the
//! GlobalShortcuts portal (X11 key grabs where it is missing), Esc twice on
//! X11 from XInput2 while an assistant acts, KDE's animation speed, and
//! freefall-linux's capture, accessibility and input: on Wayland the screen
//! sharing portal ([`Portal`]), whose full screen session carries Drive.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;

use freefall_client_core::backend::{Accessibility, Capture, Frame, Input};
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::{CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{DisplayInfo, Mode};
use freefall_client_core::safety::{KillSwitch, UserEventKind};
use freefall_linux::display::DisplayServer;
use freefall_linux::monitor::{Shortcut, ShortcutEvent, Signal};
use freefall_linux::portal::{self, Ask};
use freefall_linux::{portal_dbus, tray, x11};

use super::{App, ByMode, Key, OnKey};
use crate::desktop::qobject;
use crate::platform_flags;
use crate::settings::{self, PortalTokens};
use crate::takeover::{CursorProbe, Pointer};

// ------------------------------------------------------------------ keys

/// A portal or X11 key event to the app's.
fn to_key(event: ShortcutEvent) -> Option<Key> {
    match (event.shortcut, event.pressed) {
        (Shortcut::Talk, true) => Some(Key::TalkDown {
            activation_token: event.activation_token,
        }),
        (Shortcut::Talk, false) => Some(Key::TalkUp),
        (Shortcut::Stop, true) => Some(Key::Stop),
        (Shortcut::Stop, false) => None,
    }
}

pub struct Hotkeys {
    on_key: OnKey,
    /// Esc twice can be watched (X11; Wayland hides global keys).
    x11: bool,
    /// Set while the Esc twice watcher runs; cleared to end it.
    escape: Option<Arc<AtomicBool>>,
}

impl Hotkeys {
    pub fn watch_escape(&mut self, on: bool) {
        if !self.x11 {
            return;
        }
        match (on, &self.escape) {
            (true, None) => self.escape = watch_escape_twice(self.on_key.clone()),
            (false, Some(running)) => {
                running.store(false, Ordering::Relaxed);
                self.escape = None;
            }
            _ => {}
        }
    }
}

/// Esc twice within a second stops everything: XInput2 raw keys on a thread
/// of their own. The watcher ends at the first event after it is cleared,
/// and the X thread with it.
fn watch_escape_twice(on_key: OnKey) -> Option<Arc<AtomicBool>> {
    let (tx, rx) = channel();
    if let Err(e) = x11::start_monitor(tx) {
        eprintln!("freefall-tray: Esc twice is not watched: {e}");
        return None;
    }
    let running = Arc::new(AtomicBool::new(true));
    let alive = running.clone();
    let spawned = thread::Builder::new().name("freefall-escape".into()).spawn(move || {
        let mut kill = KillSwitch::new();
        for signal in rx {
            if !alive.load(Ordering::Relaxed) {
                return;
            }
            if let Signal::User(e) = signal
                && e.tag == 0
                && e.kind == (UserEventKind::KeyDown { escape: true })
                && kill.on_escape(e.t)
            {
                kill.reset();
                on_key(Key::Stop);
            }
        }
    });
    spawned.ok().map(|_| running)
}

pub fn hotkeys(on_key: OnKey) -> Result<Hotkeys, String> {
    let (tx, rx) = channel::<ShortcutEvent>();
    let x11 = tray::display_server() == DisplayServer::X11;
    match portal_dbus::start_tray_shortcuts(tx.clone()) {
        Ok(_) => {}
        // KDE's portal has GlobalShortcuts on X11 too; grab the keys where not.
        Err(e) if x11 => x11::grab_tray_keys(tx).map_err(|g| format!("{e}; {g}"))?,
        Err(e) => return Err(e),
    }
    let forward = on_key.clone();
    thread::Builder::new()
        .name("freefall-keys".into())
        .spawn(move || {
            for event in rx {
                if let Some(key) = to_key(event) {
                    forward(key);
                }
            }
        })
        .map_err(|e| format!("key thread: {e}"))?;
    Ok(Hotkeys {
        on_key,
        x11,
        escape: None,
    })
}

// ------------------------------------------------------------------ glass and motion

/// (KWin's blur effect is on, the window took the blur).
///
/// # Safety
/// `window` is a live QWindow.
pub unsafe fn blur(window: *mut qobject::QObject, glass: [f64; 4], radius: f64, _dark: bool) -> (bool, bool) {
    let available = qobject::desktop_kwin_blur();
    let [x, y, w, h] = glass;
    // SAFETY: the caller passes a live window.
    let applied = available && unsafe { qobject::desktop_blur_behind(window, x, y, w, h, radius) };
    (available, applied)
}

fn kdeglobals() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(dir.join("kdeglobals"))
}

pub fn reduce_motion() -> bool {
    kdeglobals()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .is_some_and(|text| super::kde_reduce_motion(&text))
}

// ------------------------------------------------------------------ backends

/// The full screen (None) or one app (by name too: Wayland keeps the
/// window choice under it); may wait for the portal's picker.
pub fn open_capture(target: Option<TargetBinding>, name: Option<&str>) -> Result<Box<dyn Capture>, String> {
    match tray::display_server() {
        DisplayServer::Wayland => portal().capture(target, name),
        _ => tray::open_capture(target),
    }
}

/// Core refuses the lines that take the focus in Background; AT-SPI has no more to refuse.
pub fn accessibility(target: Option<TargetBinding>, _background: bool) -> Result<Box<dyn Accessibility>, String> {
    tray::accessibility(target)
}

pub fn process_probe() -> Box<dyn ProcessProbe> {
    tray::process_probe()
}

/// Background acts on elements; Drive posts through XTest on X11 and the
/// full screen's portal session on Wayland, only while Drive is unlocked
/// for this desktop.
pub fn input() -> Box<dyn Input + Send> {
    let drive = if platform_flags::drive_enabled_here() {
        match tray::display_server() {
            DisplayServer::Wayland => Some(portal().drive()),
            _ => tray::drive_input()
                .map_err(|e| eprintln!("freefall-tray: no Drive input: {e}"))
                .ok(),
        }
    } else {
        None
    };
    Box::new(ByMode {
        drive,
        other: tray::elements_only(),
    })
}

/// An assistant starts a session in Drive (Wayland: the full screen's
/// portal session takes RemoteDesktop from its next task on).
pub fn drive_picked() {
    if tray::display_server() == DisplayServer::Wayland {
        portal().drive_picked();
    }
}

// ------------------------------------------------------------------ Wayland's portal

/// The app's portal sessions (Wayland).
fn portal() -> Arc<Portal> {
    static PORTAL: OnceLock<Arc<Portal>> = OnceLock::new();
    PORTAL
        .get_or_init(|| {
            Portal::new(
                Box::new(open_portal),
                Pointer::shared(),
                platform_flags::DRIVE_ENABLED_WAYLAND,
                PortalTokens::load(settings::portal_tokens_path()),
            )
        })
        .clone()
}

/// A portal session as the app uses it.
pub struct Opened {
    pub capture: Box<dyn Capture>,
    /// Drive's input in the session (asked remote).
    pub remote: Option<Box<dyn Input + Send>>,
    /// Where the stream's cursor is (asked for cursor metadata).
    pub cursor: Option<CursorProbe>,
    pub restore_token: Option<String>,
}

/// Opens a portal session; it may show the compositor's dialog.
pub type OpenPortal = Box<dyn Fn(&Ask, Option<TargetBinding>) -> Result<Opened, String> + Send + Sync>;

fn open_portal(ask: &Ask, target: Option<TargetBinding>) -> Result<Opened, String> {
    let opened = tray::open_portal(ask, target)?;
    Ok(Opened {
        capture: Box::new(opened.capture),
        remote: opened.remote.map(|r| Box::new(r) as Box<dyn Input + Send>),
        cursor: opened
            .cursor
            .map(|watch| Box::new(move || watch.position()) as CursorProbe),
        restore_token: opened.restore_token,
    })
}

/// Where a stream's restore token is kept: the full screen with or without
/// Drive's remote desktop, or an app by name (pids change with each run).
/// An app without a name keeps none.
fn token_key(app: bool, name: Option<&str>, remote: bool) -> Option<String> {
    match (app, name) {
        (false, _) if remote => Some("screen+drive".into()),
        (false, _) => Some("screen".into()),
        (true, Some(name)) if !name.trim().is_empty() => Some(format!("app:{}", name.trim().to_lowercase())),
        (true, _) => None,
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wayland's screen sharing: one portal session per stream (the full
/// screen, or one app's window), each asked with the restore token its last
/// session handed back, kept across restarts (`PortalTokens`, by app name),
/// so the compositor's dialog shows once per app and a stream closed while
/// idle reopens silently. A token the portal refuses is forgotten and the
/// open tried once more without it: the dialog shows again. Once Drive is picked (and
/// unlocked here), the full screen's session takes RemoteDesktop too, one
/// more dialog, once: Drive posts through it, and its cursor, sent as
/// metadata, is what the takeover watch reads.
pub struct Portal {
    open: OpenPortal,
    pointer: Arc<Pointer>,
    drive_unlocked: bool,
    drive_picked: AtomicBool,
    /// The last restore token of each stream (`token_key`).
    tokens: Mutex<PortalTokens>,
    /// Drive's input in the open full screen session.
    remote: Mutex<Option<Box<dyn Input + Send>>>,
    /// The open app streams, by token key and instance.
    live: Mutex<Vec<(String, TargetBinding)>>,
}

impl Portal {
    pub fn new(open: OpenPortal, pointer: Arc<Pointer>, drive_unlocked: bool, tokens: PortalTokens) -> Arc<Portal> {
        Arc::new(Portal {
            open,
            pointer,
            drive_unlocked,
            drive_picked: AtomicBool::new(false),
            tokens: Mutex::new(tokens),
            remote: Mutex::new(None),
            live: Mutex::new(Vec::new()),
        })
    }

    pub fn drive_picked(&self) {
        self.drive_picked.store(true, Ordering::SeqCst);
    }

    fn wants_remote(&self, app: Option<TargetBinding>) -> bool {
        app.is_none() && self.drive_unlocked && self.drive_picked.load(Ordering::SeqCst)
    }

    /// The stream for `app` (None: the full screen), open now. Call it on
    /// the capture's thread: it may wait for the user.
    pub fn capture(
        self: &Arc<Self>,
        app: Option<TargetBinding>,
        name: Option<&str>,
    ) -> Result<Box<dyn Capture>, String> {
        let mut stream = Stream {
            portal: self.clone(),
            app,
            name: name.map(str::to_string),
            session: None,
            failed: None,
        };
        stream.open()?;
        Ok(Box::new(stream))
    }

    /// Drive's input: the full screen session's remote desktop.
    pub fn drive(self: &Arc<Self>) -> Box<dyn Input + Send> {
        Box::new(PortalDrive(self.clone()))
    }
}

/// One stream's open session.
struct Session {
    capture: Box<dyn Capture>,
    remote: bool,
}

/// One stream's capture. Dropping it (closed while idle) closes its session,
/// Drive's remote desktop with it.
struct Stream {
    portal: Arc<Portal>,
    app: Option<TargetBinding>,
    /// The app's name: its window choice is kept under it.
    name: Option<String>,
    session: Option<Session>,
    /// A reopen the user refused: kept until the stream closes, so the
    /// dialog does not come back on every frame.
    failed: Option<String>,
}

impl Stream {
    fn open(&mut self) -> Result<(), String> {
        self.close();
        let p = &self.portal;
        let remote = p.wants_remote(self.app);
        // Another app of the same name has a stream open: its saved window is
        // not this one's, so the picker shows and nothing is kept for the name.
        let shared_name = |k: &String| {
            lock(&p.live)
                .iter()
                .any(|(other, binding)| other == k && Some(*binding) != self.app)
        };
        let key = token_key(self.app.is_some(), self.name.as_deref(), remote).filter(|k| !shared_name(k));
        let token = key.as_deref().and_then(|k| lock(&p.tokens).get(k).map(str::to_string));
        let ask = |restore_token| Ask {
            private: self.app.is_some(),
            remote,
            cursor_metadata: remote,
            persist: true,
            restore_token,
        };
        let keep = |token: Option<String>| {
            if let Some(k) = &key
                && let Err(e) = lock(&p.tokens).set(k, token)
            {
                eprintln!("freefall-tray: {e}");
            }
        };
        let opened = match (p.open)(&ask(token.clone()), self.app) {
            Ok(opened) => opened,
            // The portal refused the request with the token: forget it, and
            // show the dialog instead. A cancel, or the bus failing, keeps it.
            Err(e) if token.is_some() && e == portal::REQUEST_FAILED => {
                keep(None);
                (p.open)(&ask(None), self.app)?
            }
            Err(e) => return Err(e),
        };
        if opened.restore_token.is_some() {
            keep(opened.restore_token);
        }
        if remote {
            *lock(&p.remote) = opened.remote;
            p.pointer.watch(opened.cursor);
        }
        if let (Some(app), Some(k)) = (self.app, token_key(true, self.name.as_deref(), false)) {
            lock(&p.live).push((k, app));
        }
        self.session = Some(Session {
            capture: opened.capture,
            remote,
        });
        Ok(())
    }

    fn close(&mut self) {
        let Some(session) = self.session.take() else { return };
        if session.remote {
            lock(&self.portal.remote).take();
            self.portal.pointer.watch(None);
        }
        if let (Some(app), Some(k)) = (self.app, token_key(true, self.name.as_deref(), false)) {
            let mut live = lock(&self.portal.live);
            if let Some(i) = live.iter().position(|(other, binding)| *other == k && *binding == app) {
                live.remove(i);
            }
        }
    }

    fn capture(&self) -> Option<&dyn Capture> {
        self.session.as_ref().map(|s| s.capture.as_ref())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.close();
    }
}

impl Capture for Stream {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.capture().map(|c| c.displays()).unwrap_or_default()
    }

    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.capture()?.display_bounds(display)
    }

    fn windows(&self) -> Vec<WindowInfo> {
        self.capture().map(|c| c.windows()).unwrap_or_default()
    }

    /// Drive was picked since this session opened without RemoteDesktop:
    /// a task's first frame reopens it with it, before Drive acts.
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let remote = self.session.as_ref().is_some_and(|s| s.remote);
        if self.portal.wants_remote(self.app)
            && !remote
            && let Err(e) = self.open()
        {
            self.failed = Some(e.clone());
            return Err(e);
        }
        match self.session.as_mut() {
            Some(s) => s.capture.grab(display, plan),
            None => Err("the screen sharing session is not open".into()),
        }
    }
}

/// What a Drive post gets without the full screen's remote desktop.
pub const NO_REMOTE_DESKTOP: &str = "bad_command: Drive on this desktop works through the whole screen's sharing session, which is not open (Private mode, or the remote control dialog was declined). Turn Private off and start the task again.";

/// Drive's input on Wayland: the remote desktop of the open full screen session.
struct PortalDrive(Arc<Portal>);

impl Input for PortalDrive {
    fn name(&self) -> &'static str {
        "portal-remote-desktop"
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match lock(&self.0.remote).as_mut() {
            Some(remote) => remote.post(events, mode, target),
            None => Err(NO_REMOTE_DESKTOP.into()),
        }
    }

    fn held(&self) -> Vec<String> {
        lock(&self.0.remote).as_ref().map(|r| r.held()).unwrap_or_default()
    }

    /// A closed session let go of everything with it.
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        lock(&self.0.remote)
            .as_mut()
            .map_or(Ok(Vec::new()), |r| r.release_all())
    }
}

pub fn apps() -> Result<Vec<App>, String> {
    Ok(tray::apps()?
        .into_iter()
        .filter_map(|c| {
            let name = c.names.iter().find(|n| !n.trim().is_empty())?.trim().to_string();
            Some(App {
                binding: c.binding,
                name,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::capture;

    /// A portal session's stream: counts the sessions open.
    struct FakeStream(Arc<AtomicUsize>);

    impl Drop for FakeStream {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Capture for FakeStream {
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

    /// Drive's device in a fake session: counts posts.
    struct FakeRemote(Arc<AtomicUsize>);

    impl Input for FakeRemote {
        fn name(&self) -> &'static str {
            "fake-remote"
        }
        fn post(&mut self, _e: &[PlannedEvent], _m: Mode, _t: Option<TargetBinding>) -> Result<&'static str, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok("hid-events")
        }
    }

    /// The screen sharing portal, faked: every ask is kept, every session
    /// hands back a new restore token, and the cursor is far from anything.
    #[derive(Clone, Default)]
    struct FakePortal {
        asks: Arc<Mutex<Vec<Ask>>>,
        open: Arc<AtomicUsize>,
        posts: Arc<AtomicUsize>,
        refuse_remote: Arc<AtomicBool>,
        refuse_tokens: Arc<AtomicBool>,
        /// The next open fails so.
        fail: Arc<Mutex<Option<String>>>,
    }

    impl FakePortal {
        fn opener(&self) -> OpenPortal {
            let fake = self.clone();
            Box::new(move |ask, _app| {
                let n = {
                    let mut asks = fake.asks.lock().unwrap();
                    asks.push(ask.clone());
                    asks.len()
                };
                if ask.remote && fake.refuse_remote.load(Ordering::SeqCst) {
                    return Err("the user cancelled the portal dialog".into());
                }
                if ask.restore_token.is_some() && fake.refuse_tokens.load(Ordering::SeqCst) {
                    return Err(portal::REQUEST_FAILED.into());
                }
                if let Some(e) = fake.fail.lock().unwrap().take() {
                    return Err(e);
                }
                fake.open.fetch_add(1, Ordering::SeqCst);
                Ok(Opened {
                    capture: Box::new(FakeStream(fake.open.clone())),
                    remote: ask
                        .remote
                        .then(|| Box::new(FakeRemote(fake.posts.clone())) as Box<dyn Input + Send>),
                    cursor: ask.cursor_metadata.then(|| {
                        Box::new(|| Some(((5000.0, 5000.0), Instant::now() + Duration::from_secs(1)))) as CursorProbe
                    }),
                    restore_token: Some(format!("t{n}")),
                })
            })
        }
        fn asks(&self) -> Vec<Ask> {
            self.asks.lock().unwrap().clone()
        }
        fn open_now(&self) -> usize {
            self.open.load(Ordering::SeqCst)
        }
    }

    fn plan() -> CapturePlan {
        CapturePlan {
            region: [0.0, 0.0, 2.0, 2.0],
            keep: None,
            windows: None,
        }
    }

    fn known() -> capture::KnownDisplays {
        Arc::new(Mutex::new(Vec::new()))
    }

    #[test]
    fn the_portal_closes_when_idle_and_reopens_silently_with_its_token() {
        let fake = FakePortal::default();
        let portal = Portal::new(fake.opener(), Arc::new(Pointer::new()), false, PortalTokens::default());
        let idle = Duration::from_millis(100);
        let mut source =
            capture::on_own_thread_timed(Box::new(move || portal.capture(None, None)), known(), idle, idle);
        assert!(source.grab(1, &plan()).is_ok());
        assert_eq!(fake.open_now(), 1);
        assert_eq!(
            fake.asks()[0],
            Ask {
                private: false,
                remote: false,
                cursor_metadata: false,
                persist: true,
                restore_token: None,
            },
            "the first time, the dialog; the choice is kept"
        );
        // No task for the idle time: the session closes (the recording
        // indicator goes off with it).
        std::thread::sleep(idle * 3);
        assert_eq!(fake.open_now(), 0);
        // The next task reopens it with the token: no dialog.
        assert!(source.grab(1, &plan()).is_ok());
        assert_eq!(fake.open_now(), 1);
        assert_eq!(fake.asks()[1].restore_token.as_deref(), Some("t1"));
        assert!(fake.asks()[1].persist);
    }

    fn token_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("freefall-portal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("portal-tokens.toml")
    }

    #[test]
    fn an_apps_window_choice_is_kept_across_restarts() {
        let path = token_file("restart");
        let fake = FakePortal::default();
        let first_run = Portal::new(
            fake.opener(),
            Arc::new(Pointer::new()),
            false,
            PortalTokens::load(Some(path.clone())),
        );
        let gedit = TargetBinding { pid: 30, start_time: 4 };
        drop(first_run.capture(Some(gedit), Some("gedit")).expect("open"));
        drop(first_run.capture(None, None).expect("open"));
        assert_eq!(fake.asks()[0].restore_token, None, "the picker, the first time");

        // A restart: gedit runs again under another pid.
        let next_run = Portal::new(
            fake.opener(),
            Arc::new(Pointer::new()),
            false,
            PortalTokens::load(Some(path.clone())),
        );
        let gedit_again = TargetBinding { pid: 31, start_time: 9 };
        drop(next_run.capture(Some(gedit_again), Some("gedit")).expect("open"));
        drop(next_run.capture(None, None).expect("open"));
        let asks = fake.asks();
        assert_eq!(
            asks[2].restore_token.as_deref(),
            Some("t1"),
            "gedit's choice, no picker"
        );
        assert_eq!(asks[3].restore_token.as_deref(), Some("t2"), "the screen's choice");
        let other = TargetBinding { pid: 40, start_time: 1 };
        drop(next_run.capture(Some(other), Some("kate")).expect("open"));
        assert_eq!(fake.asks()[4].restore_token, None, "another app asks once itself");
    }

    #[test]
    fn a_refused_token_falls_back_to_the_picker() {
        let path = token_file("refused");
        let mut kept = PortalTokens::load(Some(path.clone()));
        kept.set("screen", Some("stale".into())).unwrap();
        let fake = FakePortal::default();
        fake.refuse_tokens.store(true, Ordering::SeqCst);
        let portal = Portal::new(
            fake.opener(),
            Arc::new(Pointer::new()),
            false,
            PortalTokens::load(Some(path.clone())),
        );
        let _screen = portal.capture(None, None).expect("the picker instead of a failure");
        let asks = fake.asks();
        assert_eq!(asks.len(), 2, "tried once more");
        assert_eq!(asks[0].restore_token.as_deref(), Some("stale"));
        assert_eq!(asks[1].restore_token, None, "without the token: the dialog shows");
        assert_eq!(
            PortalTokens::load(Some(path)).get("screen"),
            Some("t2"),
            "the stale token is gone, the new choice kept"
        );
    }

    #[test]
    fn a_cancel_or_a_bus_failure_keeps_the_token() {
        let path = token_file("kept");
        let mut kept = PortalTokens::load(Some(path.clone()));
        kept.set("screen", Some("good".into())).unwrap();
        let fake = FakePortal::default();
        let portal = Portal::new(
            fake.opener(),
            Arc::new(Pointer::new()),
            false,
            PortalTokens::load(Some(path.clone())),
        );
        for e in [portal::CANCELLED, "portal: the bus went away"] {
            *fake.fail.lock().unwrap() = Some(e.to_string());
            assert_eq!(portal.capture(None, None).err().as_deref(), Some(e));
        }
        assert_eq!(fake.asks().len(), 2, "no second dialog after a cancel");
        assert_eq!(PortalTokens::load(Some(path)).get("screen"), Some("good"));
    }

    #[test]
    fn two_apps_of_one_name_do_not_share_a_window() {
        let path = token_file("same-name");
        let mut kept = PortalTokens::load(Some(path.clone()));
        kept.set("app:gedit", Some("first".into())).unwrap();
        let fake = FakePortal::default();
        let portal = Portal::new(
            fake.opener(),
            Arc::new(Pointer::new()),
            false,
            PortalTokens::load(Some(path.clone())),
        );
        let one = portal
            .capture(Some(TargetBinding { pid: 1, start_time: 1 }), Some("gedit"))
            .expect("open");
        let two = portal
            .capture(Some(TargetBinding { pid: 2, start_time: 2 }), Some("gedit"))
            .expect("open");
        let asks = fake.asks();
        assert_eq!(asks[0].restore_token.as_deref(), Some("first"));
        assert_eq!(asks[1].restore_token, None, "the second gedit gets the picker");
        assert_eq!(
            PortalTokens::load(Some(path.clone())).get("app:gedit"),
            Some("t1"),
            "the second's choice does not replace the first's"
        );
        drop((one, two));
        let _again = portal
            .capture(Some(TargetBinding { pid: 2, start_time: 2 }), Some("gedit"))
            .expect("open");
        assert_eq!(
            fake.asks()[2].restore_token.as_deref(),
            Some("t1"),
            "alone again: the kept window"
        );
    }

    #[test]
    fn drive_joins_the_full_screen_session_once_picked() {
        let fake = FakePortal::default();
        let pointer = Arc::new(Pointer::new());
        let portal = Portal::new(fake.opener(), pointer.clone(), true, PortalTokens::default());
        let mut drive = portal.drive();
        let click = [PlannedEvent::MouseMove { x: 1.0, y: 1.0 }];

        let mut screen = portal.capture(None, None).expect("open");
        assert!(!fake.asks()[0].remote, "the app starts with screen sharing only");
        assert_eq!(drive.post(&click, Mode::Drive, None), Err(NO_REMOTE_DESKTOP.into()));

        portal.drive_picked();
        assert!(screen.grab(1, &plan()).is_ok());
        let ask = fake.asks()[1].clone();
        assert!(ask.remote && ask.cursor_metadata && ask.persist, "{ask:?}");
        assert_eq!(fake.open_now(), 1, "the session without remote desktop closed");
        assert_eq!(drive.post(&click, Mode::Drive, None), Ok("hid-events"));
        assert_eq!(fake.posts.load(Ordering::SeqCst), 1);
        assert!(screen.grab(1, &plan()).is_ok());
        assert_eq!(fake.asks().len(), 2, "open while a task runs");
        // The stream's cursor is watched now, for the takeover.
        pointer.agent_moved((1.0, 1.0));
        assert!(pointer.took_over());

        // One app's window never takes remote desktop.
        let _app = portal
            .capture(Some(TargetBinding { pid: 3, start_time: 4 }), Some("gedit"))
            .expect("open");
        assert!(!fake.asks()[2].remote && fake.asks()[2].private);

        // Closed while idle: Drive's input goes with it, and so does the cursor.
        drop(screen);
        assert_eq!(drive.post(&click, Mode::Drive, None), Err(NO_REMOTE_DESKTOP.into()));
        pointer.agent_moved((1.0, 1.0));
        assert!(!pointer.took_over());
        let _again = portal.capture(None, None).expect("open");
        assert_eq!(
            fake.asks()[3].restore_token.as_deref(),
            Some("t2"),
            "remote desktop's own token"
        );
    }

    #[test]
    fn a_refused_remote_desktop_dialog_is_not_asked_again_every_frame() {
        let fake = FakePortal::default();
        fake.refuse_remote.store(true, Ordering::SeqCst);
        let portal = Portal::new(fake.opener(), Arc::new(Pointer::new()), true, PortalTokens::default());
        let mut screen = portal.capture(None, None).expect("open");
        portal.drive_picked();
        assert!(screen.grab(1, &plan()).is_err());
        assert!(screen.grab(1, &plan()).is_err());
        assert_eq!(fake.asks().len(), 2, "one dialog until the stream closes");

        // Locked Drive never asks for remote desktop, picked or not.
        let locked = FakePortal::default();
        let portal = Portal::new(
            locked.opener(),
            Arc::new(Pointer::new()),
            false,
            PortalTokens::default(),
        );
        portal.drive_picked();
        let _screen = portal.capture(None, None).expect("open");
        assert!(!locked.asks()[0].remote);
    }

    #[test]
    fn portal_and_grab_events_become_the_apps_keys() {
        let event = |shortcut, pressed, token: Option<&str>| ShortcutEvent {
            shortcut,
            pressed,
            activation_token: token.map(str::to_string),
        };
        assert_eq!(
            to_key(event(Shortcut::Talk, true, Some("t1"))),
            Some(Key::TalkDown {
                activation_token: Some("t1".into())
            })
        );
        assert_eq!(to_key(event(Shortcut::Talk, false, None)), Some(Key::TalkUp));
        assert_eq!(to_key(event(Shortcut::Stop, true, None)), Some(Key::Stop));
        assert_eq!(to_key(event(Shortcut::Stop, false, None)), None, "a stop is its press");
    }
}
