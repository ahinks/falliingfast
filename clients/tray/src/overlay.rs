//! The companion overlay: where the drop, the pill, the bubble and the ink go
//! on which screen, and the overlay's windows on each platform.
//!
//! Three coordinate spaces meet here:
//!
//! - **Frame pixels**: what the brain's targets and ink lines are in. A frame
//!   shows a region of the desktop at some size (downscaled, or one app's
//!   window in Private mode), so each frame has its own [`Mapping`].
//! - **Global points**: the capture's desktop coordinates, which the mapping
//!   gives. Physical pixels on Windows and X11 (the capture reports scale 1),
//!   logical pixels on Wayland (the portal's stream position).
//! - **Screen pixels**: Qt's logical pixels inside one screen's overlay
//!   window. Qt keeps a screen's top left corner in the platform's own
//!   coordinates and scales only its size (`QScreen::geometry`), so a screen
//!   covers `origin .. origin + size * scale` in global points, where `scale`
//!   is the screen's device pixel ratio on Windows and X11 and 1 on Wayland
//!   (whose platform coordinates are logical already).
//!
//! The assistant thread maps frame pixels to global points (it holds the
//! frames' mappings); the GUI thread maps global points to a screen
//! ([`to_screen`]). A command's `target.display` picks the frame, so the drop
//! lands on that display's screen even when it has a different scale.
//!
//! The windows: one click-through overlay window per screen (drop, bubble,
//! labels, ink) and a small window per confirm pill, the only part that takes
//! input. Wayland: a LayerShellQt surface on the `overlay` layer. X11: Qt's
//! override-redirect window. Windows: a topmost tool window, kept out of
//! Freefall's own screenshots with `WDA_EXCLUDEFROMCAPTURE`.

use cxx_qt_lib::QPointF;
use freefall_client_core::lines::Ink;
use freefall_client_core::plan::Mapping;
use freefall_client_core::protocol::{DisplayInfo, Target};
use serde::{Deserialize, Serialize};

/// A screen, by its place in Qt's screen list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ScreenIndex(pub usize);

/// An ink line in global points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Circle { x: f64, y: f64, r: f64 },
    Arrow { x1: f64, y1: f64, x2: f64, y2: f64 },
    Highlight { x: f64, y: f64, w: f64, h: f64 },
    Clear,
}

/// Global points per frame pixel, across and down.
fn steps(m: &Mapping) -> Option<(f64, f64)> {
    let [w, h] = m.frame;
    (w > 0 && h > 0).then(|| (m.region[2] / w as f64, m.region[3] / h as f64))
}

/// A frame-pixel point to global points (the pixel's centre, as input is
/// posted). None outside the frame.
fn point(x: f64, y: f64, m: &Mapping) -> Option<(f64, f64)> {
    let (sx, sy) = steps(m)?;
    let inside = (0.0..m.frame[0] as f64).contains(&x) && (0.0..m.frame[1] as f64).contains(&y);
    inside.then(|| (m.region[0] + (x + 0.5) * sx, m.region[1] + (y + 0.5) * sy))
}

/// Where a command acts, in global points, through the mapping of the frame
/// the brain looked at. The display is kept. None outside that frame.
pub fn to_global(target: Target, m: &Mapping) -> Option<Target> {
    point(target.x, target.y, m).map(|(x, y)| Target { x, y, ..target })
}

/// An ink line in global points. None when it starts outside its frame.
pub fn place_ink(ink: Ink, m: &Mapping) -> Option<Mark> {
    let (sx, sy) = steps(m)?;
    let p = |x: i64, y: i64| point(x as f64, y as f64, m);
    Some(match ink {
        Ink::Circle { x, y, r } => {
            let (x, y) = p(x, y)?;
            Mark::Circle {
                x,
                y,
                r: r as f64 * sx.max(sy),
            }
        }
        Ink::Arrow { x1, y1, x2, y2 } => {
            let (x1, y1) = p(x1, y1)?;
            // The head may point past the frame's edge.
            let (x2, y2) = (
                m.region[0] + (x2 as f64 + 0.5) * sx,
                m.region[1] + (y2 as f64 + 0.5) * sy,
            );
            Mark::Arrow { x1, y1, x2, y2 }
        }
        Ink::Highlight { x, y, w, h } => {
            p(x, y)?;
            Mark::Highlight {
                x: m.region[0] + x as f64 * sx,
                y: m.region[1] + y as f64 * sy,
                w: w as f64 * sx,
                h: h as f64 * sy,
            }
        }
        Ink::Clear => Mark::Clear,
    })
}

