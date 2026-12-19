//! The desktop for QML (`Desktop`): blur behind the glass, where the
//! companion shows, reduce motion, push to talk and the stop key. The
//! decisions are `crate::platform`'s; this only connects them to Qt.

use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QRectF, QString};

use crate::platform::{
    self, COMPANION_INSIDE_NOTE, HotkeyGuard, KEYS_UNAVAILABLE, Key, OnKey, PushToTalk, TAP, Talk, Tap,
};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qrectf.h");
        type QRectF = cxx_qt_lib::QRectF;

        include!("freefall-tray/src/desktop.h");
        /// Qt's platform plugin: "wayland", "xcb", "windows", "offscreen".
        #[namespace = "freefall"]
        #[cxx_name = "desktopPlatformName"]
        fn desktop_platform_name() -> QString;
        /// KWin's blur effect is on (KWindowEffects).
        #[namespace = "freefall"]
        #[cxx_name = "desktopKWinBlur"]
        fn desktop_kwin_blur() -> bool;
        /// Blur behind a rounded rectangle of the window (logical pixels).
        ///
        /// # Safety
        /// `window` is a live QWindow.
        #[namespace = "freefall"]
        #[cxx_name = "desktopBlurBehind"]
        unsafe fn desktop_blur_behind(window: *mut QObject, x: f64, y: f64, w: f64, h: f64, radius: f64) -> bool;
        /// The native window handle (HWND on Windows) and its device pixel
        /// ratio.
        ///
        /// # Safety
        /// `window` is a live QWindow.
        #[namespace = "freefall"]
        #[cxx_name = "desktopWindowHandle"]
        unsafe fn desktop_window_handle(window: *mut QObject) -> usize;
        /// # Safety
        /// `window` is a live QWindow.
        #[namespace = "freefall"]
        #[cxx_name = "desktopPixelRatio"]
        unsafe fn desktop_pixel_ratio(window: *mut QObject) -> f64;
        /// Show and focus the window, with the compositor's activation
        /// token when there is one (Wayland).
        ///
        /// # Safety
        /// `window` is a live QWindow.
        #[namespace = "freefall"]
        #[cxx_name = "desktopActivate"]
        unsafe fn desktop_activate(window: *mut QObject, token: &QString);
    }

    #[auto_cxx_name]
    extern "RustQt" {
        /// The desktop for QML: blur, the companion's place, reduce motion,
        /// push to talk and the stop key.
        #[qobject]
        #[qml_element]
        #[qproperty(bool, reduce_motion, READ, NOTIFY)]
        #[qproperty(bool, listening, READ, NOTIFY)]
        /// A confirm pill floats on screen (QML sets it): a tap then hands
        /// it the keyboard instead of toggling the popover.
        #[qproperty(bool, pill_floating, READ, WRITE, NOTIFY)]
        /// Why the global keys could not be bound, in plain words, or "".
        #[qproperty(QString, keys_problem, READ, NOTIFY)]
        type Desktop = super::DesktopRust;

        /// Push to talk was tapped while a pill floats: the lowest-numbered
        /// pill takes the keyboard. `token` as for `talk_tapped`.
        #[qsignal]
        fn pill_focus_requested(self: Pin<&mut Desktop>, token: QString);

        /// Push to talk was tapped: open or close the popover. `token` is
        /// the compositor's activation token, or "".
        #[qsignal]
        fn talk_tapped(self: Pin<&mut Desktop>, token: QString);
        /// Held past the tap: listening starts (`listening` turns true).
        #[qsignal]
        fn talk_started(self: Pin<&mut Desktop>);
        /// Let go: listening ends.
        #[qsignal]
        fn talk_ended(self: Pin<&mut Desktop>);
        /// Super+Esc, or Esc twice while an assistant acts.
        #[qsignal]
        fn stop_pressed(self: Pin<&mut Desktop>);

        /// Blur behind the glass, `glass` in the window's logical pixels,
        /// with rounded corners; `dark` tints Acrylic for Smoked glass.
        /// Returns "KWin", "Acrylic" or "TintOnly".
        ///
        /// # Safety
        /// `window` is a live QQuickWindow (QML passes the Window).
        #[qinvokable]
        unsafe fn blur(self: &Desktop, window: *mut QObject, glass: &QRectF, radius: f64, dark: bool) -> QString;

        /// The companion can float over other apps.
        #[qinvokable]
        fn overlay_supported(self: &Desktop) -> bool;

        /// What Settings says where it cannot.
        #[qinvokable]
        fn companion_note(self: &Desktop) -> QString;

        /// Typing stops Drive on this desktop (not on Wayland), for the
        /// consent sheet.
        #[qinvokable]
        fn typing_stops_drive(self: &Desktop) -> bool;

        /// Bind the global keys (the real app only; once).
        #[qinvokable]
        fn start_hotkeys(self: Pin<&mut Desktop>);

        /// Watch for Esc twice while an assistant acts.
        #[qinvokable]
        fn watch_escape(self: Pin<&mut Desktop>, on: bool);

        /// Read the reduce motion setting again (when the popover opens).
        #[qinvokable]
        fn refresh_motion(self: Pin<&mut Desktop>);

        /// The popover hid; `lost_focus` when it hid because it lost the focus.
        #[qinvokable]
        fn popover_hidden(self: Pin<&mut Desktop>, lost_focus: bool);

        /// A toggle (tray icon, tap) opens the popover now.
        #[qinvokable]
        fn toggle_opens(self: &Desktop, visible: bool) -> bool;

        /// Show and focus `window`, with an activation token or "".
        ///
        /// # Safety
        /// `window` is a live QWindow.
        #[qinvokable]
        unsafe fn activate(self: &Desktop, window: *mut QObject, token: &QString);

        /// The popover's mic button: pressed and let go. A hold listens as
        /// the key's does; a tap does nothing (the popover is open).
        #[qinvokable]
        fn talk_pressed(self: Pin<&mut Desktop>);
        #[qinvokable]
        fn talk_released(self: Pin<&mut Desktop>);
    }

    impl cxx_qt::Threading for Desktop {}
    impl cxx_qt::Initialize for Desktop {}
}

