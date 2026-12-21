//! The desktop under the app: blur behind the glass, the global keys (push
//! to talk and stop), whether the companion can float over other apps, the
//! system's reduce motion setting, and the real capture, accessibility and
//! input backends the assistants use.
//!
//! Every decision is a pure function here, tested on any OS; `linux.rs` and
//! `windows.rs` only ask the system. QML binds to `crate::desktop`.
//!
//! Push to talk (Ctrl+Space): a tap (let go within 300 ms) opens or closes
//! the popover; a hold starts listening and letting go ends it. Linux binds
//! it in the same GlobalShortcuts portal session as the stop key, Super+Esc
//! (one dialog), with X11 key grabs where the portal has no GlobalShortcuts;
//! Windows uses RegisterHotKey and a keyboard hook only while it is held.
//! Esc twice also stops everything while an assistant acts (Windows, X11).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::desktop::qobject::QObject;
use freefall_client_core::backend::{Accessibility, AxAction, Capture, Input};
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::{AxNode, ProcessProbe, TargetBinding};
use freefall_client_core::protocol::{AxElement, Mode};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as os;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as os;
#[cfg(not(any(target_os = "linux", windows)))]
mod other;
#[cfg(not(any(target_os = "linux", windows)))]
use other as os;

// ------------------------------------------------------------------ backends

/// An app the user can pick as the target (Background, Private).
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub binding: TargetBinding,
    pub name: String,
}

/// Apps with a window, for the target picker.
pub fn apps() -> Result<Vec<App>, String> {
    os::apps()
}

/// Opens the full screen (None) or one app's capture, on the calling
/// thread; it may wait for the user (Wayland's picker). The app runs it on
/// the capture's own thread (`capture::on_own_thread`).
/// `name` is the app's (Wayland keeps the app's window choice under it).
pub fn open_capture(target: Option<TargetBinding>, name: Option<&str>) -> Result<Box<dyn Capture>, String> {
    #[cfg(target_os = "linux")]
    {
        linux::open_capture(target, name)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = name;
        os::open_capture(target)
    }
}

/// The one OS input backend the assistants share through the lease.
pub fn input() -> Box<dyn Input + Send> {
    os::input()
}

/// An assistant starts a session in Drive. On Wayland the full screen's
/// portal session takes RemoteDesktop from then on (one more dialog, once).
pub fn drive_picked() {
    #[cfg(target_os = "linux")]
    linux::drive_picked();
}

fn wayland() -> bool {
    #[cfg(target_os = "linux")]
    {
        freefall_linux::tray::display_server() == freefall_linux::display::DisplayServer::Wayland
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Typing stops Drive here (Windows, X11); Wayland hides the keyboard from
/// apps, so there only moving the pointer or Super+Esc stops it.
pub fn typing_stops_drive() -> bool {
    !wayland()
}

/// Drive acts through the whole screen's sharing session (Wayland), so it
/// does not run in Private mode.
pub fn drive_needs_full_screen() -> bool {
    wayland()
}

/// Accessibility and the process probe for one assistant's session, made on
/// its thread. Accessibility that cannot start refuses every read with why.
/// `background`: a Background session, whose element actions must not bring
/// the app to the front.
pub fn own(target: Option<TargetBinding>, background: bool) -> (Box<dyn Accessibility>, Box<dyn ProcessProbe>) {
    let ax = os::accessibility(target, background).unwrap_or_else(|why| Box::new(NoAccessibility(why)));
    (ax, os::process_probe())
}

/// Accessibility that is not there, and why.
pub struct NoAccessibility(pub String);

impl Accessibility for NoAccessibility {
    fn tree(&mut self, _t: TargetBinding, _r: [f64; 4], _f: [u32; 2]) -> Result<Vec<AxNode>, String> {
        Err(self.0.clone())
    }
    fn act(&mut self, _t: TargetBinding, _e: &AxElement, _a: &AxAction) -> Result<&'static str, String> {
        Err(self.0.clone())
    }
}

/// Drive's input for Drive, only while Drive is unlocked on this desktop
/// (`drive` is None otherwise, and Drive is refused); `other` for the rest.
pub struct ByMode {
    pub drive: Option<Box<dyn Input + Send>>,
    pub other: Box<dyn Input + Send>,
}

impl Input for ByMode {
    fn name(&self) -> &'static str {
        self.drive.as_ref().map_or_else(|| self.other.name(), |d| d.name())
    }
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match (mode, &mut self.drive) {
            (Mode::Drive, Some(drive)) => drive.post(events, mode, target),
            (Mode::Drive, None) => Err(DRIVE_LOCKED.into()),
            _ => self.other.post(events, mode, target),
        }
    }
    fn held(&self) -> Vec<String> {
        self.drive.as_ref().map(|d| d.held()).unwrap_or_default()
    }
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.drive.as_mut().map_or(Ok(Vec::new()), |d| d.release_all())
    }
}