/// An ink line with its frame's mapping, if it is still known. A clear
/// needs no frame; any other line without one has no place.
pub fn mark_for(ink: Ink, m: Option<&Mapping>) -> Option<Mark> {
    match ink {
        Ink::Clear => Some(Mark::Clear),
        _ => place_ink(ink, m?),
    }
}

/// The screen a global point is on, and where on it in that screen's
/// logical pixels. `displays` describe Qt's screens in its own convention
/// (see [`screens`]): `origin` in global points, `width_pt` and `height_pt`
/// in logical pixels, `scale` global points per logical pixel. None when the
/// point is on no screen.
pub fn to_screen(target: Target, displays: &[DisplayInfo]) -> Option<(ScreenIndex, QPointF)> {
    displays.iter().enumerate().find_map(|(i, d)| {
        let scale = scale_of(d);
        let (x, y) = ((target.x - d.origin[0]) / scale, (target.y - d.origin[1]) / scale);
        let inside = (0.0..d.width_pt).contains(&x) && (0.0..d.height_pt).contains(&y);
        inside.then(|| (ScreenIndex(i), QPointF::new(x, y)))
    })
}

/// Global points per logical pixel of a screen from [`screens`] (1 for a
/// scale that is not a positive number).
pub fn scale_of(d: &DisplayInfo) -> f64 {
    if d.scale > 0.0 { d.scale } else { 1.0 }
}

/// A screen as QML reads it: `Screen.virtualX`, `virtualY`, `width`,
/// `height` and `devicePixelRatio`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct QtScreen {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub ratio: f64,
    /// Qt's primary screen.
    #[serde(default)]
    pub primary: bool,
}

/// The primary screen's index (the first when none says so).
pub fn primary(qt: &[QtScreen]) -> usize {
    qt.iter().position(|s| s.primary).unwrap_or(0)
}

/// Qt's screens for [`to_screen`], on the platform Qt runs on (its
/// `platformName`). On Wayland a screen's coordinates are logical already,
/// so a logical pixel is one global point; elsewhere it is the device pixel
/// ratio.
pub fn screens(qt: &[QtScreen], platform: &str) -> Vec<DisplayInfo> {
    let wayland = platform.starts_with("wayland");
    qt.iter()
        .enumerate()
        .map(|(i, s)| DisplayInfo {
            id: i as u32 + 1,
            width_pt: s.w,
            height_pt: s.h,
            scale: if wayland || s.ratio.is_nan() || s.ratio <= 0.0 {
                1.0
            } else {
                s.ratio
            },
            origin: [s.x, s.y],
        })
        .collect()
}

