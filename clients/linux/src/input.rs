//! Planned events to Linux input operations, and the background-mode rule.
//!
//! Background mode never touches the pointer or the keyboard: on Linux it
//! acts only through AT-SPI on the bound target's elements (`press #N`,
//! `type #N`, `focus #N`), so coordinate input is refused there. Drive mode
//! posts system input through XTest (X11) or the RemoteDesktop portal
//! (Wayland); both use the operations below.

use freefall_client_core::backend::Input;
use freefall_client_core::lines::Button;
use freefall_client_core::plan::{Held, PlannedEvent};
use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::Mode;

use crate::keysyms;

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// Absolute pointer position in global points (X11 root pixels).
    Motion {
        x: f64,
        y: f64,
    },
    Button {
        button: Button,
        press: bool,
    },
    /// X button 4 to 7, `count` clicks.
    Scroll {
        x_button: u8,
        count: u32,
    },
    Key {
        keysym: u32,
        press: bool,
    },
    Sleep {
        ms: u64,
    },
}

pub fn ops(events: &[PlannedEvent]) -> Result<Vec<Op>, String> {
    let mut out = Vec::new();
    for e in events {
        match e {
            PlannedEvent::MouseMove { x, y } => out.push(Op::Motion { x: *x, y: *y }),
            PlannedEvent::MouseDown { button } => out.push(Op::Button {
                button: *button,
                press: true,
            }),
            PlannedEvent::MouseUp { button } => out.push(Op::Button {
                button: *button,
                press: false,
            }),
            PlannedEvent::Scroll { dx, dy } => {
                for (b, n) in keysyms::scroll_buttons(*dx, *dy) {
                    out.push(Op::Scroll { x_button: b, count: n });
                }
            }
            PlannedEvent::KeyDown { key } => out.push(Op::Key {
                keysym: keysyms::keysym(key)?,
                press: true,
            }),
            PlannedEvent::KeyUp { key } => out.push(Op::Key {
                keysym: keysyms::keysym(key)?,
                press: false,
            }),
            PlannedEvent::Unicode { text } => {
                for c in text.chars() {
                    let keysym = keysyms::char_keysym(c).ok_or("bad_command: control character in text")?;
                    out.push(Op::Key { keysym, press: true });
                    out.push(Op::Key { keysym, press: false });
                }
            }
            PlannedEvent::Sleep { ms } => out.push(Op::Sleep { ms: *ms }),
        }
    }
    Ok(out)
}

pub const BACKGROUND_REFUSAL: &str = "bad_command: background mode on Linux acts on elements only (press #N, type #N, focus #N); pointer and keys need drive mode";

/// Background and dry-run input: posts nothing. Drive mode gets a real backend.
pub struct ElementsOnly;

impl Input for ElementsOnly {
    fn name(&self) -> &'static str {
        "at-spi"
    }
    fn post(
        &mut self,
        _events: &[PlannedEvent],
        mode: Mode,
        _target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match mode {
            Mode::Background => Err(BACKGROUND_REFUSAL.into()),
            Mode::Drive => Err("bad_command: drive mode was not set up for this session".into()),
            Mode::DryRun | Mode::Guide => Err("bad_command: this mode posts nothing".into()),
        }
    }
}

