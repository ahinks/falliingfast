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
    "qml/TargetPicker.qml",
    "qml/AssistantCard.qml",
    "qml/CardButton.qml",
];

/// Fragment shaders in qml/shaders, compiled by `qsb`.
const SHADERS: &[&str] = &["sheen.frag"];

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let shaders = compile_shaders(&out);
    CxxQtBuilder::new_qml_module(QmlModule::new("org.freefall.tray").qml_files(QML))
        .qrc_resources(["qml/icons/tray.svg", "qml/shadows/liquid.png", "qml/shadows/smoked.png"])
        .qrc(shaders)
        .qt_module("Gui")
        .qt_module("Widgets")
        .qt_module("Quick")
        .file("src/app.rs")
        .file("src/ui.rs")
        .cpp_file("src/app.cpp")
        .build();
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