// ------------------------------------------------------------------ the windows

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        // QObject is the bridge's own (every cxx-qt bridge declares it).
        include!("freefall-tray/src/overlay.h");
        /// See `OverlayHost::prepare`.
        ///
        /// # Safety
        /// `window` is a live QObject.
        #[namespace = "freefall"]
        #[cxx_name = "overlayPrepare"]
        unsafe fn overlay_prepare(window: *mut QObject, kind: i32) -> bool;
        /// See `OverlayHost::place`.
        ///
        /// # Safety
        /// `window` is a live QObject.
        #[namespace = "freefall"]
        #[cxx_name = "overlayPlace"]
        unsafe fn overlay_place(window: *mut QObject, x: i32, y: i32);
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        /// Qt runs on Wayland, the build has LayerShellQt, and the
        /// compositor offers the layer shell.
        #[namespace = "freefall"]
        #[cxx_name = "overlayLayerShell"]
        fn overlay_layer_shell() -> bool;
        #[namespace = "freefall"]
        #[cxx_name = "overlayAccessibilityActive"]
        fn overlay_accessibility_active() -> bool;
        #[namespace = "freefall"]
        #[cxx_name = "overlayPrimaryScreen"]
        fn overlay_primary_screen() -> QString;
        /// See `OverlayHost::focus`.
        ///
        /// # Safety
        /// `window` is a live QObject.
        #[namespace = "freefall"]
        #[cxx_name = "overlayFocus"]
        unsafe fn overlay_focus(window: *mut QObject, token: &QString);
    }

    #[auto_cxx_name]
    extern "RustQt" {
        /// Sets up the app's own windows for their platform. QML calls
        /// `prepare` once per window, before it is first shown.
        #[qobject]
        #[qml_element]
        type OverlayHost = super::OverlayHostRust;

        /// `kind`: 0 a screen's overlay (click-through, every edge), 1 a
        /// confirm pill (takes input, placed with `place`), 2 the popover
        /// (only kept out of screenshots). False when this desktop has no
        /// overlay layer for it (Wayland without LayerShellQt).
        ///
        /// # Safety
        /// `window` is a live QObject (QML passes the Window).
        #[qinvokable]
        unsafe fn prepare(self: &OverlayHost, window: *mut QObject, kind: i32) -> bool;

        /// A pill's place on its screen, in logical pixels (Wayland layer
        /// surfaces cannot place themselves; elsewhere the window's x and y
        /// already do it).
        ///
        /// # Safety
        /// `window` is a live QObject prepared as a pill.
        #[qinvokable]
        unsafe fn place(self: &OverlayHost, window: *mut QObject, x: i32, y: i32);

        /// On Wayland, the overlay can float over every app: the build has
        /// LayerShellQt and the compositor offers the layer shell (asked
        /// once). False elsewhere; Main uses it only on Wayland. Where it is
        /// false on Wayland, Task 12 shows the drop and pill in the popover.
        #[qinvokable]
        fn layer_shell(self: &OverlayHost) -> bool;

        /// A screen reader or other assistive technology is on (the pill
        /// then waits for its answer instead of counting down).
        #[qinvokable]
        fn accessibility_active(self: &OverlayHost) -> bool;

        /// The primary screen's name, where drops without a place rest.
        #[qinvokable]
        fn primary_screen(self: &OverlayHost) -> QString;

        /// A pill window takes the keyboard now (a tap of push to talk
        /// while it shows): it may take focus and is activated, with the
        /// compositor's activation token or "". It never does by itself.
        ///
        /// # Safety
        /// `window` is null or a live QObject prepared as a pill.
        #[qinvokable]
        unsafe fn focus(self: &OverlayHost, window: *mut QObject, token: &QString);
    }
}

#[derive(Default)]
pub struct OverlayHostRust;

impl qobject::OverlayHost {
    /// # Safety
    /// `window` is null or a live QObject.
    unsafe fn prepare(&self, window: *mut qobject::QObject, kind: i32) -> bool {
        // SAFETY: the caller passes a live QObject; the C++ side checks that
        // it is a window.
        !window.is_null() && unsafe { qobject::overlay_prepare(window, kind) }
    }

    /// # Safety
    /// `window` is null or a live QObject.
    unsafe fn place(&self, window: *mut qobject::QObject, x: i32, y: i32) {
        if !window.is_null() {
            // SAFETY: as above.
            unsafe { qobject::overlay_place(window, x, y) }
        }
    }

    fn layer_shell(&self) -> bool {
        qobject::overlay_layer_shell()
    }

    fn accessibility_active(&self) -> bool {
        qobject::overlay_accessibility_active()
    }

    fn primary_screen(&self) -> qobject::QString {
        qobject::overlay_primary_screen()
    }

