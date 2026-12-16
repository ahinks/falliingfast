# Freefall tray app for KDE Plasma and Windows: design

Status: draft for review. Project 1 of 3 in the "best of both worlds" plan
(Freefall's architecture, Airglide's best ideas).

## Intent

Freefall on Windows and Linux is a terminal command today. This project
gives it a premium desktop app: a tray icon, a Liquid Glass popover, a
companion drop that flies to what Freefall is working on, a confirm pill,
and Airglide's parallel assistants. It should feel like a polished native
app on the owner's own machines (CachyOS with KDE Plasma, and Windows),
not like a terminal tool with a window around it.

It is also the consent screen the headless client lacks, so it is what
unlocks Drive mode on Windows and Linux
(`clients/core/src/runner.rs`, `TODO(drive)`).

## Goals

1. Tray app for KDE Plasma 6 (Wayland first, X11 working) and Windows 10
   and 11, one code base.
2. The Liquid Glass look from mockup A
   (artifact 9f985505-351b-4d1a-9baf-cd62ae52cf4b, `Main.dc.html`): clear
   frosted glass, bright rim highlight, slow sheen, soft depth.
3. Parallel assistants: up to 3 at once, a queue of up to 3 waiting
   requests per assistant, "meanwhile" to start one alongside, automatic
   close a few seconds after an extra assistant finishes.
4. Feature parity with the Mac app's companion for what Windows and Linux
   clients already support: point, the four v1 draw lines, say, confirm,
   labels, task updates, Esc twice to stop.
5. Voice in by push to talk, and agent voice out.
6. Drive mode behind a one time consent and the confirm pill.
7. Shipped in both existing packages: the Arch `freefall-git` PKGBUILD and
   the Windows MSI.

## Non-goals (this project)

- macOS. The Swift app stays as it is.
- Airglide's standing rules, draft-only send guard and whole-task
  listening (project 2).
- Charts, diagrams, SVG and mail drafts as tools (project 3).
- The full `draw` capability (labels, steps, strokes, answer card). Only
  `point` and the four v1 lines.
- Live mode (realtime voice conversation).
- GNOME, Hyprland and other desktops get no special work. They must run
  (see Fallbacks), they need not look their best.
- Translations. English copy only.

## Anti-goals (a failure even if it works)

- Any path where an assistant posts input without the user having chosen
  that mode, or where two assistants move the pointer or type at once.
- A countdown that approves by itself. Expiry always means No.
- More than one screen sharing prompt on Wayland because there are several
  assistants.
- A glass look that hurts readability: text contrast must pass WCAG AA
  (4.5:1) over any wallpaper, which the glass guarantees with its tint, not
  by hoping the wallpaper is calm.
- Copying Airglide's branding (its mark shape, name or art). Ideas and
  behaviour only, with credit.

## Approaches considered

| | Qt 6 + QML (chosen) | Tauri 2 (web UI) | Native per OS |
|---|---|---|---|
| KDE blur | Built in (KWindowEffects) | Hand-written shim | Built in |
| Wayland overlays | Built in (LayerShellQt) | gtk-layer-shell hack, fragile | Built in |
| Windows glass | One DWM call | Built in | Best |
| Animation | GPU, scene graph and shaders | CSS; WebKitGTK is slower on Linux | Best |
| Effort | Medium | Lowest | Two UIs forever |

The owner picked Qt 6 + QML. Reason: it is what KDE's own apps use, so
blur, overlays and the tray are first class on the main target desktop,
and one UI still runs well on Windows. Tauri fights Wayland on the floating
pieces that make the app feel premium; native per OS doubles every change.

Parallel assistants, two ways:

| | One brain session per assistant (chosen) | Many turns inside one session |
|---|---|---|
| Brain change | Almost none: the Hub already serves several sessions | Rewrite of `server/session.py` ("at most one acting turn at a time") |
| Isolation | Each assistant has its own task store, history and frames | Shared state to untangle |
| Cost | Frames sent once per session over loopback | Lower |

