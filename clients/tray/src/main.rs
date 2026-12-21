//! Freefall tray app: a tray icon and a glass popover (QML), Rust underneath.
//!
//! With no arguments it runs the app until Quit: the brain (reused or
//! started), the assistants with the desktop's own capture, accessibility
//! and input, and the global keys. `--fake` runs it with core's fake
//! backends instead (a fixture frame, no input); `--fake --bench` also
//! takes commands on stdin and writes what happens on stdout, for
//! `scripts/bench.py` (bench.rs).
//!
//! `--self-test` loads the UI offscreen (no brain, no global keys), checks
//! the desktop's answers, prints `ok` and exits; `--version`
//! prints the version; `--render <popover|activity|settings|overlay> <light|dark>
//! <background.png> <out.png> [peak] [blur]` renders the popover, the Settings window or the
//! overlay's drops, pill, bubbles and ink, offscreen in one look, with
//! the sheen at its peak everywhere and the floor for a blurred desktop when
//! asked (for `scripts/contrast.py`).

// No console window behind the installed app; output still reaches a pipe or file.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use freefall_tray::launch::{self, Backends};
use freefall_tray::{app, bench, platform, ui};

use std::env;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cxx_qt_lib::{QMap, QMapPair_QString_QVariant, QQmlApplicationEngine, QString, QUrl, QVariant};

const MAIN_QML: &str = "qrc:/qt/qml/org/freefall/tray/qml/Main.qml";
const RENDER_QML: &str = "qrc:/qt/qml/org/freefall/tray/qml/Render.qml";

/// What `--render` draws.
struct Render {
    component: &'static str,
    look: &'static str,
    background: String,
    out: String,
    sheen_peak: bool,
    blur_behind: bool,
}

fn main() -> ExitCode {
    // Before any child: on Windows the app joins its own kill-on-close job.
    freefall_tray::tied::tie_this_process();
    let argv: Vec<String> = env::args().collect();
    let args: Vec<String> = argv.iter().skip(1).cloned().collect();
    let (self_test, render) = match args.first().map(String::as_str) {
        Some("--version") => {
            println!("freefall-tray {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--self-test") => (true, None),
        Some("--render") => match render_args(&args[1..]) {
            Ok(render) => (false, Some(render)),
            Err(usage) => {
                eprintln!("freefall-tray: {usage}");
                return ExitCode::FAILURE;
            }
        },
        Some("--fake") => {
            match &args[1..] {
                [] => {}
                [flag] if flag == "--bench" => bench::start(),
                _ => {
                    eprintln!("freefall-tray: usage: --fake [--bench]");
                    return ExitCode::FAILURE;
                }
            }
            ui::install(launch::launch(Backends::Fake));
            platform::go_live();
            (false, None)
        }
        // The benchmark never acts on the real desktop.
        Some("--bench") => {
            eprintln!("freefall-tray: --bench runs only with --fake (freefall-tray --fake --bench)");
            return ExitCode::FAILURE;
        }
        // No arguments, or Qt's own (such as -platform or --platform):
        // QApplication takes those it knows.
        _ => {
            ui::install(launch::launch(Backends::Real));
            // A missing key opens Settings; once it is saved the app starts.
            ui::install_retry(|| launch::launch(Backends::Real));
            platform::go_live();
            (false, None)
        }
    };
    if (self_test || render.is_some()) && env::var_os("QT_QPA_PLATFORM").is_none() {
        // SAFETY: no other thread exists yet; Qt reads this when the app is created.
        unsafe { env::set_var("QT_QPA_PLATFORM", "offscreen") };
    }

    let mut app = app::new_application(&argv);
    let mut engine = QQmlApplicationEngine::new();
    let (Some(mut app_ref), Some(mut engine_ref)) = (app.as_mut(), engine.as_mut()) else {
        eprintln!("freefall-tray: Qt did not start");
        return ExitCode::FAILURE;
    };
    app_ref.as_mut().set_application_name(&QString::from("Falling Fast"));
    app_ref
        .as_mut()
        .set_application_version(&QString::from(env!("CARGO_PKG_VERSION")));

    let url = match &render {
        Some(render) => {
            let mut properties = QMap::<QMapPair_QString_QVariant>::default();
            let background = QUrl::from_local_file(&QString::from(render.background.as_str()));
            for (name, value) in [
                ("component", QString::from(render.component)),
                ("look", QString::from(render.look)),
                ("background", background.to_qstring()),
                ("out", QString::from(render.out.as_str())),
            ] {
                properties.insert(QString::from(name), QVariant::from(&value));
            }
            properties.insert(QString::from("sheenPeak"), QVariant::from(&render.sheen_peak));
            properties.insert(QString::from("blurBehind"), QVariant::from(&render.blur_behind));
            engine_ref.as_mut().set_initial_properties(&properties);
            RENDER_QML
        }
        None => MAIN_QML,
    };

    // Loading a local file is synchronous: the signal has fired when load returns.
    let loaded = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&loaded);
    let _created = QQmlApplicationEngine::on_object_created(engine_ref.as_mut(), move |_, object, _| {
        seen.store(!object.is_null(), Ordering::Relaxed)
    });
    engine_ref.as_mut().load(&QUrl::from(url));

    if !loaded.load(Ordering::Relaxed) {
        eprintln!("freefall-tray: the UI did not load ({url})");
        return ExitCode::FAILURE;
    }
    bench::emit("ui-loaded", serde_json::Value::Null);
    if self_test {
        // The desktop's answers, as the app would get them here.
        let facts = platform::facts();
        eprintln!("freefall-tray: {facts}");
        if facts.platform == "offscreen" && (facts.blur != platform::BlurKind::TintOnly || !facts.companion_floats) {
            eprintln!("freefall-tray: offscreen there is no blur and the companion floats");
            return ExitCode::FAILURE;
        }
        println!("ok");
        return ExitCode::SUCCESS;
    }
    match app_ref.exec() {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn render_args(args: &[String]) -> Result<Render, String> {
    const USAGE: &str =
        "usage: --render <popover|activity|settings|overlay> <light|dark> <background.png> <out.png> [peak] [blur]";
    let [component, look, background, out, options @ ..] = args else {
        return Err(USAGE.into());
    };
    if options.iter().any(|o| o != "peak" && o != "blur") {
        return Err(USAGE.into());
    }
    let sheen_peak = options.iter().any(|o| o == "peak");
    let blur_behind = options.iter().any(|o| o == "blur");
    let component = match component.as_str() {
        "popover" => "popover",
        "activity" => "activity",
        "settings" => "settings",
        "overlay" => "overlay",
        _ => return Err(USAGE.into()),
    };
    let look = match look.as_str() {
        "light" => "LiquidGlass",
        "dark" => "SmokedGlass",
        _ => return Err(USAGE.into()),
    };
    let absolute = |p: &str| {
        std::path::absolute(Path::new(p))
            .map(|p| p.display().to_string())
            .map_err(|e| format!("{p}: {e}"))
    };
    Ok(Render {
        component,
        look,
        background: absolute(background)?,
        out: absolute(out)?,
        sheen_peak,
        blur_behind,
    })
}
