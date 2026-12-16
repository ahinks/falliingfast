//! The built binary starts, loads its QML and quits (no display needed).

use std::process::Command;

// The build script links cxx-qt's initializers into every target of this
// package, tests included; these two crates hold the symbols they call.
use cxx_qt as _;
use cxx_qt_lib as _;

fn tray() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_freefall-tray"));
    cmd.env("QT_QPA_PLATFORM", "offscreen");
    cmd
}

#[test]
fn self_test_loads_the_ui() {
    let out = tray().arg("--self-test").output().expect("run freefall-tray");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "exit {:?}\nstdout: {stdout}\nstderr: {stderr}",
        out.status
    );
    assert_eq!(stdout.trim(), "ok", "stderr: {stderr}");
}

#[test]
fn version_prints_the_crate_version() {
    let out = tray().arg("--version").output().expect("run freefall-tray");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("freefall-tray {}", env!("CARGO_PKG_VERSION"))
    );
}
