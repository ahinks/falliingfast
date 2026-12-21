# Real desktop checklist

What only a real desktop can prove. Tests in CI use fakes and an offscreen
screen, so nothing below counts as working until someone has ticked it.

**How to use it**

- Do one part at a time. Parts 1 to 7 never take over your mouse.
- Tick a line only when you saw it happen. If not, write what happened under it.
- Start in **Dry run**. It plans every click and posts nothing.
- Use a scratch document and a test folder, never real mail or real files.
- If anything runs away: **Super+Esc** (Windows: Win+Esc) stops everything.

**Results:** desktop, Plasma or Windows version, screens and scaling, date:

## 1. Start and look (10 minutes)

- [ ] Open **Falling Fast** from the app menu. Expect: a tray icon, no terminal or console window.
- [ ] Click the tray icon, then click it again. Expect: the popover opens, then closes and stays closed.
- [ ] Right click the tray icon. Expect: the menu, with Quit. Quit also ends the brain (`ss -ltn | grep 8765` shows nothing).
- [ ] Put a busy photo behind the popover. Expect: every word is easy to read. Plasma blurs behind the glass; Windows 11 shows Acrylic cut to the glass; Windows 10 has a tint only.
- [ ] Switch the desktop between light and dark. Expect: Liquid Glass in light, Smoked glass in dark, without a restart.
- [ ] Turn animations off (Plasma: Animation speed instant; Windows: Animation effects off). Expect: the app stops moving too.
- [ ] Turn on Start at login, log out and in. Expect: it starts once, quietly.

## 2. Keys and voice (10 minutes)

- [ ] First start on Plasma. Expect: one dialog that lists both "Falling Fast: tap to open, hold to talk" and "Stop Falling Fast".
- [ ] Tap **Ctrl+Space**. Expect: the popover opens and you can type at once.
- [ ] Hold **Ctrl+Space**, speak, let go. Expect: "Listening", then your words as a request.
- [ ] Hold it, switch windows, then let go. Expect: listening still ends.
- [ ] Hold it for more than two minutes. Expect: it stops at 120 seconds by itself.
- [ ] Turn spoken replies on and ask something. Expect: the desktop's voice reads the reply; Stop silences it.
- [ ] Save a key in Settings, quit, start again. Expect: the key is still there (KWallet or Windows Credential Manager) and never appears in `~/.freefall` or the settings file.

## 3. A first request, Dry run and Guide (10 minutes)

- [ ] Wayland: send a request that needs the screen. Expect: Plasma's screen sharing dialog, once.
- [ ] Quit, start, ask again. Expect: no dialog. Delete `~/.config/freefall/portal-tokens.toml` and the dialog comes back.
- [ ] Revoke the share in Plasma's settings, ask again. Expect: the dialog, not an error.
- [ ] Guide: "show me where to change the wallpaper". Expect: the drop flies to the right spot; ink lands where it should on **each** screen, also with mixed scaling.
- [ ] Click through the drop and the ink. Expect: the window underneath gets the click.
- [ ] Take a screenshot while the drop shows. Windows: it is not in the picture, also right after you clicked the pill.
- [ ] X11: put a window over the overlay. Expect: the overlay stays on top.

## 4. The confirm pill (10 minutes)

Use a scratch document that has a button named Delete or Send that does no harm.

- [ ] Ask for a risky step and approve it. Expect: it runs once.
- [ ] Ask again and let the countdown end. Expect: **it does not run**. An expired pill always means no.
- [ ] Ctrl+Enter approves and Esc cancels from the popover.
- [ ] Settings, Safety: turn **Ask before risky steps** off, ask for the same harmless step. Expect: no question. Turn it on again: it asks. Quitting an app asks either way. (Do not test **Block dangerous commands** on a computer you care about.)
- [ ] Turn **Check for risk on this computer only** on, ask for a click. Expect: Activity shows no safety check.
- [ ] Turn a screen reader on during a countdown. Expect: the clock stops.

## 5. Background, Private and three assistants (15 minutes)

- [ ] Private: pick one app. Expect: only that app is seen. Open a second window of the same app and one of another app: neither is acted on.
- [ ] Background: change a text field while you type elsewhere. Expect: your pointer and focus never move.
- [ ] Restart. Expect: the app you picked is remembered.
- [ ] Give a request, then "meanwhile" and a second and a third. Expect: three cards, each with its own reply, and no two using the input at once.
- [ ] Stop one card. Expect: the other two go on. Super+Esc stops all three.
- [ ] Run one instant command ("scroll down") and one model request, then open Activity. Expect: the instant one has an **Instant** badge and says "Done", "Sent" or "Not checked", never more than it knows; the model one shows its tokens.
- [ ] Save a workflow and run it. Expect: it runs, and a risky step in it still asks.

