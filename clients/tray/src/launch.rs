//! How the app starts its assistants (`ui::install`): the brain, reused or
//! started with the provider's key from the keyring, then the first
//! assistant, with the platform's real capture, accessibility and input, or
//! core's fakes (`--fake`). It runs off the GUI thread (starting a brain
//! blocks).
//!
//! The backends are made once per kind and shared: one capture stream for
//! the full screen and one per bound app (`capture::Captures`), each on a
//! thread of its own and opened only when a task first needs it (Wayland's
//! screen sharing dialog never shows at start; a session starts with Qt's
//! screens) and closed again after a minute without a task; one OS input
//! behind the input lease, recording where Drive leaves the pointer for
//! Wayland's takeover watch. Accessibility and the process probe are each
//! session's own, made on its thread.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use freefall_client_core::ClientConfig;
use freefall_client_core::backend::{Accessibility, Capture};
use freefall_client_core::fakes::{FakeAccessibility, FakeCapture, FakeProbe};
use freefall_client_core::privacy::{CaptureScope, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{DisplayInfo, Mode};
use freefall_client_core::runner::FAKE_TARGET;
use freefall_client_core::safety::ConfirmPolicy;

use crate::assistant::{AssistantHandle, Notify, TookOver, leased_backends};
use crate::brain::{BrainError, BrainSupervisor};
use crate::capture::{self, Captures, KnownDisplays, OpenSource};
use crate::lease::{Lease, shared_input};
use crate::platform::{self, App, NoInput};
use crate::secrets::Secrets;
use crate::settings::{self, Settings};
use crate::takeover::{self, Pointer, Tracked};
use crate::ui::{Launch, Offline, SessionSpec, Spawn, Started};

/// Where the assistants' capture, accessibility and input come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backends {
    /// The desktop's own (freefall-linux, freefall-windows).
    Real,
    /// Core's fakes: a fixture frame, no input, one pretend app.
    Fake,
}

/// `session.create`'s client name.
pub fn client_name() -> String {
    format!("freefall-tray/{}", env!("CARGO_PKG_VERSION"))
}

/// The platform the brain plans for, always sent.
pub const PLATFORM: &str = if cfg!(windows) { "windows" } else { "linux" };