pub struct DesktopRust {
    reduce_motion: bool,
    listening: bool,
    pill_floating: bool,
    keys_problem: QString,
    talk: PushToTalk,
    clock: Instant,
    focus_hidden_at: Option<Instant>,
    hotkeys: Arc<Mutex<Option<HotkeyGuard>>>,
    hotkeys_started: bool,
    watching: bool,
    /// The activation token of the press being held, for a tap's window.
    token: String,
    /// The next press comes from the popover's mic button, and the press
    /// being held does.
    from_mic: bool,
    press_from_mic: bool,
}

impl Default for DesktopRust {
    fn default() -> Self {
        DesktopRust {
            reduce_motion: false,
            listening: false,
            pill_floating: false,
            keys_problem: QString::default(),
            talk: PushToTalk::default(),
            clock: Instant::now(),
            focus_hidden_at: None,
            hotkeys: Arc::default(),
            hotkeys_started: false,
            watching: false,
            token: String::new(),
            from_mic: false,
            press_from_mic: false,
        }
    }
}

impl cxx_qt::Initialize for qobject::Desktop {
    fn initialize(self: Pin<&mut Self>) {
        crate::bench::register_desktop(self.qt_thread());
        self.refresh_motion();
    }
}

impl qobject::Desktop {
    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    unsafe fn blur(&self, window: *mut qobject::QObject, glass: &QRectF, radius: f64, dark: bool) -> QString {
        let glass = [glass.x(), glass.y(), glass.width(), glass.height()];
        // SAFETY: QML passes its live Window.
        let kind = unsafe { platform::enable_blur(window, glass, radius, dark) };
        QString::from(kind.name())
    }

    fn overlay_supported(&self) -> bool {
        platform::overlay_supported()
    }

    fn companion_note(&self) -> QString {
        QString::from(COMPANION_INSIDE_NOTE)
    }

    fn typing_stops_drive(&self) -> bool {
        platform::typing_stops_drive()
    }