Known gap: opening an app by name is refused on Linux and Windows for now.

## 6. Local models and other AIs (20 minutes, plus downloads)

- [ ] Settings, Local model: Ollama on this PC. Expect: a request works with no key and the network unplugged.
- [ ] The same model on the home box through an SSH tunnel. Expect: it works; a plain http address on the network shows a warning.
- [ ] Install Dexter from the tray. Expect: progress, then a measured time per step. **This download has never run end to end.** Write down the PC, the time and any error (AMD ROCm on the Ryzen AI Max is untried).
- [ ] Pointer on Auto. Expect: Settings says which pointer was picked and its time, or Off with the reason.
- [ ] Private mode: "click the search box" with Dexter, then with the small pointer through Ollama. Expect: both land on it.
- [ ] Quit while Dexter runs. Expect: no Dexter, Ollama or uv process stays that the app started.
- [ ] Copy the Claude Code line from Settings, run it, and let Claude Code do a step. Expect: its request and its pill show in the tray.
- [ ] Turn the HTTP switch on, call it without the token, then with it. Expect: refused, then allowed. Turn it off: the port closes.

## 7. Efficiency on your hardware (15 minutes)

The limits are guesses until measured on a real desktop.

- [ ] Popover closed for a minute: under 1% CPU.
- [ ] Ctrl+Space tap: the popover shows in under 150 ms.
- [ ] Three assistants open: under 200 MB for the app.
- [ ] Your own providers: `python clients/tray/scripts/bench.py --real --report clients/tray/BENCH-real.md`. It spends real tokens. The report keeps voice and text apart.

## 8. Drive: the real mouse and keyboard

**Drive is locked in every build until this part passes.** Each desktop has
its own switch in `clients/tray/src/platform_flags.rs`. Turn on only yours,
in a local build, and run the lines for it. Close everything you care about
first. When every line for a desktop is ticked, its switch can be committed.

| Desktop | Switch | Lines that unlock it |
|---|---|---|
| Plasma Wayland | `DRIVE_ENABLED_WAYLAND` | All desktops, Wayland |
| X11 | `DRIVE_ENABLED_X11` | All desktops, X11 and Windows |
| Windows | `DRIVE_ENABLED_WINDOWS` | All desktops, X11 and Windows, Windows only |

### All desktops

- [ ] Pick Drive the first time. Expect: the consent sheet. Not now and Esc keep Drive locked.
- [ ] Allow Drive. Then turn it off in Settings. Expect: Drive is locked again.
- [ ] A request with a click, a drag and some typing in a scratch document. Expect: every one lands, also on a second screen with other scaling.
- [ ] Stop, Super+Esc, a takeover and quitting, each in the middle of a drag and of a held Shift. Expect: **no key or button stays down**. Type a few letters to check.
- [ ] While it acts, take over with the mouse. Expect: it stops before the next command.

### Wayland

- [ ] First Drive request. Expect: one Plasma dialog for remote control and the screen; none the next time.
- [ ] The sheet says to move the mouse or press Super+Esc, and that typing does not stop Drive. Check that both are true.
- [ ] Let Drive do ten moves and two fast drags without touching anything. Expect: it never stops itself.
- [ ] Move the mouse a little (a few pixels), then more than about 24. Expect: only the second stops it.
- [ ] Keep the screen still and move the mouse. Expect: it still notices.
- [ ] Move the mouse on a screen that is not shared. Known limit: it may not notice. Write down what happens.
- [ ] Decline the dialog. Expect: that request fails, and the next one asks again.
- [ ] Wait a minute after the last request. Expect: Plasma's recording indicator goes off.
- [ ] Clicks still land well: the pointer is not drawn in Drive's pictures here.

### X11 and Windows

- [ ] Typing stops Drive, and so does Esc twice.
- [ ] A held Shift that Drive pressed itself does not make its next step fail.

### Windows only

These are the open points of `TODO(drive)` in `clients/core/src/runner.rs`.

- [ ] Take over in the middle of a long typed text. Expect: typing is cut short and nothing stays held.
- [ ] Private with Drive: a click outside the chosen app. Expect: refused.
- [ ] Private with Drive: bring another app to the front while it types. Expect: refused, not typed into the other app.
- [ ] An app that runs as administrator. Expect: a plain refusal, not silence.