Chosen because it reuses what exists and keeps every assistant's state
apart. Arbitration of the shared pointer moves into the app, which is also
where Airglide puts it.

## Architecture

```
freefall-tray (one process)
 ├─ QML UI: tray menu, popover, overlay layer, confirm pill, settings
 ├─ Rust core (cxx-qt bridge)
 │   ├─ Coordinator: assistants, queues, routing, input lease
 │   ├─ Assistant ×1..3: freefall-client-core Client + its own WebSocket
 │   ├─ Shared capture: one screen stream, fanned out to every assistant
 │   ├─ Platform backends: freefall-linux / freefall-windows as libraries
 │   ├─ Voice: mic capture (push to talk), voice out playback
 │   └─ Brain supervisor: start, reuse or stop the local brain
 └─ Secret store: OS keyring for API keys
          │ ws://127.0.0.1:8765/v1/session (one connection per assistant)
          ▼
 Python brain (unchanged except the MCP control routing below)
```

- New crate `clients/tray` (`freefall-tray`) in the existing Rust
  workspace, depending on `freefall-client-core` and, by target OS, on
  `freefall-linux` or `freefall-windows` as libraries. Pin every new
  dependency exactly and build with `--locked`, like the rest of the
  workspace (`clients/deny.toml` must still pass).
- QML files live in `clients/tray/qml/`. The Rust side exposes models and
  actions to QML through cxx-qt. No business logic in QML beyond view
  state.
- The `Client` in core is synchronous (`pump(timeout)`), so each assistant
  runs on its own worker thread and posts events to the Qt thread.

### Session details

- Every assistant sends `session.create` with `client:
  "freefall-tray/<version>"` and an explicit `platform` ("linux" or
  "windows"). The explicit platform is required: `platform_of` does not
  know the name `freefall-tray`, and without it the brain would plan Mac
  shortcuts.
- Capabilities: those core already declares (`ax.query`, `ax.elements`)
  plus `voice.out` once playback exists. On Linux also `draw.visible`
  (see Capture).
- `drive_consent` is sent as true only after the consent sheet was
  accepted (see Drive consent).

## The coordinator (from Airglide's WorkerCoordinator, rebuilt in Rust)

States per assistant: idle, queued, running, waiting for approval,
waiting for input, completed, cancelled, failed.

Routing of a new request, in order:

1. Sent to a specific assistant (typed in its card, or replying to it):
   goes to that assistant. Busy: joins its queue.
2. No parallel cue and the selected assistant is free: runs there.
3. No parallel cue and it is busy: a hearing check ("can you hear me")
   is answered at once by the app without the brain; anything else joins
   its queue. Queue full (3 waiting): refused with "Already 3 requests
   waiting. Wait or say stop."