    /// # Safety
    /// `window` is null or a live QObject.
    unsafe fn focus(&self, window: *mut qobject::QObject, token: &qobject::QString) {
        if !window.is_null() {
            // SAFETY: the caller passes a live QObject; the C++ side checks
            // that it is a window.
            unsafe { qobject::overlay_focus(window, token) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(p: &QPointF) -> (f64, f64) {
        (p.x(), p.y())
    }

    /// Windows: two monitors side by side, the second at 200 %. The capture
    /// works in physical pixels (scale 1); Qt keeps each screen's corner in
    /// physical pixels and its size in logical pixels.
    #[test]
    fn maps_targets_on_a_second_screen_with_its_own_scale() {
        let qt = [
            QtScreen {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1080.0,
                ratio: 1.0,
                primary: false,
            },
            QtScreen {
                x: 1920.0,
                y: 0.0,
                w: 1280.0,
                h: 720.0,
                ratio: 2.0,
                primary: false,
            },
        ];
        let displays = screens(&qt, "windows");
        // Display 2 is 2560 x 1440 physical; its frame was sent at 1280 x 720.
        let frame = Mapping {
            region: [1920.0, 0.0, 2560.0, 1440.0],
            frame: [1280, 720],
        };
        let target = Target {
            x: 640.0,
            y: 360.0,
            display: Some(2),
        };
        let global = to_global(target, &frame).expect("inside the frame");
        assert_eq!((global.x, global.y, global.display), (3201.0, 721.0, Some(2)));
        let (screen, local) = to_screen(global, &displays).expect("on a screen");
        assert_eq!(screen, ScreenIndex(1));
        assert_eq!(at(&local), (640.5, 360.5));

        // The same spot on display 1 (1:1) lands on the first screen.
        let first = Mapping {
            region: [0.0, 0.0, 1920.0, 1080.0],
            frame: [1920, 1080],
        };
        let global = to_global(
            Target {
                display: Some(1),
                ..target
            },
            &first,
        )
        .expect("inside");
        let (screen, local) = to_screen(global, &displays).expect("on a screen");
        assert_eq!((screen, at(&local)), (ScreenIndex(0), (640.5, 360.5)));
    }

    /// Wayland: coordinates are logical everywhere, whatever the ratio.
    #[test]
    fn on_wayland_a_screen_is_in_logical_points_whatever_its_ratio() {
        let qt = [
            QtScreen {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1080.0,
                ratio: 1.0,
                primary: false,
            },
            QtScreen {
                x: 1920.0,
                y: 0.0,
                w: 1280.0,
                h: 720.0,
                ratio: 1.5,
                primary: false,
            },
        ];
        let displays = screens(&qt, "wayland");
        assert!(displays.iter().all(|d| d.scale == 1.0));
        let frame = Mapping {
            region: [1920.0, 0.0, 1280.0, 720.0],
            frame: [1280, 720],
        };
        let global = to_global(
            Target {
                x: 99.5,
                y: 9.5,
                display: Some(1),
            },
            &frame,
        )
        .expect("inside");
        let (screen, local) = to_screen(global, &displays).expect("on a screen");
        assert_eq!((screen, at(&local)), (ScreenIndex(1), (100.0, 10.0)));
    }

    #[test]
    fn a_target_outside_its_frame_or_every_screen_has_no_place() {
        let frame = Mapping {
            region: [0.0, 0.0, 100.0, 100.0],
            frame: [50, 50],
        };
        let outside = Target {
            x: 50.0,
            y: 0.0,
            display: None,
        };
        assert_eq!(to_global(outside, &frame), None);
        let displays = screens(
            &[QtScreen {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
                ratio: 1.0,
                primary: false,
            }],
            "xcb",
        );
        let off = Target {
            x: 150.0,
            y: 10.0,
            display: None,
        };
        assert!(to_screen(off, &displays).is_none());
    }

    #[test]
    fn ink_is_scaled_with_its_frame() {
        // A Private frame of one window at (100, 50), sent at half size.
        let frame = Mapping {
            region: [100.0, 50.0, 800.0, 600.0],
            frame: [400, 300],
        };
        assert_eq!(
            place_ink(Ink::Circle { x: 10, y: 20, r: 15 }, &frame),
            Some(Mark::Circle {
                x: 121.0,
                y: 91.0,
                r: 30.0
            })
        );
        assert_eq!(
            place_ink(
                Ink::Highlight {
                    x: 10,
                    y: 20,
                    w: 30,
                    h: 40
                },
                &frame
            ),
            Some(Mark::Highlight {
                x: 120.0,
                y: 90.0,
                w: 60.0,
                h: 80.0
            })
        );
        assert_eq!(
            place_ink(
                Ink::Arrow {
                    x1: 0,
                    y1: 0,
                    x2: 9,
                    y2: 9
                },
                &frame
            ),
            Some(Mark::Arrow {
                x1: 101.0,
                y1: 51.0,
                x2: 119.0,
                y2: 69.0
            })
        );
        assert_eq!(place_ink(Ink::Clear, &frame), Some(Mark::Clear));
        // A clear needs no frame; nothing else is placed without one.
        assert_eq!(mark_for(Ink::Clear, None), Some(Mark::Clear));
        assert_eq!(mark_for(Ink::Circle { x: 1, y: 1, r: 1 }, None), None);
        assert_eq!(place_ink(Ink::Circle { x: 400, y: 0, r: 5 }, &frame), None);
    }
}