/// The session an assistant opens for `spec`.
pub fn client_config(spec: &SessionSpec, drive_consent: bool) -> ClientConfig {
    let mut cfg = ClientConfig::new(&client_name());
    cfg.platform = Some(PLATFORM.into());
    cfg.confirm = ConfirmPolicy::Ask;
    cfg.mode = spec.mode;
    cfg.drive_consent = drive_consent;
    // The input lease hands input to one assistant at a time: to the rest of
    // the computer they are one agent (for a brain this app started).
    cfg.shared_acting = true;
    if let Some(target) = &spec.target {
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: target.binding,
            name: target.name.clone(),
        };
    }
    cfg
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many fake captures opened, process-wide (tests: connecting opens
/// none, a task opens one).
static FAKE_OPENS: AtomicUsize = AtomicUsize::new(0);

pub fn fake_capture_opens() -> usize {
    FAKE_OPENS.load(Ordering::SeqCst)
}

fn open_source(backends: Backends, app: Option<TargetBinding>, name: Option<String>) -> OpenSource {
    match backends {
        Backends::Real => Box::new(move || platform::open_capture(app, name.as_deref())),
        Backends::Fake => Box::new(move || {
            FAKE_OPENS.fetch_add(1, Ordering::SeqCst);
            let mut capture = FakeCapture::new();
            if let Some(owner) = app {
                // A Private session sees this app's window, as on a real desktop.
                capture.owner = Some(owner);
                capture.windows.push(WindowInfo {
                    owner,
                    rect: [100.0, 100.0, 800.0, 500.0],
                    on_screen: true,
                });
            }
            Ok(Box::new(capture) as Box<dyn Capture>)
        }),
    }
}

fn own(
    backends: Backends,
    app: Option<TargetBinding>,
    background: bool,
) -> (Box<dyn Accessibility>, Box<dyn ProcessProbe>) {
    match backends {
        Backends::Real => platform::own(app, background),
        Backends::Fake => {
            let probe = FakeProbe::default();
            probe.alive.borrow_mut().insert(FAKE_TARGET.pid, FAKE_TARGET.start_time);
            (Box::new(FakeAccessibility::default()), Box::new(probe))
        }
    }
}

fn apps(backends: Backends) -> Result<Vec<App>, String> {
    match backends {
        Backends::Real => platform::apps(),
        Backends::Fake => Ok(vec![App {
            binding: FAKE_TARGET,
            name: "Fake app".into(),
        }]),
    }
}

/// The app's start, for `ui::install`: Settings from their file, keys from
/// the OS keyring.
pub fn launch(backends: Backends) -> Launch {
    Box::new(move |notify, screens| {
        let settings = match settings::settings_path() {
            Some(path) => Settings::load(&path).map_err(|e| Offline {
                message: format!("Settings could not be read: {e}"),
                opens_settings: true,
                missing_key: false,
            })?,
            None => Settings::default(),
        };
        start(backends, BrainSupervisor::new(Secrets::os()), settings, notify, screens)
    })
}

/// As `launch`, with this brain supervisor and these Settings (tests).
pub fn launch_with(backends: Backends, brain: BrainSupervisor, settings: Settings) -> Launch {
    Box::new(move |notify, screens| start(backends, brain, settings, notify, screens))
}

/// Why the brain is not up, for the popover and Settings.
fn offline(e: BrainError) -> Offline {
    Offline {
        message: e.to_string(),
        opens_settings: e.opens_settings(),
        missing_key: matches!(e, BrainError::MissingKey(_)),
    }
}

fn start(
    backends: Backends,
    mut brain: BrainSupervisor,
    settings: Settings,
    notify: Notify,
    screens: Vec<DisplayInfo>,
) -> Result<Started, Offline> {
    let url = brain.ensure(&settings).map_err(offline)?;
    let lease = Arc::new(Mutex::new(Lease::new()));
    // Where Drive leaves the pointer, for Wayland's takeover watch.
    let pointer = Pointer::shared();
    let input = shared_input(Box::new(Tracked::new(
        match backends {
            Backends::Real => platform::input(),
            Backends::Fake => Box::new(NoInput),
        },
        pointer.clone(),
    )));
    // Qt's screens until a task opens a capture, there before the first
    // session starts (the model keeps them current).
    let displays: KnownDisplays = Arc::new(Mutex::new(screens));
    let known = displays.clone();
    let mut captures = Captures::new(Box::new(move |app, name| {
        Ok(capture::on_own_thread(
            open_source(backends, app, name.map(str::to_string)),
            known.clone(),
        ))
    }));
    let consent = Arc::new(Mutex::new(settings.drive_consent));
    let (spawn_lease, spawn_consent) = (lease.clone(), consent.clone());
    let spawn: Spawn = Box::new(move |id, spec| {
        let app = spec.target.as_ref().map(|t| t.binding);
        if spec.mode == Mode::Drive && backends == Backends::Real {
            platform::drive_picked();
        }
        let stream = captures.get_named(app, spec.target.as_ref().map(|t| t.name.as_str()))?;
        let cfg = client_config(spec, *lock(&spawn_consent));
        let background = spec.mode == Mode::Background;
        let made = leased_backends(id, stream.clone(), input.clone(), spawn_lease.clone(), move || {
            own(backends, app, background)
        });
        let (watched, holder) = (pointer.clone(), spawn_lease.clone());
        let took_over: TookOver = Arc::new(move || takeover::holder_took_over(&watched, &holder, id));
        let handle = AssistantHandle::spawn_notifying(id, cfg, url.clone(), made, notify.clone(), took_over);
        Ok((handle, stream))
    });
    let assistants = crate::ui::Assistants::new(Mode::DryRun, lease, spawn).map_err(|message| Offline {
        message,
        opens_settings: false,
        missing_key: false,
    })?;
    let brain = Arc::new(Mutex::new(brain));
    Ok(Started {
        assistants,
        settings_changed: Box::new(move |settings: Settings| {
            *lock(&consent) = settings.drive_consent;
        }),
        brain_changed: Box::new(move |settings: Settings| {
            let brain = brain.clone();
            // Restarts the brain the app started when its model, a key or
            // the pointer changed (a brain someone else started is left
            // alone); the assistants reconnect by themselves. The UI calls
            // this only while no assistant has a task.
            thread::spawn(move || {
                if let Err(e) = lock(&brain).ensure(&settings) {
                    eprintln!("freefall-tray: the brain: {e}");
                }
            });
        }),
        apps: Box::new(move || apps(backends)),
        displays,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Target;

    #[test]
    fn a_private_demo_session_sees_the_chosen_apps_window() {
        let mut open = open_source(Backends::Fake, Some(FAKE_TARGET), None);
        let owners: Vec<_> = open().expect("opens").windows().iter().map(|w| w.owner).collect();
        assert_eq!(owners, [FAKE_TARGET]);
        let mut open = open_source(Backends::Fake, None, None);
        assert!(
            open().expect("opens").windows().is_empty(),
            "the whole screen otherwise"
        );
    }

    #[test]
    fn a_missing_key_is_flagged_by_its_kind_not_by_its_words() {
        let missing = offline(BrainError::MissingKey("OpenRouter".into()));
        assert!(missing.missing_key && missing.opens_settings);
        // Words that look the same are not a missing key.
        let other = offline(BrainError::DidNotStart(
            "Add your OpenRouter key in Settings to start Falling Fast.".into(),
        ));
        assert!(!other.missing_key);
    }

    #[test]
    fn sessions_name_the_tray_and_its_platform_and_ask_before_risky_steps() {
        let spec = SessionSpec {
            mode: Mode::Background,
            target: Some(Target {
                binding: TargetBinding { pid: 7, start_time: 9 },
                name: "gedit".into(),
            }),
        };
        let cfg = client_config(&spec, false);
        assert_eq!(cfg.client_name, format!("freefall-tray/{}", env!("CARGO_PKG_VERSION")));
        assert_eq!(cfg.platform.as_deref(), Some(PLATFORM));
        assert_eq!(cfg.confirm, ConfirmPolicy::Ask);
        assert_eq!(cfg.mode, Mode::Background);
        assert!(!cfg.drive_consent);
        assert!(cfg.shared_acting, "the assistants share the input lease");
        assert_eq!(cfg.owner_token, None, "read for each connection, never kept here");
        assert_eq!(cfg.scope.binding(), Some(TargetBinding { pid: 7, start_time: 9 }));

        let full = client_config(
            &SessionSpec {
                mode: Mode::Drive,
                target: None,
            },
            true,
        );
        assert_eq!(full.scope, CaptureScope::FullScreen { display: 1 });
        assert!(full.drive_consent);
    }
}