4. A parallel cue ("meanwhile", "in parallel", "at the same time", "also",
   "on the side", "separately", "/parallel", and the other phrases of
   Airglide's cue pattern, `Worker.swift` line 25): opens a new assistant
   while fewer than 3 exist, otherwise reuses the free extra assistant
   used longest ago. None free: refused with "Three assistants are
   already working. Wait for one to finish or stop one." The cue words are
   removed from the request before it is sent.
5. A free assistant is one that is not busy, has nothing queued, is not
   under the pointer, has no unsent text in its field, and shows nothing
   outside its card (a point or drawing still on screen).

Queued requests run in order when the assistant finishes. Stop on an
assistant cancels its current task and clears its queue.

Automatic close: an extra assistant (not the first) closes 5 seconds
after it completes, unless hovered or it still shows something on screen.
Hovering pauses the timer; the × closes it at once. The first assistant
never closes by itself.

Credit: these rules and the cue pattern come from Airglide
(github.com/castor639/airglide, MIT). Ported code keeps Airglide's
copyright and license text in `clients/tray/THIRD_PARTY_NOTICES.md`.

### Input lease (who may act)

- At most one assistant holds the input lease at a time. Only the holder
  gets the real input backend; every other assistant's input backend
  refuses with a `computer.input.nack` of scope `permission`.
- Drive needs the lease for the whole task. A second assistant asking for
  Drive while another holds it waits in its queue with the label "Waiting
  for the other assistant".
- Background tasks act through accessibility, not the pointer. Several
  may run at once only if they are bound to different target apps; a
  second one on the same app waits.
- Dry run and Guide never need the lease.
- The user always wins: the existing user monitor (`Client::poll_user`)
  stops the lease holder when the user moves the pointer or types, as
  today. Esc twice stops every assistant.

## Capture

- One capture stream for the whole app, shared by every assistant, so
  Wayland's screen sharing portal asks once, not once per assistant. The
  shared capture hands each assistant the same frames; each assistant's
  own frame gate decides what it sends.
- Private mode (target app only) stays per assistant, applied after the
  shared capture, through core's existing `plan_capture` and `FrameGuard`.
- The app's own windows (popover, overlay, pill) must not mislead the
  model:
  - Windows: exclude them from capture with
    `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`.
  - Linux: the portal stream cannot exclude windows. Declare
    `draw.visible` so the brain knows its own marks are in frames, keep
    the popover closed while an assistant acts, and keep the drop offset
    from the point it marks so it never covers the target.

## The look (Liquid Glass, mockup A)

Pieces, all in QML:

- **Popover** from the tray icon, 360 px wide: task field ("Ask Freefall
  anything"), mode switch (Dry run, Guide, Background, Drive), assistant
  cards (one per assistant: status, current task, queue count, Stop, ×).
  Opens with Ctrl+Space and from the tray icon.
- **Companion drop**: a small glass bead on the overlay layer. Flies to
  each command's target with the Mac app's flight (eased, slight arc), a
  pulse ring while working. With several assistants, each has its own
  drop with a small number badge.
- **Confirm pill**: summary, countdown ring, Approve and Cancel. Hover
  pauses the countdown; expiry answers No; length comes from settings
  (default 10 s, the Mac app's default, never longer than the brain's
  `countdown_s`). Announced to screen readers, as the Mac app does.
- **Say bubble** and **labels** near the drop.
- **Draw**: `point` plus `circle`, `arrow`, `highlight`, `clear`.

Glass recipe: compositor blur behind the window where available, a light
tint layer (enough for AA contrast), a 1 px inner rim highlight brighter
at the top, a slow diagonal sheen (one pass about every 8 s, paused when
the window is hidden), and a soft shadow. Light theme by default,
following the system light or dark setting with a darker tint in dark
mode.

Motion (Airglide's motion rules, applied to Freefall's own drop shape):
calm slow breathing while waiting for approval (about half the normal
amplitude), a hesitating rhythm while reconnecting or retrying, still on
error, and a size pulse that follows the mic level while listening.
Respect the system's reduce motion setting: no sheen, no breathing, short
fades only.

### Per platform

| | KDE Plasma (Wayland) | KDE Plasma (X11) | Windows 11 | Windows 10 |
|---|---|---|---|---|
| Blur | KWindowEffects blur behind | Same | Acrylic via `DWMWA_SYSTEMBACKDROP_TYPE` | Tint only, no blur (assumption: skip the undocumented API) |
| Overlay | LayerShellQt overlay layer, one per screen, input only on the pill | Override-redirect window, input region | Topmost layered window per monitor, click-through except the pill | Same |
| Tray | StatusNotifierItem (Qt) | Same | Notification area | Same |
| Hotkey | xdg-desktop-portal GlobalShortcuts (press and release) | Same, KGlobalAccel fallback | `RegisterHotKey`, plus a low-level hook for release | Same |

### Fallbacks

- No compositor blur (GNOME, some X11 setups): stronger tint, no blur.
  Must stay readable.
- No layer shell (GNOME Wayland): the overlay is disabled; the drop and
  pill show inside the popover instead, which stays open while a task
  runs. Labelled in Settings as "Floating companion unavailable on this
  desktop".

## Voice

- Push to talk: hold Ctrl+Space (tap toggles the popover; hold past 300 ms
  starts listening). Mic audio is sent as PCM16 24 kHz mono `AudioIn`
  media frames, then `input.audio.end`, the same wire path the brain
  already handles.
- Voice out: play `VoiceOut` frames when `voice.out` is declared. Mute the
  mic during playback plus a short cooldown so Freefall never hears
  itself.
- Speech goes to whichever assistant routing picks, same as typed text.

## Drive consent

- First time Drive is picked: a sheet explains in plain words what Drive
  does (moves your pointer and types for you), how to stop it (move the
  mouse, or Esc twice), and that risky steps still ask first. Accept
  stores consent in the app's settings; it can be revoked in Settings.
- Without stored consent, Drive is not selectable and the brain gets
  `drive_consent: false`.
- The headless CLI keeps refusing Drive; only the tray app unlocks it.

## Brain supervisor and settings

- On start: if something already listens on the brain port, connect to it
  (keys then come from that brain). Otherwise start the bundled brain the
  way the launchers do today (Arch: `/opt/freefall/python`, Windows: the
  MSI's `brain\` folder) and stop it on quit.
- Settings: provider, model, API key, confirm countdown, push to talk
  key, start at login, theme (system, light, dark). Keys are stored in the
  OS secret store (Secret Service, which is KWallet on Plasma; Windows
  Credential Manager) and passed to the brain the app starts as the same
  environment variables the brain reads today. Keys are never written to
  config files or logs.
- Changing provider, model or key restarts the brain the app started; a
  brain someone else started is only reconnected.

## Brain change

One, in `src/freefall/server/__init__.py` `Hub.control`: with several
sessions open, MCP control requests go to the oldest open session instead
of failing with "connect only one app for MCP control". A test covers it.
No protocol change.

## Packaging

- Arch: `freefall-git` builds and installs `freefall-tray`; new depends
  `qt6-declarative`, `layer-shell-qt`, `kwindowsystem`. The app menu entry
  opens the tray app; the terminal `freefall` command stays. Optional
  autostart via Settings (writes `~/.config/autostart`). The package test
  harness gains checks that the binary is installed and links Qt.
- Windows: the MSI adds `freefall-tray.exe` and the Qt runtime it needs
  (gathered with `windeployqt`). The Start Menu entry opens the tray app;
  `freefall` on PATH stays. Optional start at login via Settings (per user
  Run key). The Windows installer workflow gains a launch smoke test of
  the tray app.
- CI pins new actions by commit SHA, as the repo gate requires.

## Testing

- Rust unit tests for the coordinator: every routing rule above, queue
  limits and messages, cue stripping, free assistant choice, automatic
  close, input lease (Drive exclusive, Background per app, user wins).
- Integration: the tray core against a real brain with
  `FREEFALL_PROVIDER=fake:demo` and core's fake backends, three
  assistants at once, a confirm request answered both ways and by expiry.
- QML: Qt Quick Test for the confirm pill (hover pause, expiry is No),
  mode switch (Drive locked without consent), assistant cards.
- Visual: offscreen renders of popover, pill and drop in light and dark,
  checked for AA contrast of text over the glass on a busy and a plain
  background.
- Real desktops: a written checklist for the owner to run once on CachyOS
  Plasma and on Windows (tray, hotkey, blur, overlay click-through, voice,
  one Drive task with consent).

## Left to the builder

- cxx-qt and Qt versions (latest stable, pinned; Qt 6.8 or newer).
- Exact QML component structure, shader code for the sheen, and timings
  not fixed above.
- How the shared capture fans out frames inside the process.
- Whether the X11 overlay uses one window per screen or one spanning
  window.
- How Qt is installed on the Windows CI runner, as long as it is pinned.