    fn start_hotkeys(mut self: Pin<&mut Self>) {
        if self.hotkeys_started || !platform::live() {
            return;
        }
        self.as_mut().rust_mut().hotkeys_started = true;
        let qt = self.qt_thread();
        let slot = self.hotkeys.clone();
        let on_key: OnKey = Arc::new(move |key| {
            // The GUI thread is gone when this fails: nothing left to tell.
            let _ = qt.queue(move |desktop| desktop.on_key(key));
        });
        let ready = self.qt_thread();
        thread::spawn(move || {
            // The portal's dialog may take a while: off the GUI thread.
            match platform::hotkey(on_key) {
                Ok(guard) => {
                    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(guard);
                    // A watch asked for while the keys were binding applies now.
                    let _ = ready.queue(|desktop| {
                        let on = desktop.watching;
                        desktop.apply_watch(on);
                    });
                }
                Err(e) => {
                    eprintln!("freefall-tray: no global keys: {e}");
                    let _ = ready.queue(|mut desktop| {
                        desktop.as_mut().rust_mut().keys_problem = QString::from(KEYS_UNAVAILABLE);
                        desktop.as_mut().keys_problem_changed();
                    });
                }
            }
        });
    }

    fn watch_escape(mut self: Pin<&mut Self>, on: bool) {
        self.as_mut().rust_mut().watching = on;
        self.apply_watch(on);
    }

    fn apply_watch(&self, on: bool) {
        if let Some(guard) = self.hotkeys.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            guard.watch_escape(on);
        }
    }

    fn refresh_motion(mut self: Pin<&mut Self>) {
        let reduce = platform::reduce_motion();
        if self.reduce_motion != reduce {
            self.as_mut().rust_mut().reduce_motion = reduce;
            self.as_mut().reduce_motion_changed();
        }
    }

    fn popover_hidden(mut self: Pin<&mut Self>, lost_focus: bool) {
        self.as_mut().rust_mut().focus_hidden_at = lost_focus.then(Instant::now);
    }

    fn toggle_opens(&self, visible: bool) -> bool {
        platform::toggle_opens(visible, self.focus_hidden_at.map(|at| at.elapsed()))
    }

    unsafe fn activate(&self, window: *mut qobject::QObject, token: &QString) {
        // SAFETY: QML passes its live Window.
        unsafe { qobject::desktop_activate(window, token) }
    }

    fn talk_pressed(mut self: Pin<&mut Self>) {
        if self.talk.down() {
            return;
        }
        self.as_mut().rust_mut().from_mic = true;
        self.on_key(Key::TalkDown { activation_token: None });
    }

    fn talk_released(self: Pin<&mut Self>) {
        self.on_key(Key::TalkUp);
    }

    pub(crate) fn on_key(mut self: Pin<&mut Self>, key: Key) {
        let now = self.now();
        match key {
            Key::TalkDown { activation_token } => {
                let Some(press) = self.as_mut().rust_mut().talk.press(now) else {
                    return;
                };
                // The key, unless the mic button just said otherwise.
                let from_mic = std::mem::take(&mut self.as_mut().rust_mut().from_mic);
                self.as_mut().rust_mut().press_from_mic = from_mic;
                // The token is for the window a tap opens: kept until the release.
                self.as_mut().rust_mut().token = activation_token.unwrap_or_default();
                let qt = self.qt_thread();
                // One short sleep per press, only while the key is down.
                thread::spawn(move || {
                    thread::sleep(TAP);
                    let _ = qt.queue(move |desktop| desktop.hold_check(press));
                });
            }
            Key::TalkUp => {
                let talk = self.as_mut().rust_mut().talk.release(now);
                self.apply(talk);
            }
            Key::Stop => self.stop_pressed(),
        }
    }

    fn hold_check(mut self: Pin<&mut Self>, press: u64) {
        let now = self.now();
        let talk = self.as_mut().rust_mut().talk.held(press, now);
        self.apply(talk);
    }

    fn apply(mut self: Pin<&mut Self>, talk: Option<Talk>) {
        let listening = self.talk.listening();
        if self.listening != listening {
            self.as_mut().rust_mut().listening = listening;
            self.as_mut().listening_changed();
        }
        match talk {
            // A tap on the popover's own mic button is no toggle: only a
            // hold means something there.
            Some(Talk::Toggle) if self.press_from_mic => {}
            Some(Talk::Toggle) => {
                let token = QString::from(std::mem::take(&mut self.as_mut().rust_mut().token).as_str());
                match platform::tap_action(self.pill_floating) {
                    Tap::FocusPill => self.pill_focus_requested(token),
                    Tap::TogglePopover => self.talk_tapped(token),
                }
            }
            Some(Talk::Listen) => self.talk_started(),
            Some(Talk::EndListening) => self.talk_ended(),
            None => {}
        }
    }
}
