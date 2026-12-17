//! Freefall tray app: a tray icon and a glass popover (QML), Rust underneath.
//!
//! `--self-test` loads the UI offscreen, prints `ok` and exits; `--version`
//! prints the version; `--render <popover|overlay> <light|dark>
//! <background.png> <out.png> [peak] [blur]` renders the popover, or the
//! overlay's drops, pill, bubbles and ink, offscreen in one look, with
//! the sheen at its peak everywhere and the floor for a blurred desktop when
//! asked (for `scripts/contrast.py`). Anything else runs the app until Quit.

use freefall_tray::app;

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
    let args: Vec<String> = env::args().skip(1).collect();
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
        _ => (false, None),
    };
    if (self_test || render.is_some()) && env::var_os("QT_QPA_PLATFORM").is_none() {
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
    if self_test {
        println!("ok");
        return ExitCode::SUCCESS;
    }
    match app_ref.exec() {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn render_args(args: &[String]) -> Result<Render, String> {
    const USAGE: &str = "usage: --render <popover|overlay> <light|dark> <background.png> <out.png> [peak] [blur]";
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
