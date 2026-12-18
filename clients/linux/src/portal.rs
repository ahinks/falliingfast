//! xdg-desktop-portal rules for Wayland, pure so they are tested on any OS.
//! The D-Bus calls are in `portal_dbus` (Linux only).
//!
//! - ScreenCast: full screen is a monitor source; Private mode a window
//!   source, so the compositor streams that one window and nothing else.
//!   The user picks the source in the compositor's dialog.
//! - RemoteDesktop (drive mode): keyboard and pointer, in the same session
//!   as the screencast so absolute pointer positions map to the stream.
//! - GlobalShortcuts: the stop shortcut (see `monitor`).

use freefall_client_core::privacy::{TargetBinding, WindowInfo};

pub const DESTINATION: &str = "org.freedesktop.portal.Desktop";
pub const OBJECT: &str = "/org/freedesktop/portal/desktop";

/// ScreenCast source types.
pub const SOURCE_MONITOR: u32 = 1;
pub const SOURCE_WINDOW: u32 = 2;
/// RemoteDesktop device types.
pub const DEVICE_KEYBOARD: u32 = 1;
pub const DEVICE_POINTER: u32 = 2;
/// ScreenCast cursor mode: drawn into the frames (so the model sees it).
pub const CURSOR_EMBEDDED: u32 = 2;
/// ScreenCast cursor mode: not drawn; its position comes with each buffer
/// as metadata. Drive on Wayland watches it: the user moving the pointer away
/// from where Drive put it is the only takeover Wayland lets an app see.
pub const CURSOR_METADATA: u32 = 4;
/// ScreenCast and RemoteDesktop persist mode: the choice in the dialog is
/// kept until the user revokes it, and the session hands back a restore
/// token that reopens it without the dialog.
pub const PERSIST_UNTIL_REVOKED: u32 = 2;

/// What a portal session asks for.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ask {
    /// A window source (Private mode) instead of a monitor.
    pub private: bool,
    /// RemoteDesktop (Drive) in the same session as the screencast.
    pub remote: bool,
    /// The cursor as metadata (takeover) instead of drawn into the frames.
    pub cursor_metadata: bool,
    /// Keep the choice and hand back a restore token.
    pub persist: bool,
    /// The token the last session of this kind handed back: the portal
    /// reopens that choice without a dialog.
    pub restore_token: Option<String>,
}

impl Ask {
    /// The CLI's session: the cursor drawn into the frames, nothing kept.
    pub fn new(private: bool, remote: bool) -> Ask {
        Ask {
            private,
            remote,
            ..Ask::default()
        }
    }
}

/// An option value in a portal call (the D-Bus side turns it into a variant).
#[derive(Debug, Clone, PartialEq)]
pub enum Opt {
    U32(u32),
    Bool(bool),
    Str(String),
}

/// Persistence goes where the portal reads it: RemoteDesktop's
/// SelectDevices for a remote desktop session, ScreenCast's SelectSources
/// otherwise (a remote session ignores it there).
fn persistence(ask: &Ask) -> Vec<(&'static str, Opt)> {
    if !ask.persist {
        return Vec::new();
    }
    let mut o = vec![("persist_mode", Opt::U32(PERSIST_UNTIL_REVOKED))];
    if let Some(token) = &ask.restore_token {
        o.push(("restore_token", Opt::Str(token.clone())));
    }
    o
}

/// RemoteDesktop.SelectDevices options (besides the handle token).
pub fn device_options(ask: &Ask) -> Vec<(&'static str, Opt)> {
    let mut o = vec![("types", Opt::U32(DEVICE_KEYBOARD | DEVICE_POINTER))];
    o.extend(persistence(ask));
    o
}

/// The cursor modes to try in order: metadata when asked, then drawn into
/// the frames, then the portal's default (some backends offer neither).
pub fn cursor_modes(ask: &Ask) -> Vec<Option<u32>> {
    let mut modes = Vec::new();
    if ask.cursor_metadata {
        modes.push(Some(CURSOR_METADATA));
    }
    modes.extend([Some(CURSOR_EMBEDDED), None]);
    modes
}

