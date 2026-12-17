//! Drive (Freefall moves the pointer and types) stays locked on each platform
//! until its real-desktop checks pass there. Flip one only with that evidence.

pub const DRIVE_ENABLED_WINDOWS: bool = false;
pub const DRIVE_ENABLED_WAYLAND: bool = false;
pub const DRIVE_ENABLED_X11: bool = false;

/// Drive's flag for the desktop this runs on: Windows, or a Wayland or X11
/// session on Linux (Wayland when `WAYLAND_DISPLAY` is set).
pub fn drive_enabled_here() -> bool {
    if cfg!(windows) {
        DRIVE_ENABLED_WINDOWS
    } else if cfg!(target_os = "linux") {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
        if wayland {
            DRIVE_ENABLED_WAYLAND
        } else {
            DRIVE_ENABLED_X11
        }
    } else {
        false
    }
}
