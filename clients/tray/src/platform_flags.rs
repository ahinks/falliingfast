//! Drive (Freefall moves the pointer and types) stays locked on each platform
//! until its real-desktop checks pass there. Flip one only with that evidence.

pub const DRIVE_ENABLED_WINDOWS: bool = false;
pub const DRIVE_ENABLED_WAYLAND: bool = false;
pub const DRIVE_ENABLED_X11: bool = false;

