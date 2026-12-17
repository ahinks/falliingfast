//! Both looks keep every text run readable: `scripts/contrast.py` renders the
//! popover offscreen with this binary over a busy and a plain background and
//! checks each run against what is behind it (WCAG AA, 4.5:1). The glass's
//! shadow pictures must match the theme they were drawn for.

use std::path::Path;
use std::process::Command;

#[test]
fn text_over_the_glass_passes_aa_in_both_looks() {
    let python = std::env::var("FREEFALL_PYTHON").unwrap_or_else(|_| "python3".into());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/contrast.py");
    let out = Command::new(&python)
        .arg(&script)
        .args(["--bin", env!("CARGO_BIN_EXE_freefall-tray")])
        .output()
        .unwrap_or_else(|e| panic!("{python} {}: {e}", script.display()));
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{report}");
}

#[test]
fn the_shadow_pictures_match_the_theme() {
    let python = std::env::var("FREEFALL_PYTHON").unwrap_or_else(|_| "python3".into());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/shadows.py");
    let out = Command::new(&python)
        .arg(&script)
        .arg("--check")
        .output()
        .unwrap_or_else(|e| panic!("{python} {}: {e}", script.display()));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
}
