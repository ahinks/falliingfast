//! Both looks keep every text run readable: `scripts/contrast.py` renders the
//! popover offscreen with this binary over a busy and a plain background and
//! checks each run against what is behind it (WCAG AA, 4.5:1), with the
//! strong floor over the sharp backgrounds and, for blur behind the glass,
//! the lighter floor over the blurred ones. The glass's shadow pictures and
//! the blurred backgrounds must match what their scripts draw.

use std::path::Path;
use std::process::Command;

/// Runs a script in `scripts/` with the tests' Python; panics with its
/// output when it fails.
fn script(name: &str, args: &[&str]) {
    let python = std::env::var("FREEFALL_PYTHON").unwrap_or_else(|_| "python3".into());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts").join(name);
    let out = Command::new(&python)
        .arg("-B")
        .arg(&script)
        .args(args)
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
fn text_over_the_glass_passes_aa_in_both_looks() {
    script("contrast.py", &["--bin", env!("CARGO_BIN_EXE_freefall-tray")]);
}

#[test]
fn text_over_the_clearer_glass_passes_aa_with_blur_behind() {
    script("contrast.py", &["--bin", env!("CARGO_BIN_EXE_freefall-tray"), "--blur"]);
}

#[test]
fn the_shadow_pictures_match_the_theme() {
    script("shadows.py", &["--check"]);
}

#[test]
fn the_blurred_backgrounds_match_their_blur() {
    script("blur.py", &["--check"]);
}
