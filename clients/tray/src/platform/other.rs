//! Other systems build (for `cargo check`) but have no desktop backends.

use freefall_client_core::backend::{Accessibility, Capture, Input};
use freefall_client_core::privacy::{ProcessProbe, TargetBinding};

use super::{App, OnKey};
use crate::desktop::qobject;

const NONE: &str = "Falling Fast's tray app runs on Linux and Windows";

pub struct Hotkeys;

impl Hotkeys {
    pub fn watch_escape(&mut self, _on: bool) {}
}

pub fn hotkeys(_on_key: OnKey) -> Result<Hotkeys, String> {
    Err(NONE.into())
}

/// # Safety
/// Nothing is done with `window`.
pub unsafe fn blur(_window: *mut qobject::QObject, _glass: [f64; 4], _radius: f64, _dark: bool) -> (bool, bool) {
    (false, false)
}

pub fn reduce_motion() -> bool {
    false
}

pub fn open_capture(_target: Option<TargetBinding>) -> Result<Box<dyn Capture>, String> {
    Err(NONE.into())
}

pub fn accessibility(_target: Option<TargetBinding>, _background: bool) -> Result<Box<dyn Accessibility>, String> {
    Err(NONE.into())
}

pub fn process_probe() -> Box<dyn ProcessProbe> {
    Box::new(freefall_client_core::fakes::FakeProbe::default())
}

pub fn input() -> Box<dyn Input + Send> {
    Box::new(super::NoInput)
}

pub fn apps() -> Result<Vec<App>, String> {
    Err(NONE.into())
}