/// What a Drive post gets while Drive is locked here.
pub const DRIVE_LOCKED: &str = "bad_command: Drive is locked on this desktop";

/// Input that posts nothing (`--fake`, and systems without a backend).
pub struct NoInput;

impl Input for NoInput {
    fn name(&self) -> &'static str {
        "none"
    }
    fn post(&mut self, _e: &[PlannedEvent], _m: Mode, _t: Option<TargetBinding>) -> Result<&'static str, String> {
        Err("bad_command: this app posts no input here".into())
    }
}

// ------------------------------------------------------------------ blur

/// What is behind the glass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlurKind {
    /// KWin blurs the desktop behind the glass (Plasma, Wayland or X11).
    KWin,
    /// Windows 11's Acrylic backdrop.
    Acrylic,
    /// No blur: the glass's tint and its stronger readability floor alone.
    TintOnly,
}

impl BlurKind {
    pub fn name(self) -> &'static str {
        match self {
            BlurKind::KWin => "KWin",
            BlurKind::Acrylic => "Acrylic",
            BlurKind::TintOnly => "TintOnly",
        }
    }

    /// The glass may be clearer (Theme.blurBehind).
    pub fn blurs(self) -> bool {
        self != BlurKind::TintOnly
    }
}

/// The desktop family the app was built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Linux,
    Windows,
    Other,
}

pub const FAMILY: Family = if cfg!(target_os = "linux") {
    Family::Linux
} else if cfg!(windows) {
    Family::Windows
} else {
    Family::Other
};

/// The blur the glass gets: KWin where Qt runs on Wayland or X11 and KWin's
/// blur effect is on, Acrylic where Windows took the backdrop (Windows 11
/// 22H2 and later), else tint only. `applied` is whether the system took
/// the request; offscreen (tests, renders) never blurs.
pub fn blur_kind(family: Family, qt_platform: &str, effect_available: bool, applied: bool) -> BlurKind {
    let on_screen = !matches!(qt_platform, "offscreen" | "minimal" | "");
    match family {
        Family::Linux if on_screen && effect_available && applied => BlurKind::KWin,
        Family::Windows if qt_platform == "windows" && applied => BlurKind::Acrylic,
        _ => BlurKind::TintOnly,
    }
}

// ------------------------------------------------------------------ the companion

/// Where the companion cannot float (Wayland without the layer shell, as on
/// GNOME), the drop and pill show in the popover and Settings says this.
pub const COMPANION_INSIDE_NOTE: &str = "Floating companion unavailable on this desktop";

/// The companion floats over other apps: everywhere but on Wayland without
/// the layer shell.
pub fn overlay_supported_for(qt_platform: &str, layer_shell: bool) -> bool {
    !qt_platform.starts_with("wayland") || layer_shell
}

// ------------------------------------------------------------------ push to talk

/// Let go within this long and it was a tap.
pub const TAP: Duration = Duration::from_millis(300);

/// What a push to talk key means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Talk {
    /// Tapped: open or close the popover.
    Toggle,
    /// Held past the tap: start listening.
    Listen,
    /// Let go after listening.
    EndListening,
}

/// Tap or hold, from press and release times (seconds) and the check made
/// [`TAP`] after a press. A repeat press while held changes nothing.
#[derive(Debug, Default)]
pub struct PushToTalk {
    down_at: Option<f64>,
    listening: bool,
    /// Which press the pending hold check belongs to.
    press: u64,
}

