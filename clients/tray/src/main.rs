//! Freefall tray app: a tray icon and a glass popover (QML), Rust underneath.
//!
//! `--self-test` loads the UI offscreen, prints `ok` and exits; `--version`
//! prints the version. Anything else runs the app until Quit.

mod app;
#[allow(dead_code, reason = "the popover and assistants wire it up in later tasks")]
mod coordinator;
#[allow(dead_code, reason = "the coordinator is not wired up yet")]
mod cue;
#[allow(dead_code, reason = "the assistants use it once they run on threads")]
mod lease;
#[allow(dead_code, reason = "Drive reads these once it lands")]
mod platform_flags;

use std::env;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cxx_qt_lib::{QQmlApplicationEngine, QString, QUrl};

const MAIN_QML: &str = "qrc:/qt/qml/org/freefall/tray/qml/Main.qml";

fn main() -> ExitCode {
    let self_test = match env::args().nth(1).as_deref() {
        Some("--version") => {
            println!("freefall-tray {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--self-test") => true,
        _ => false,
    };
    if self_test && env::var_os("QT_QPA_PLATFORM").is_none() {
        // SAFETY: no other thread exists yet; Qt reads this when the app is created.
        unsafe { env::set_var("QT_QPA_PLATFORM", "offscreen") };
    }

    let mut app = app::new_application();
    let mut engine = QQmlApplicationEngine::new();
    let (Some(mut app_ref), Some(mut engine_ref)) = (app.as_mut(), engine.as_mut()) else {
        eprintln!("freefall-tray: Qt did not start");
        return ExitCode::FAILURE;
    };
    app_ref.as_mut().set_application_name(&QString::from("Freefall"));
    app_ref
        .as_mut()
        .set_application_version(&QString::from(env!("CARGO_PKG_VERSION")));

    // Loading a local file is synchronous: the signal has fired when load returns.
    let loaded = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&loaded);
    let _created = QQmlApplicationEngine::on_object_created(engine_ref.as_mut(), move |_, object, _| {
        seen.store(!object.is_null(), Ordering::Relaxed)
    });
    engine_ref.as_mut().load(&QUrl::from(MAIN_QML));

    if !loaded.load(Ordering::Relaxed) {
        eprintln!("freefall-tray: the UI did not load ({MAIN_QML})");
        return ExitCode::FAILURE;
    }
    if self_test {
        println!("ok");
        return ExitCode::SUCCESS;
    }
    match app_ref.exec() {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
