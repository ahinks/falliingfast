//! The tray app's library: the Qt application object (`app`), the popover's
//! QObject (`ui`), and the Rust core under the UI, which touches no Qt:
//! assistants on their own threads, the coordinator that routes requests to
//! them, the input lease and the shared capture. The binary (`main.rs`) loads
//! the QML and runs the app.

pub mod activity;
pub mod app;
pub mod assistant;
pub mod bench;
pub mod brain;
pub mod capture;
pub mod coordinator;
pub mod cue;
// As for `overlay`.
#[allow(clippy::missing_safety_doc)]
pub mod desktop;
pub mod engines;
pub mod launch;
pub mod lease;
pub mod mcp_server;
// cxx-qt's wrappers of the bridge's unsafe functions drop their `# Safety`
// docs (the declarations have them), and the bridge takes no attributes.
#[allow(clippy::missing_safety_doc)]
pub mod overlay;
// Its blur takes a raw window pointer, as the bridges do.
#[allow(clippy::missing_safety_doc)]
pub mod platform;
pub mod platform_flags;
pub mod pointer_auto;
pub mod secrets;
pub mod settings;
pub mod settings_edit;
pub mod takeover;
pub mod tied;
pub mod ui;
pub mod voice;