/// A system input device Drive posts through: XTest (X11) or the
/// RemoteDesktop portal (Wayland).
pub trait Hid {
    /// `input_backend` in session.create.
    fn name(&self) -> &'static str;
    /// Before a post: refuse it when the user holds a modifier (keys in
    /// `held` are the agent's own and do not count).
    fn check(&mut self, _held: &Held) -> Result<(), String> {
        Ok(())
    }
    fn send(&mut self, op: &Op) -> Result<(), String>;
    /// After a post's operations: let them reach the server.
    fn flush(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// Drive's input over a device. It tracks the keys and buttons the agent
/// holds down, so Esc twice, a takeover, a stop, a failed post and exit
/// (core calls `release_all` for each) let go of them. Other modes post
/// nothing here: Background acts on elements.
pub struct HidInput<H> {
    hid: H,
    held: Held,
}

impl<H: Hid> HidInput<H> {
    pub fn with(hid: H) -> HidInput<H> {
        HidInput {
            hid,
            held: Held::default(),
        }
    }

    fn send_all(&mut self, events: &[PlannedEvent]) -> Result<(), String> {
        for event in events {
            for op in ops(std::slice::from_ref(event))? {
                self.hid.send(&op)?;
            }
            // Held only once every operation of the event went out.
            self.held.apply(event);
        }
        self.hid.flush()
    }
}

impl<H: Hid> Input for HidInput<H> {
    fn name(&self) -> &'static str {
        self.hid.name()
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        if mode != Mode::Drive {
            return ElementsOnly.post(events, mode, target);
        }
        // Every key is known before anything goes out.
        ops(events)?;
        self.hid.check(&self.held)?;
        if let Err(e) = self.send_all(events) {
            // Part way through: nothing stays down.
            let _ = self.release_all();
            return Err(e);
        }
        Ok("hid-events")
    }

    fn held(&self) -> Vec<String> {
        self.held.names()
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        if self.held.is_empty() {
            return Ok(Vec::new());
        }
        let names = self.held.names();
        let releases = self.held.release_events();
        self.held.clear();
        let mut failed = None;
        // Each one is tried, so one that fails does not keep the rest down.
        for event in &releases {
            let results: Vec<Result<(), String>> = match ops(std::slice::from_ref(event)) {
                Ok(list) => list.iter().map(|op| self.hid.send(op)).collect(),
                Err(e) => vec![Err(e)],
            };
            for e in results.into_iter().filter_map(Result::err) {
                failed.get_or_insert(e);
            }
        }
        if let Err(e) = self.hid.flush() {
            failed.get_or_insert(e);
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(names),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_commands_keep_the_page_direction() {
        // Public #322: `scroll X Y DX DY` is in screenshot pixels, DY > 0
        // down. 120 px (the brain's NOTCH_PX) are one click.
        use freefall_client_core::lines::parse;
        use freefall_client_core::plan::{Mapping, plan};

        let map = Mapping {
            region: [0.0, 0.0, 128.0, 96.0],
            frame: [128, 96],
        };
        let scroll = |s: &str| ops(&plan(&parse(s).unwrap(), &map).unwrap()).unwrap();
        assert_eq!(
            scroll("scroll 64 48 0 360")[1..],
            [Op::Scroll { x_button: 5, count: 3 }]
        );
        assert_eq!(
            scroll("scroll 64 48 80 -120")[1..],
            [
                Op::Scroll { x_button: 4, count: 1 },
                Op::Scroll { x_button: 7, count: 1 },
            ]
        );
        assert_eq!(scroll("scroll 64 48 0 3")[1..], [Op::Scroll { x_button: 5, count: 1 }]);
        assert_eq!(
            scroll("scroll 64 48 -80000 0")[1..],
            [Op::Scroll {
                x_button: 6,
                count: 100
            }]
        );
    }

    #[test]
    fn events_to_ops() {
        let ev = vec![
            PlannedEvent::MouseMove { x: 10.5, y: 20.5 },
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseUp { button: Button::Left },
            PlannedEvent::Scroll { dx: 0, dy: -6 },
            PlannedEvent::KeyDown { key: "ctrl".into() },
            PlannedEvent::KeyUp { key: "ctrl".into() },
            PlannedEvent::Unicode { text: "é\n".into() },
            PlannedEvent::Sleep { ms: 5 },
        ];
        let o = ops(&ev).unwrap();
        assert_eq!(o[0], Op::Motion { x: 10.5, y: 20.5 });
        assert_eq!(o[3], Op::Scroll { x_button: 5, count: 2 });
        assert_eq!(
            o[4],
            Op::Key {
                keysym: 0xffe3,
                press: true
            }
        );
        assert_eq!(
            &o[6..10],
            &[
                Op::Key {
                    keysym: 0xe9,
                    press: true
                },
                Op::Key {
                    keysym: 0xe9,
                    press: false
                },
                Op::Key {
                    keysym: 0xff0d,
                    press: true
                },
                Op::Key {
                    keysym: 0xff0d,
                    press: false
                },
            ]
        );
        assert!(ops(&[PlannedEvent::KeyDown { key: "hyper".into() }]).is_err());
        assert!(ops(&[PlannedEvent::Unicode { text: "\u{7}".into() }]).is_err());
    }

    /// A device that records what went out and can fail at the nth op.
    #[derive(Default)]
    struct Recording {
        sent: Vec<Op>,
        fail_at: Option<usize>,
        user_modifier: bool,
    }

    impl Hid for Recording {
        fn name(&self) -> &'static str {
            "recording"
        }
        fn check(&mut self, _held: &Held) -> Result<(), String> {
            if self.user_modifier {
                Err("bad_command: the user holds a modifier key".into())
            } else {
                Ok(())
            }
        }
        fn send(&mut self, op: &Op) -> Result<(), String> {
            if self.fail_at == Some(self.sent.len()) {
                self.fail_at = None;
                return Err("the server went away".into());
            }
            self.sent.push(op.clone());
            Ok(())
        }
    }

    fn key(key: &str, down: bool) -> PlannedEvent {
        let key = key.to_string();
        if down {
            PlannedEvent::KeyDown { key }
        } else {
            PlannedEvent::KeyUp { key }
        }
    }

    #[test]
    fn drive_tracks_held_keys_and_lets_go_of_them() {
        let mut input = HidInput::with(Recording::default());
        let hold = [
            key("shift", true),
            PlannedEvent::MouseMove { x: 5.0, y: 5.0 },
            PlannedEvent::MouseDown { button: Button::Left },
        ];
        assert_eq!(input.post(&hold, Mode::Drive, None), Ok("hid-events"));
        assert_eq!(input.held(), ["shift", "mouse_left"]);
        // Esc twice, a takeover, a stop or exit: core lets go of everything.
        let sent = input.hid.sent.len();
        assert_eq!(
            input.release_all(),
            Ok(vec!["shift".to_string(), "mouse_left".to_string()])
        );
        assert_eq!(
            &input.hid.sent[sent..],
            [
                Op::Button {
                    button: Button::Left,
                    press: false
                },
                Op::Key {
                    keysym: 0xffe1,
                    press: false
                },
            ],
            "the button first, then the keys"
        );
        assert!(input.held().is_empty());
        assert_eq!(input.release_all(), Ok(Vec::new()), "nothing twice");

        // One release the server refuses does not keep the others down.
        input.post(&hold, Mode::Drive, None).unwrap();
        input.hid.fail_at = Some(input.hid.sent.len());
        assert_eq!(input.release_all(), Err("the server went away".into()));
        assert_eq!(
            input.hid.sent.last(),
            Some(&Op::Key {
                keysym: 0xffe1,
                press: false
            }),
            "the button's release failed; shift still went up"
        );
        assert!(input.held().is_empty());

        // A key let go of by the plan is no longer held.
        input
            .post(&[key("ctrl", true), key("ctrl", false)], Mode::Drive, None)
            .unwrap();
        assert!(input.held().is_empty());
    }

    #[test]
    fn a_post_that_fails_part_way_lets_go_of_what_it_held() {
        let mut input = HidInput::with(Recording {
            fail_at: Some(1),
            ..Recording::default()
        });
        let r = input.post(&[key("alt", true), key("tab", true)], Mode::Drive, None);
        assert_eq!(r, Err("the server went away".into()));
        assert!(input.held().is_empty());
        assert_eq!(
            input.hid.sent.last(),
            Some(&Op::Key {
                keysym: 0xffe9,
                press: false
            }),
            "alt went down, so it went up again"
        );

        let mut busy = HidInput::with(Recording {
            user_modifier: true,
            ..Recording::default()
        });
        assert!(busy.post(&[key("a", true)], Mode::Drive, None).is_err());
        assert!(
            busy.hid.sent.is_empty(),
            "the user's modifier refuses before anything goes out"
        );
        assert_eq!(
            busy.post(&[key("a", true)], Mode::Background, None),
            Err(BACKGROUND_REFUSAL.into()),
            "only Drive posts system input"
        );
    }

    #[test]
    fn background_never_posts_coordinates() {
        let mut i = ElementsOnly;
        let r = i.post(&[PlannedEvent::MouseMove { x: 1.0, y: 1.0 }], Mode::Background, None);
        assert_eq!(r, Err(BACKGROUND_REFUSAL.into()));
        assert!(i.post(&[], Mode::Guide, None).is_err());
    }
}
