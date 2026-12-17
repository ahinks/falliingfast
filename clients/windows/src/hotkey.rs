//! The tray app's global keys on Windows, the parts that decide (tested on
//! any OS). `win::hotkey` does the calls.
//!
//! Push to talk is Ctrl+Space through RegisterHotKey (one WM_HOTKEY per
//! press, no repeats). Windows says nothing when it is let go of, so a
//! low-level keyboard hook is installed for as long as it is held, and
//! letting go of Space or Ctrl ends it. Stop is Win+Esc (RegisterHotKey), and
//! Esc twice within a second while an assistant acts (the same hook, only
//! while asked to watch). The hook never swallows a key.

use crate::hooks::{VK_ESCAPE, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};
use crate::keys::EXTRA_INFO;

pub const VK_SPACE: u32 = 0x20;
pub const VK_CONTROL: u32 = 0x11;
pub const VK_LCONTROL: u32 = 0xA2;
pub const VK_RCONTROL: u32 = 0xA3;

/// RegisterHotKey ids.
pub const TALK_ID: i32 = 1;
pub const STOP_ID: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    TalkDown,
    TalkUp,
    Stop,
}

/// A WM_HOTKEY's id.
pub fn hotkey_event(id: i32) -> Option<HotkeyEvent> {
    match id {
        TALK_ID => Some(HotkeyEvent::TalkDown),
        STOP_ID => Some(HotkeyEvent::Stop),
        _ => None,
    }
}

/// While push to talk is held: letting go of Space or either Ctrl ends it.
pub fn ends_talk(wparam: u32, vk: u32) -> bool {
    matches!(wparam, WM_KEYUP | WM_SYSKEYUP) && matches!(vk, VK_SPACE | VK_CONTROL | VK_LCONTROL | VK_RCONTROL)
}

/// The user pressed Esc (not Freefall's own SendInput, which carries its tag).
pub fn user_escape(wparam: u32, vk: u32, extra: usize) -> bool {
    matches!(wparam, WM_KEYDOWN | WM_SYSKEYDOWN) && vk == VK_ESCAPE && extra != EXTRA_INFO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talk_starts_with_its_hotkey_and_ends_when_space_or_ctrl_is_let_go() {
        assert_eq!(hotkey_event(TALK_ID), Some(HotkeyEvent::TalkDown));
        assert_eq!(hotkey_event(STOP_ID), Some(HotkeyEvent::Stop));
        assert_eq!(hotkey_event(9), None);
        for vk in [VK_SPACE, VK_CONTROL, VK_LCONTROL, VK_RCONTROL] {
            assert!(ends_talk(WM_KEYUP, vk));
            assert!(ends_talk(WM_SYSKEYUP, vk));
            assert!(!ends_talk(WM_KEYDOWN, vk), "a repeat while held goes on");
        }
        assert!(!ends_talk(WM_KEYUP, 0x41), "another key changes nothing");
    }

    #[test]
    fn only_the_users_escape_counts() {
        assert!(user_escape(WM_KEYDOWN, VK_ESCAPE, 0));
        assert!(!user_escape(WM_KEYUP, VK_ESCAPE, 0));
        assert!(!user_escape(WM_KEYDOWN, VK_ESCAPE, EXTRA_INFO), "Freefall's own Esc");
        assert!(!user_escape(WM_KEYDOWN, VK_SPACE, 0));
    }
}
