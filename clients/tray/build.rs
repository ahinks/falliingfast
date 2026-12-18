use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cxx_qt_build::{CxxQtBuilder, QmlModule};

const QML: &[&str] = &[
    "qml/Main.qml",
    "qml/Render.qml",
    "qml/Theme.qml",
    "qml/Glass.qml",
    "qml/Popover.qml",
    "qml/ModeSwitch.qml",
    "qml/ConsentSheet.qml",
    "qml/TargetPicker.qml",
    "qml/AssistantCard.qml",
    "qml/CardButton.qml",
    "qml/Overlay.qml",
    "qml/Drop.qml",
    "qml/ConfirmPill.qml",
    "qml/SayBubble.qml",
    "qml/Ink.qml",
    "qml/GlassButton.qml",
    "qml/GlassChoice.qml",
    "qml/GlassField.qml",
    "qml/GlassToggle.qml",
    "qml/KeyRow.qml",
    "qml/OtherAis.qml",
    "qml/SettingsWindow.qml",
    "qml/Activity.qml",
    "qml/LocalEngines.qml",
];

/// Fragment shaders in qml/shaders, compiled by `qsb`.
const SHADERS: &[&str] = &["sheen.frag"];

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let shaders = compile_shaders(&out);
    let layer_shell = layer_shell_qt();
    let kwindowsystem = kwindowsystem();
    // CI's Linux build must have both, or the app would quietly lose the
    // floating companion (Wayland) and the blur.
    println!("cargo::rerun-if-env-changed=FREEFALL_REQUIRE_KDE");
    if env::var_os("FREEFALL_REQUIRE_KDE").is_some_and(|v| v == "1") {
        assert!(
            layer_shell.is_some(),
            "FREEFALL_REQUIRE_KDE=1: LayerShellQt (and wayland-client.h) not found"
        );
        assert!(
            kwindowsystem.is_some(),
            "FREEFALL_REQUIRE_KDE=1: KF6 WindowSystem not found"
        );
    }
    let builder = CxxQtBuilder::new_qml_module(QmlModule::new("org.freefall.tray").qml_files(QML))
        .qrc_resources([
            "qml/icons/tray.svg",
            "qml/icons/tray-listening.svg",
            "qml/shadows/liquid.png",
            "qml/shadows/smoked.png",
        ])
        .qrc(shaders)
        .qt_module("Gui")
        .qt_module("Widgets")
        .qt_module("Quick")
        .qt_module("Multimedia")
        .qt_module("TextToSpeech")
        .file("src/app.rs")
        .file("src/ui.rs")
        .file("src/overlay.rs")
        .file("src/desktop.rs")
        .file("src/voice.rs")
        .cpp_file("src/app.cpp")
        .cpp_file("src/overlay.cpp")
        .cpp_file("src/desktop.cpp")
        .cpp_file("src/voice.cpp");
    // SAFETY: only adds include folders and defines for the C++ files.
    let builder = unsafe {
        builder.cc_builder(|cc| {
            if let Some(include) = &layer_shell {
                cc.include(include).define("FREEFALL_LAYER_SHELL", None);
            }
            if let Some(include) = &kwindowsystem {
                cc.include(include).define("FREEFALL_KWINDOWSYSTEM", None);
            }
        })
    };
    builder.build();
    if layer_shell.is_some() {
        println!("cargo::rustc-link-lib=LayerShellQtInterface");
        // To ask the compositor whether it offers the layer shell.
        println!("cargo::rustc-link-lib=wayland-client");
    }
    if kwindowsystem.is_some() {
        // KWindowEffects (blur behind) and xdg-activation tokens.
        println!("cargo::rustc-link-lib=KF6WindowSystem");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // SetWindowDisplayAffinity
        println!("cargo::rustc-link-lib=user32");
    }
}