impl PushToTalk {
    /// The key went down. Returns the press to name in [`held`](Self::held)
    /// after `TAP`, or None for a repeat.
    pub fn press(&mut self, t: f64) -> Option<u64> {
        if self.down_at.is_some() {
            return None;
        }
        self.down_at = Some(t);
        self.press += 1;
        Some(self.press)
    }

    /// `TAP` after `press`: still down, so it is a hold.
    pub fn held(&mut self, press: u64, t: f64) -> Option<Talk> {
        let down = self.down_at?;
        if press != self.press || self.listening || t - down < TAP.as_secs_f64() {
            return None;
        }
        self.listening = true;
        Some(Talk::Listen)
    }

    /// The key went up.
    pub fn release(&mut self, t: f64) -> Option<Talk> {
        let down = self.down_at.take()?;
        if std::mem::take(&mut self.listening) {
            Some(Talk::EndListening)
        } else if t - down < TAP.as_secs_f64() {
            Some(Talk::Toggle)
        } else {
            // Held, but the hold check never came (a busy GUI): too late to
            // have heard anything.
            None
        }
    }

    pub fn listening(&self) -> bool {
        self.listening
    }

    /// A press is held (from the key or the mic button).
    pub fn down(&self) -> bool {
        self.down_at.is_some()
    }
}

// ------------------------------------------------------------------ what a tap does

/// What a tap of push to talk does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// Open or close the popover.
    TogglePopover,
    /// A confirm pill floats on screen: the lowest-numbered one takes the
    /// keyboard (Enter approves, Esc cancels) instead. A pill never takes
    /// it by itself.
    FocusPill,
}

/// `pill_floating`: a confirm pill shows in its own window (not inside the
/// popover, where the popover's keys answer it).
pub fn tap_action(pill_floating: bool) -> Tap {
    if pill_floating {
        Tap::FocusPill
    } else {
        Tap::TogglePopover
    }
}

// ------------------------------------------------------------------ the popover's toggle

/// A click on the tray icon while the popover is open first takes the focus
/// from the popover, which hides it; the click then arrives. Within this long
/// after such a hide, the click means "close", so it does not open it again.
pub const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// Whether a toggle opens the popover. `since_focus_hide` is how long ago it
/// hid because it lost the focus (None: it did not).
pub fn toggle_opens(visible: bool, since_focus_hide: Option<Duration>) -> bool {
    !visible && since_focus_hide.is_none_or(|d| d >= REOPEN_GUARD)
}

// ------------------------------------------------------------------ reduce motion

/// KDE's "Animation speed" set to instant (`AnimationDurationFactor=0` in
/// kdeglobals' `[KDE]` group).
pub fn kde_reduce_motion(kdeglobals: &str) -> bool {
    let mut in_kde = false;
    for line in kdeglobals.lines().map(str::trim) {
        if line.starts_with('[') {
            in_kde = line == "[KDE]";
        } else if in_kde
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "AnimationDurationFactor"
        {
            return value.trim().parse::<f64>().is_ok_and(|f| f <= 0.0);
        }
    }
    false
}

// ------------------------------------------------------------------ the global keys

/// Shown at the top of the popover when the global keys could not be bound
/// (the details go to the log).
pub const KEYS_UNAVAILABLE: &str = if cfg!(windows) {
    "Ctrl+Space and Win+Esc are not available on this desktop."
} else {
    "Ctrl+Space and Super+Esc are not available on this desktop."
};

/// A global key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// Push to talk went down; on Wayland the compositor may send a token
    /// that lets the popover take the focus.
    TalkDown {
        activation_token: Option<String>,
    },
    TalkUp,
    /// Super+Esc, or Esc twice while watching.
    Stop,
}

/// Called on a platform thread for each key.
pub type OnKey = Arc<dyn Fn(Key) + Send + Sync>;

/// Holds the global keys; dropping it lets them go (where the platform can).
pub struct HotkeyGuard(os::Hotkeys);

impl HotkeyGuard {
    /// Watch for Esc twice (while an assistant acts) or stop watching.
    pub fn watch_escape(&mut self, on: bool) {
        self.0.watch_escape(on)
    }
}

