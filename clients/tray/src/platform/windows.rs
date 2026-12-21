//! Windows: Acrylic behind the glass (Windows 11 22H2 and later), the
//! global keys (RegisterHotKey, and a keyboard hook only while push to talk
//! is held or Esc twice is watched), "Show animations", and
//! freefall-windows' capture, UI Automation and input.

use std::sync::mpsc::channel;
use std::thread;

use freefall_client_core::backend::{Accessibility, Capture, Input};
use freefall_client_core::privacy::{ProcessProbe, TargetBinding};
use freefall_windows::hotkey::HotkeyEvent;
use freefall_windows::win::{glass, hotkey, tray};

use super::{App, ByMode, Key, OnKey};
use crate::desktop::qobject;
use crate::platform_flags;

pub struct Hotkeys(hotkey::Hotkeys);

impl Hotkeys {
    pub fn watch_escape(&mut self, on: bool) {
        self.0.watch_escape(on);
    }
}

fn to_key(event: HotkeyEvent) -> Key {
    match event {
        HotkeyEvent::TalkDown => Key::TalkDown { activation_token: None },
        HotkeyEvent::TalkUp => Key::TalkUp,
        HotkeyEvent::Stop => Key::Stop,
    }
}

pub fn hotkeys(on_key: OnKey) -> Result<Hotkeys, String> {
    let (tx, rx) = channel::<HotkeyEvent>();
    let keys = hotkey::Hotkeys::start(tx)?;
    thread::Builder::new()
        .name("freefall-keys".into())
        .spawn(move || {
            for event in rx {
                on_key(to_key(event));
            }
        })
        .map_err(|e| format!("key thread: {e}"))?;
    Ok(Hotkeys(keys))
}

/// (DWM offers a backdrop here, the window took it). The glass rectangle is
/// in logical pixels; DWM wants physical ones.
///
/// # Safety
/// `window` is a live QWindow.
pub unsafe fn blur(window: *mut qobject::QObject, glass: [f64; 4], radius: f64, dark: bool) -> (bool, bool) {
    // SAFETY: the caller passes a live window.
    let (handle, ratio) = unsafe {
        (
            qobject::desktop_window_handle(window),
            qobject::desktop_pixel_ratio(window),
        )
    };
    if handle == 0 {
        return (true, false);
    }
    let px = |v: f64| (v * ratio).round() as i32;
    let [x, y, w, h] = glass;
    let applied = glass::acrylic(handle as isize, dark, [px(x), px(y), px(w), px(h)], px(radius));
    (true, applied)
}

pub fn reduce_motion() -> bool {
    glass::reduce_motion()
}

/// On the calling thread (the tray runs it on the capture's own thread).
pub fn open_capture(target: Option<TargetBinding>) -> Result<Box<dyn Capture>, String> {
    tray::open_capture(target)
}

/// UI Automation reads only the bound app; a full-screen session reads none.
pub fn accessibility(target: Option<TargetBinding>, background: bool) -> Result<Box<dyn Accessibility>, String> {
    match target {
        Some(_) => tray::accessibility(background),
        None => Err("no target app".into()),
    }
}

pub fn process_probe() -> Box<dyn ProcessProbe> {
    tray::process_probe()
}

/// Background's window messages and patterns always; SendInput for Drive
/// only while Drive is unlocked on Windows.
pub fn input() -> Box<dyn Input + Send> {
    let drive = platform_flags::drive_enabled_here().then(tray::input);
    Box::new(ByMode {
        drive,
        other: tray::input(),
    })
}

pub fn apps() -> Result<Vec<App>, String> {
    Ok(tray::apps()
        .into_iter()
        .map(|(binding, name)| App { binding, name })
        .collect())
}
