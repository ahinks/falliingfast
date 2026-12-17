//! The tray app's glass on Windows: Acrylic behind a window (Windows 11 22H2
//! and later) and the system's "show animations" setting.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::BOOL;

/// Acrylic (the transient-window system backdrop) behind `hwnd`, tinted for
/// a dark or light look, and the window cut to the glass's rounded rectangle
/// `glass` (x, y, width, height in physical pixels inside the window) so
/// the backdrop shows only behind the glass. False where DWM refuses the
/// backdrop (Windows 10, Windows 11 before 22H2): the glass is tint only.
pub fn acrylic(hwnd: isize, dark: bool, glass: [i32; 4], radius: i32) -> bool {
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    let dark = BOOL::from(dark);
    let backdrop = DWMSBT_TRANSIENTWINDOW;
    // SAFETY: plain attribute calls on a window of this process, with
    // pointers to locals that outlive them.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
        if DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        )
        .is_err()
        {
            return false;
        }
        let whole = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        if DwmExtendFrameIntoClientArea(hwnd, &whole).is_err() {
            return false;
        }
        let [x, y, w, h] = glass;
        let region = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, 2 * radius, 2 * radius);
        if region.is_invalid() {
            return false;
        }
        // The system owns the region once it is set; on failure it is ours.
        if SetWindowRgn(hwnd, Some(region), true) == 0 {
            let _ = DeleteObject(region.into());
            return false;
        }
    }
    true
}

/// "Show animations in Windows" is off: the app keeps still.
pub fn reduce_motion() -> bool {
    let mut on = BOOL::from(true);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to `on`.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut on as *mut BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && !on.as_bool()
}