/// Binds push to talk and the stop key. Blocks while the user looks at the
/// portal's bind dialog (Linux): call it off the GUI thread.
pub fn hotkey(on_key: OnKey) -> Result<HotkeyGuard, String> {
    os::hotkeys(on_key).map(HotkeyGuard)
}

/// Blur behind `window`'s glass, the rectangle `glass` (x, y, width, height
/// in the window's logical pixels) with rounded corners.
///
/// # Safety
/// `window` is a live QQuickWindow.
pub unsafe fn enable_blur(window: *mut QObject, glass: [f64; 4], radius: f64, dark: bool) -> BlurKind {
    let platform = crate::desktop::qobject::desktop_platform_name().to_string();
    // SAFETY: the caller passes a live window.
    let (available, applied) = unsafe { os::blur(window, glass, radius, dark) };
    blur_kind(FAMILY, &platform, available, applied)
}

/// The companion floats over other apps here (see `overlay_supported_for`).
pub fn overlay_supported() -> bool {
    let platform = crate::desktop::qobject::desktop_platform_name().to_string();
    overlay_supported_for(&platform, crate::overlay::qobject::overlay_layer_shell())
}

/// What the desktop offers, for `--self-test`.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub platform: String,
    /// The blur the glass would get (where the system takes it).
    pub blur: BlurKind,
    pub companion_floats: bool,
    pub reduce_motion: bool,
}

impl std::fmt::Display for Facts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "desktop {}, blur {}, companion {}, reduce motion {}",
            self.platform,
            self.blur.name(),
            if self.companion_floats {
                "floats"
            } else {
                "in the popover"
            },
            if self.reduce_motion { "on" } else { "off" }
        )
    }
}

/// Asks the desktop without touching a window (needs the Qt application).
pub fn facts() -> Facts {
    let platform = crate::desktop::qobject::desktop_platform_name().to_string();
    let effect = match FAMILY {
        Family::Linux => crate::desktop::qobject::desktop_kwin_blur(),
        _ => true,
    };
    Facts {
        blur: blur_kind(FAMILY, &platform, effect, effect),
        companion_floats: overlay_supported(),
        reduce_motion: reduce_motion(),
        platform,
    }
}

/// The system asks for less motion.
pub fn reduce_motion() -> bool {
    os::reduce_motion()
}

// ------------------------------------------------------------------ going live

static LIVE: AtomicBool = AtomicBool::new(false);

/// The real app (not the self-test or a render): the global keys bind when
/// QML asks. Set by `main` before the UI loads.
pub fn go_live() {
    LIVE.store(true, Ordering::Relaxed);
}

pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_toggles_and_hold_listens() {
        let mut talk = PushToTalk::default();
        // A tap: let go within 300 ms. The hold check then finds nothing.
        let press = talk.press(10.0).expect("a press");
        assert!(talk.down());
        assert_eq!(talk.release(10.2), Some(Talk::Toggle));
        assert!(!talk.down());
        assert_eq!(talk.held(press, 10.3), None, "the tap is over");
        assert!(!talk.listening());

        // A hold: the check 300 ms later starts listening, the release ends it.
        let press = talk.press(20.0).expect("a press");
        assert_eq!(talk.press(20.1), None, "a repeat while held changes nothing");
        assert_eq!(talk.held(press, 20.3), Some(Talk::Listen));
        assert!(talk.listening());
        assert_eq!(talk.held(press, 20.4), None, "listening once");
        assert_eq!(talk.release(21.5), Some(Talk::EndListening));
        assert!(!talk.listening());

        // An old press's check never starts listening for a new press.
        let old = talk.press(30.0).expect("a press");
        assert_eq!(talk.release(30.1), Some(Talk::Toggle));
        let _new = talk.press(30.25).expect("a press");
        assert_eq!(talk.held(old, 30.31), None);

        // A hold whose check came too late (a busy GUI) is neither a tap
        // nor anything heard.
        let mut late = PushToTalk::default();
        late.press(0.0);
        assert_eq!(late.release(0.5), None);
        assert_eq!(late.release(0.6), None, "a release without a press");
    }

    /// Posts and remembers what it got.
    struct Posts(&'static str);

    impl Input for Posts {
        fn name(&self) -> &'static str {
            self.0
        }
        fn post(&mut self, _e: &[PlannedEvent], _m: Mode, _t: Option<TargetBinding>) -> Result<&'static str, String> {
            Ok(self.0)
        }
    }

    #[test]
    fn drive_is_refused_while_locked_and_the_rest_goes_to_the_other_backend() {
        let move_to = [PlannedEvent::MouseMove { x: 1.0, y: 1.0 }];
        let mut locked = ByMode {
            drive: None,
            other: Box::new(Posts("elements")),
        };
        assert_eq!(locked.post(&move_to, Mode::Drive, None), Err(DRIVE_LOCKED.into()));
        assert_eq!(locked.post(&move_to, Mode::Background, None), Ok("elements"));
        assert!(locked.held().is_empty());
        assert_eq!(locked.release_all(), Ok(Vec::new()));
        let mut unlocked = ByMode {
            drive: Some(Box::new(Posts("drive"))),
            other: Box::new(Posts("elements")),
        };
        assert_eq!(unlocked.post(&move_to, Mode::Drive, None), Ok("drive"));
        assert_eq!(unlocked.post(&move_to, Mode::Background, None), Ok("elements"));
    }

    #[test]
    fn a_tap_with_a_pill_up_focuses_the_pill() {
        assert_eq!(tap_action(true), Tap::FocusPill);
        assert_eq!(tap_action(false), Tap::TogglePopover);
    }

    #[test]
    fn blur_kind_falls_back_to_tint() {
        use Family::*;
        assert_eq!(blur_kind(Linux, "wayland", true, true), BlurKind::KWin);
        assert_eq!(blur_kind(Linux, "xcb", true, true), BlurKind::KWin);
        // GNOME, or KWin with its blur effect off.
        assert_eq!(blur_kind(Linux, "wayland", false, true), BlurKind::TintOnly);
        // The request was refused.
        assert_eq!(blur_kind(Linux, "xcb", true, false), BlurKind::TintOnly);
        // Windows 11 22H2 took the backdrop; Windows 10 refuses it.
        assert_eq!(blur_kind(Windows, "windows", true, true), BlurKind::Acrylic);
        assert_eq!(blur_kind(Windows, "windows", true, false), BlurKind::TintOnly);
        // Offscreen (the self-test, renders) never blurs.
        assert_eq!(blur_kind(Linux, "offscreen", true, true), BlurKind::TintOnly);
        assert_eq!(blur_kind(Windows, "offscreen", true, true), BlurKind::TintOnly);
        assert_eq!(blur_kind(Other, "cocoa", true, true), BlurKind::TintOnly);
        assert!(BlurKind::KWin.blurs() && BlurKind::Acrylic.blurs() && !BlurKind::TintOnly.blurs());
        assert_eq!(BlurKind::TintOnly.name(), "TintOnly");
    }

    #[test]
    fn no_layer_shell_moves_the_companion_into_the_popover() {
        assert!(!overlay_supported_for("wayland", false), "GNOME: no layer shell");
        assert!(!overlay_supported_for("wayland-egl", false));
        assert!(overlay_supported_for("wayland", true), "Plasma");
        assert!(overlay_supported_for("xcb", false), "X11 floats without it");
        assert!(overlay_supported_for("windows", false));
        assert_eq!(COMPANION_INSIDE_NOTE, "Floating companion unavailable on this desktop");
    }

    #[test]
    fn a_tray_click_right_after_the_popover_lost_the_focus_closes_it() {
        assert!(toggle_opens(false, None));
        assert!(!toggle_opens(true, None), "open: a toggle closes it");
        assert!(
            !toggle_opens(false, Some(Duration::from_millis(80))),
            "the click that took the focus"
        );
        assert!(toggle_opens(false, Some(Duration::from_millis(900))));
    }

    #[test]
    fn kde_instant_animations_mean_reduce_motion() {
        assert!(kde_reduce_motion(
            "[General]\nfoo=1\n[KDE]\nAnimationDurationFactor=0\n"
        ));
        assert!(!kde_reduce_motion("[KDE]\nAnimationDurationFactor=0.5\n"));
        assert!(!kde_reduce_motion("[Other]\nAnimationDurationFactor=0\n"));
        assert!(!kde_reduce_motion(""));
    }
}
