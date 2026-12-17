//! Linux: KWin's blur (KWindowEffects), the global keys through the
//! GlobalShortcuts portal (X11 key grabs where it is missing), Esc twice on
//! X11 from XInput2 while an assistant acts, KDE's animation speed, and
//! freefall-linux's capture, accessibility and input.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread;

use freefall_client_core::backend::{Accessibility, Capture, Input};
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::{ProcessProbe, TargetBinding};
use freefall_client_core::protocol::Mode;
use freefall_client_core::safety::{KillSwitch, UserEventKind};
use freefall_linux::display::DisplayServer;
use freefall_linux::monitor::{Shortcut, ShortcutEvent, Signal};
use freefall_linux::{portal_dbus, tray, x11};

use super::{App, Key, OnKey};
use crate::desktop::qobject;
use crate::platform_flags;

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

/// The full screen (None) or one app; may wait for the portal's picker.
pub fn open_capture(target: Option<TargetBinding>) -> Result<Box<dyn Capture>, String> {
    tray::open_capture(target)
}

pub fn accessibility(target: Option<TargetBinding>) -> Result<Box<dyn Accessibility>, String> {
    tray::accessibility(target)
}

pub fn process_probe() -> Box<dyn ProcessProbe> {
    tray::process_probe()
}

/// Background acts on elements; Drive posts through XTest on X11, only
/// while Drive is unlocked for this desktop.
pub fn input() -> Box<dyn Input + Send> {
    let drive = if platform_flags::drive_enabled_here() {
        tray::drive_input()
            .map_err(|e| eprintln!("freefall-tray: no Drive input: {e}"))
            .ok()
    } else {
        None
    };
    Box::new(ByMode {
        drive,
        elements: tray::elements_only(),
    })
}

/// Drive's backend for Drive, the elements-only one for the rest.
struct ByMode {
    drive: Option<Box<dyn Input + Send>>,
    elements: Box<dyn Input + Send>,
}

impl Input for ByMode {
    fn name(&self) -> &'static str {
        self.drive.as_ref().map_or_else(|| self.elements.name(), |d| d.name())
    }
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match (mode, &mut self.drive) {
            (Mode::Drive, Some(drive)) => drive.post(events, mode, target),
            (Mode::Drive, None) => Err("bad_command: Drive is locked on this desktop".into()),
            _ => self.elements.post(events, mode, target),
        }
    }
    fn held(&self) -> Vec<String> {
        self.drive.as_ref().map(|d| d.held()).unwrap_or_default()
    }
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.drive.as_mut().map_or(Ok(Vec::new()), |d| d.release_all())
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
    use super::*;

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

    #[test]
    fn drive_is_refused_while_locked_and_the_rest_acts_on_elements() {
        let mut input = ByMode {
            drive: None,
            elements: tray::elements_only(),
        };
        let move_to = [PlannedEvent::MouseMove { x: 1.0, y: 1.0 }];
        assert_eq!(
            input.post(&move_to, Mode::Drive, None),
            Err("bad_command: Drive is locked on this desktop".into())
        );
        assert!(
            input.post(&move_to, Mode::Background, None).is_err(),
            "never the pointer"
        );
        assert!(input.held().is_empty());
        assert_eq!(input.release_all(), Ok(Vec::new()));
    }
}