/// KF6 WindowSystem's include folder (KDE's kwindowsystem), on Linux: KWin's
/// blur behind the glass and activation tokens. Without it the glass is tint
/// only. `KWINDOWSYSTEM_INCLUDE` points elsewhere; empty builds without it.
fn kwindowsystem() -> Option<PathBuf> {
    println!("cargo::rerun-if-env-changed=KWINDOWSYSTEM_INCLUDE");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return None;
    }
    let folders = match env::var("KWINDOWSYSTEM_INCLUDE") {
        Ok(folder) if folder.is_empty() => return None,
        Ok(folder) => vec![PathBuf::from(folder)],
        Err(_) => vec![
            PathBuf::from("/usr/include/KF6/KWindowSystem"),
            PathBuf::from("/usr/local/include/KF6/KWindowSystem"),
        ],
    };
    folders
        .into_iter()
        .find(|folder| folder.join("KWindowEffects").is_file())
}

/// LayerShellQt's include folder (KDE's layer-shell-qt), on Linux, where
/// libwayland-client's header is too. Without
/// it the overlay has no layer on Wayland and the app falls back to showing
/// the drop and pill in the popover (Task 12). `LAYER_SHELL_QT_INCLUDE`
/// points elsewhere; `LAYER_SHELL_QT_INCLUDE=` (empty) builds without it.
fn layer_shell_qt() -> Option<PathBuf> {
    println!("cargo::rerun-if-env-changed=LAYER_SHELL_QT_INCLUDE");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return None;
    }
    let folders = match env::var("LAYER_SHELL_QT_INCLUDE") {
        Ok(folder) if folder.is_empty() => return None,
        Ok(folder) => vec![PathBuf::from(folder)],
        Err(_) => vec![PathBuf::from("/usr/include"), PathBuf::from("/usr/local/include")],
    };
    folders
        .into_iter()
        .find(|folder| folder.join("LayerShellQt/window.h").is_file() && folder.join("wayland-client.h").is_file())
}

/// Compiles the glass's shaders with `qsb` (Qt Shader Tools) for every
/// graphics API Qt Quick may use, and lists them in a resource file next to
/// the QML (`qrc:/qt/qml/org/freefall/tray/qml/shaders/`).
fn compile_shaders(out: &Path) -> PathBuf {
    let qsb = qt_host_bins().join(if cfg!(windows) { "qsb.exe" } else { "qsb" });
    let mut entries = String::new();
    for name in SHADERS {
        let source = Path::new("qml/shaders").join(name);
        println!("cargo::rerun-if-changed={}", source.display());
        let compiled = out.join(format!("{name}.qsb"));
        let status = Command::new(&qsb)
            .args(["--glsl", "100 es,120,150", "--hlsl", "50", "--msl", "12", "-o"])
            .arg(&compiled)
            .arg(&source)
            .status()
            .unwrap_or_else(|e| panic!("{}: {e} (install Qt Shader Tools)", qsb.display()));
        assert!(status.success(), "qsb failed on {}", source.display());
        entries.push_str(&format!("    <file>{name}.qsb</file>\n"));
    }
    let qrc = out.join("shaders.qrc");
    let text = format!(
        "<RCC>\n  <qresource prefix=\"/qt/qml/org/freefall/tray/qml/shaders\">\n{entries}  </qresource>\n</RCC>\n"
    );
    fs::write(&qrc, text).expect("write shaders.qrc");
    qrc
}

/// Qt's host tools folder, from the qmake cxx-qt uses (QMAKE, else qmake6
/// or qmake on PATH).
fn qt_host_bins() -> PathBuf {
    println!("cargo::rerun-if-env-changed=QMAKE");
    let candidates: Vec<String> = match env::var("QMAKE") {
        Ok(qmake) => vec![qmake],
        Err(_) => vec!["qmake6".into(), "qmake".into()],
    };
    for qmake in candidates {
        if let Ok(output) = Command::new(&qmake).args(["-query", "QT_HOST_BINS"]).output()
            && output.status.success()
        {
            return PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        }
    }
    panic!("qmake not found: set QMAKE or put qmake6 on PATH");
}