/// ScreenCast.SelectSources options (besides the handle token) with one of
/// `cursor_modes`.
pub fn source_options(ask: &Ask, cursor_mode: Option<u32>) -> Vec<(&'static str, Opt)> {
    let mut o = vec![
        ("types", Opt::U32(source_type(ask.private))),
        ("multiple", Opt::Bool(false)),
    ];
    if let Some(mode) = cursor_mode {
        o.push(("cursor_mode", Opt::U32(mode)));
    }
    if !ask.remote {
        o.extend(persistence(ask));
    }
    o
}

pub fn source_type(private: bool) -> u32 {
    if private { SOURCE_WINDOW } else { SOURCE_MONITOR }
}

/// The Request object a portal call will answer on: the sender's unique
/// name without ':' and with '.' as '_', then the handle token.
pub fn request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("{OBJECT}/request/{sender}/{token}")
}

/// The user closed the portal's dialog (Response code 1).
pub const CANCELLED: &str = "the user cancelled the portal dialog";
/// The portal refused the request (Response code 2), for example a restore
/// token it no longer honours.
pub const REQUEST_FAILED: &str = "the portal request failed";

/// Request.Response codes.
pub fn response(code: u32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        1 => Err(CANCELLED.into()),
        _ => Err(REQUEST_FAILED.into()),
    }
}

/// One PipeWire stream the portal started.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stream {
    pub node: u32,
    /// Position in the compositor's logical space (monitor sources).
    pub position: Option<[i32; 2]>,
    pub size: Option<[i32; 2]>,
    pub source_type: Option<u32>,
}

impl Stream {
    /// `[x, y, w, h]` in logical points, from the stream properties (or the
    /// frame size when the compositor gives none).
    pub fn bounds(&self, frame: Option<[u32; 2]>) -> Option<[f64; 4]> {
        let [x, y] = self.position.unwrap_or([0, 0]);
        let [w, h] = match (self.size, frame) {
            (Some(s), _) => s,
            (None, Some(f)) => [f[0] as i32, f[1] as i32],
            (None, None) => return None,
        };
        (w > 0 && h > 0).then_some([x as f64, y as f64, w as f64, h as f64])
    }
}

/// The cursor in one buffer of the stream (cursor metadata): its position in
/// buffer pixels from the stream's top left, and the buffer's size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorAt {
    pub position: [i32; 2],
    pub frame: [u32; 2],
}

impl Stream {
    /// Where the cursor is in global points, the space Drive's pointer
    /// positions are in (a window stream is its own display, at 0,0).
    pub fn cursor_global(&self, at: CursorAt) -> Option<(f64, f64)> {
        let b = self.bounds(Some(at.frame))?;
        let origin = if self.source_type == Some(SOURCE_WINDOW) {
            [0.0, 0.0]
        } else {
            [b[0], b[1]]
        };
        let scale = |logical: f64, pixels: u32| if pixels > 0 { logical / pixels as f64 } else { 1.0 };
        Some((
            origin[0] + at.position[0] as f64 * scale(b[2], at.frame[0]),
            origin[1] + at.position[1] as f64 * scale(b[3], at.frame[1]),
        ))
    }
}

