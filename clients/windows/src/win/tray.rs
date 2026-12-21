//! What the tray app (clients/tray) takes from this crate, ready to share
//! between its assistants. Capture and UI Automation hold COM objects that
//! stay on the thread that made them, so the tray opens a capture on a
//! thread of its own and UI Automation on each assistant's thread; both
//! call [`super::init`] first on that thread.

use freefall_client_core::backend::{Accessibility, Capture, Input};
use freefall_client_core::privacy::{ProcessProbe, TargetBinding};

use super::{ax, capture, input, probe};
use crate::winlist;

/// The full screen (None) or one app's windows (Private and Background),
/// on the calling thread.
pub fn open_capture(target: Option<TargetBinding>) -> Result<Box<dyn Capture>, String> {
    super::init()?;
    Ok(Box::new(capture::WinCapture::new(target)?))
}

/// UI Automation for an assistant, on its thread. `background`: actions that
/// would bring the app to the front are refused.
pub fn accessibility(background: bool) -> Result<Box<dyn Accessibility>, String> {
    super::init()?;
    Ok(Box::new(ax::WinAx::new(background)?))
}

/// The one OS input backend (SendInput in Drive, window messages and UI
/// Automation patterns in Background), shared through the tray's lease.
pub fn input() -> Box<dyn Input + Send> {
    Box::new(input::WinInput::default())
}

pub fn process_probe() -> Box<dyn ProcessProbe> {
    Box::new(probe::WinProbe)
}

/// Apps with a window on screen, for the target picker: each instance with
/// its executable's name, topmost first.
pub fn apps() -> Vec<(TargetBinding, String)> {
    winlist::apps(&probe::windows(), &probe::image_path)
}
