//! The tray app's global keys (see [`crate::hotkey`]): RegisterHotKey for
//! Ctrl+Space and Win+Esc on a thread of its own with a message loop, and a
//! low-level keyboard hook only while push to talk is held or Esc twice is
//! watched. The hook runs on the same thread, so its state is thread-local.

use std::cell::RefCell;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use freefall_client_core::safety::KillSwitch;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_CONTROL, MOD_NOREPEAT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_HOTKEY, WM_QUIT,
};

use crate::hooks::{self, Pumped, VK_ESCAPE};
use crate::hotkey::{self, HotkeyEvent, STOP_ID, TALK_ID, VK_SPACE};

/// wParam 1: watch for Esc twice; 0: stop watching.
const WM_WATCH: u32 = WM_APP + 1;
/// Install or remove the hook for what is needed now (posted by the hook,
/// which must not unhook itself).
const WM_REHOOK: u32 = WM_APP + 2;

struct State {
    tx: Option<Sender<HotkeyEvent>>,
    held: bool,
    watching: bool,
    kill: KillSwitch,
    hook: Option<HHOOK>,
    start: Instant,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        tx: None,
        held: false,
        watching: false,
        kill: KillSwitch::new(),
        hook: None,
        start: Instant::now(),
    });
}

fn send(state: &State, event: HotkeyEvent) {
    if let Some(tx) = &state.tx {
        // The app is gone when this fails: nothing to do.
        let _ = tx.send(event);
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let (message, vk) = (wparam.0 as u32, k.vkCode);
        STATE.with_borrow_mut(|s| {
            if s.held && hotkey::ends_talk(message, vk) {
                s.held = false;
                send(s, HotkeyEvent::TalkUp);
                // SAFETY: posts to this thread's own queue.
                let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_REHOOK, WPARAM(0), LPARAM(0)) };
            }
            if s.watching && hotkey::user_escape(message, vk, k.dwExtraInfo) {
                let t = s.start.elapsed().as_secs_f64();
                if s.kill.on_escape(t) {
                    s.kill.reset();
                    send(s, HotkeyEvent::Stop);
                }
            }
        });
    }
    // SAFETY: always pass the key on; the hook never swallows input.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Installs the hook while push to talk is held or Esc is watched, and
/// removes it otherwise. A Space already let go of by the time the hook is in
/// ends push to talk at once.
fn rehook() {
    STATE.with_borrow_mut(|s| {
        let want = s.held || s.watching;
        match (want, s.hook) {
            (true, None) => {
                // SAFETY: the hook is installed on this thread, which runs
                // the message loop it needs, and removed here too.
                let module = unsafe { GetModuleHandleW(None) }.ok().map(|m| HINSTANCE(m.0));
                s.hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0) }.ok();
                if s.hook.is_none() && s.held {
                    // No hook, no release: end push to talk now rather than never.
                    s.held = false;
                    send(s, HotkeyEvent::TalkUp);
                }
            }
            (false, Some(hook)) => {
                // SAFETY: a hook this thread installed.
                let _ = unsafe { UnhookWindowsHookEx(hook) };
                s.hook = None;
            }
            _ => {}
        }
        // SAFETY: reads the key's state; no pointer is kept.
        let space_down = unsafe { GetAsyncKeyState(VK_SPACE as i32) } as u16 & 0x8000 != 0;
        if s.held && !space_down {
            s.held = false;
            send(s, HotkeyEvent::TalkUp);
            // SAFETY: posts to this thread's own queue.
            let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_REHOOK, WPARAM(0), LPARAM(0)) };
        }
    });
}

/// The running keys; dropping it ends the thread, which unregisters them.
pub struct Hotkeys {
    thread: u32,
}

impl Hotkeys {
    /// Ctrl+Space must register (another program may hold it); Win+Esc is
    /// kept if it registers.
    pub fn start(tx: Sender<HotkeyEvent>) -> Result<Hotkeys, String> {
        let (ready_tx, ready_rx) = channel::<Result<u32, String>>();
        std::thread::Builder::new()
            .name("freefall-hotkeys".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: creates this thread's message queue, so messages
                // posted to it are kept.
                let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
                // SAFETY: registered for this thread (no window) and
                // unregistered below on the same thread.
                if unsafe { RegisterHotKey(None, TALK_ID, MOD_CONTROL | MOD_NOREPEAT, VK_SPACE) }.is_err() {
                    let _ = ready_tx.send(Err("Ctrl+Space is taken by another program".into()));
                    return;
                }
                // SAFETY: as above.
                let stop = unsafe { RegisterHotKey(None, STOP_ID, MOD_WIN | MOD_NOREPEAT, VK_ESCAPE) }.is_ok();
                STATE.with_borrow_mut(|s| s.tx = Some(tx));
                // SAFETY: this thread's id.
                let _ = ready_tx.send(Ok(unsafe { GetCurrentThreadId() }));
                // SAFETY: a plain message loop on this thread. It ends on
                // WM_QUIT and on an error (never spins on -1).
                while hooks::pumped(unsafe { GetMessageW(&mut msg, None, 0, 0) }.0) == Pumped::Message {
                    match msg.message {
                        WM_HOTKEY => match hotkey::hotkey_event(msg.wParam.0 as i32) {
                            Some(HotkeyEvent::TalkDown) => {
                                let start = STATE.with_borrow_mut(|s| {
                                    let start = !s.held;
                                    if start {
                                        s.held = true;
                                        send(s, HotkeyEvent::TalkDown);
                                    }
                                    start
                                });
                                if start {
                                    rehook();
                                }
                            }
                            Some(event) => STATE.with_borrow(|s| send(s, event)),
                            None => {}
                        },
                        WM_WATCH => {
                            STATE.with_borrow_mut(|s| {
                                s.watching = msg.wParam.0 != 0;
                                s.kill.reset();
                            });
                            rehook();
                        }
                        WM_REHOOK => rehook(),
                        _ => {}
                    }
                }
                STATE.with_borrow_mut(|s| {
                    s.held = false;
                    s.watching = false;
                    s.tx = None;
                });
                rehook();
                // SAFETY: the ids this thread registered.
                unsafe {
                    let _ = UnregisterHotKey(None, TALK_ID);
                    if stop {
                        let _ = UnregisterHotKey(None, STOP_ID);
                    }
                }
            })
            .map_err(|e| format!("hotkeys: {e}"))?;
        let thread = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "hotkeys: the thread did not start")??;
        Ok(Hotkeys { thread })
    }

    /// Watch for Esc twice (while an assistant acts) or stop watching. The
    /// hook is installed only while watching.
    pub fn watch_escape(&self, on: bool) {
        // SAFETY: posts to the hotkey thread's queue.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_WATCH, WPARAM(on as usize), LPARAM(0)) };
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        // SAFETY: ends the hotkey thread's loop; it cleans up after itself.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}