/// The window list a Wayland session can offer: in Private mode the one
/// window the user picked for the target, filling the stream. Wayland does
/// not say which process owns that window; the binding is the user's pick.
pub fn private_window(stream: &Stream, target: TargetBinding, frame: Option<[u32; 2]>) -> Vec<WindowInfo> {
    match (stream.source_type, stream.bounds(frame)) {
        (Some(SOURCE_WINDOW), Some(b)) => vec![WindowInfo {
            owner: target,
            rect: [0.0, 0.0, b[2], b[3]],
            on_screen: true,
        }],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_asks_for_metadata_cursor_and_persistence() {
        // The tray's full screen with Drive: one RemoteDesktop session; the
        // choice is kept on SelectDevices, where a remote session reads it.
        let drive = Ask {
            private: false,
            remote: true,
            cursor_metadata: true,
            persist: true,
            restore_token: Some("t1".into()),
        };
        assert_eq!(
            cursor_modes(&drive),
            [Some(CURSOR_METADATA), Some(CURSOR_EMBEDDED), None]
        );
        assert_eq!(
            device_options(&drive),
            [
                ("types", Opt::U32(DEVICE_KEYBOARD | DEVICE_POINTER)),
                ("persist_mode", Opt::U32(PERSIST_UNTIL_REVOKED)),
                ("restore_token", Opt::Str("t1".into())),
            ]
        );
        assert_eq!(
            source_options(&drive, Some(CURSOR_METADATA)),
            [
                ("types", Opt::U32(SOURCE_MONITOR)),
                ("multiple", Opt::Bool(false)),
                ("cursor_mode", Opt::U32(CURSOR_METADATA)),
            ],
            "a remote session keeps its choice through SelectDevices only"
        );

        // One app's window (Private, Background): ScreenCast alone keeps it.
        let app = Ask {
            private: true,
            persist: true,
            ..Ask::default()
        };
        assert_eq!(cursor_modes(&app), [Some(CURSOR_EMBEDDED), None]);
        assert_eq!(
            source_options(&app, Some(CURSOR_EMBEDDED)),
            [
                ("types", Opt::U32(SOURCE_WINDOW)),
                ("multiple", Opt::Bool(false)),
                ("cursor_mode", Opt::U32(CURSOR_EMBEDDED)),
                ("persist_mode", Opt::U32(PERSIST_UNTIL_REVOKED)),
            ],
            "no token yet: the dialog shows once"
        );

        // The CLI keeps nothing.
        let cli = Ask::new(false, true);
        assert_eq!(
            device_options(&cli),
            [("types", Opt::U32(DEVICE_KEYBOARD | DEVICE_POINTER))]
        );
        assert_eq!(source_options(&cli, None).len(), 2);
    }

    #[test]
    fn the_cursor_lands_in_global_points() {
        // A 2560x1440 logical monitor at x 1920, streamed at 200 %.
        let monitor = Stream {
            node: 1,
            position: Some([1920, 0]),
            size: Some([2560, 1440]),
            source_type: Some(SOURCE_MONITOR),
        };
        let at = CursorAt {
            position: [200, 100],
            frame: [5120, 2880],
        };
        assert_eq!(monitor.cursor_global(at), Some((2020.0, 50.0)));
        let window = Stream {
            node: 2,
            position: Some([300, 300]),
            size: None,
            source_type: Some(SOURCE_WINDOW),
        };
        assert_eq!(
            window.cursor_global(CursorAt {
                position: [10, 20],
                frame: [800, 600]
            }),
            Some((10.0, 20.0)),
            "a window stream is its own display"
        );
    }

    #[test]
    fn paths_codes_and_streams() {
        assert_eq!(
            request_path(":1.42", "ff_1"),
            "/org/freedesktop/portal/desktop/request/1_42/ff_1"
        );
        assert!(response(0).is_ok());
        assert!(response(1).unwrap_err().contains("cancelled"));
        assert!(response(2).is_err());
        assert_eq!(source_type(true), SOURCE_WINDOW);
        let monitor = Stream {
            node: 40,
            position: Some([1920, 0]),
            size: Some([2560, 1440]),
            source_type: Some(SOURCE_MONITOR),
        };
        assert_eq!(monitor.bounds(None), Some([1920.0, 0.0, 2560.0, 1440.0]));
        let t = TargetBinding { pid: 5, start_time: 6 };
        assert!(
            private_window(&monitor, t, None).is_empty(),
            "a monitor stream is never a Private-mode window"
        );
        let window = Stream {
            node: 41,
            position: None,
            size: None,
            source_type: Some(SOURCE_WINDOW),
        };
        assert_eq!(window.bounds(None), None);
        let w = private_window(&window, t, Some([800, 600]));
        assert_eq!(
            w,
            vec![WindowInfo {
                owner: t,
                rect: [0.0, 0.0, 800.0, 600.0],
                on_screen: true
            }]
        );
    }
}
