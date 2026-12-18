//! The Qt application object. It is a QApplication (Qt Widgets), so the QML
//! tray icon and its menu fall back to `QSystemTrayIcon` and `QMenu` where the
//! platform has no native ones (Windows menus, the offscreen self-test).
//! Hiding the popover (its last visible window) never quits the app; only
//! Quit does.

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qguiapplication.h");
        type QGuiApplication = cxx_qt_lib::QGuiApplication;

        include!("freefall-tray/src/app.h");
        /// The application, with the process's own arguments (Qt takes its
        /// own, such as `-platform`).
        #[namespace = "freefall"]
        #[cxx_name = "trayApplicationNew"]
        fn new_application(args: &Vec<String>) -> UniquePtr<QGuiApplication>;
        /// Puts `text` on the clipboard, and clears it after `clear_after_ms`
        /// (when above 0) if it still holds that text. GUI thread only.
        #[namespace = "freefall"]
        #[cxx_name = "copyToClipboard"]
        fn copy_to_clipboard(text: &QString, clear_after_ms: i32);
    }
}

pub use ffi::{copy_to_clipboard, new_application};
