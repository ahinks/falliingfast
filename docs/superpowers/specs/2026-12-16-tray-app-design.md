# Freefall tray app for KDE Plasma and Windows: design

Status: reviewed, awaiting the owner's approval. Project 1 of 3 in the "best of both worlds" plan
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
2. Two glass looks from the mockups
   (artifact 9f985505-351b-4d1a-9baf-cd62ae52cf4b): **Liquid Glass**
   (mockup A, `Main.dc.html`: clear frosted glass, bright rim highlight,
   slow sheen, soft depth) and **Smoked glass** (mockup C,
   `Smoke.dc.html`: dark tinted blur, hairline rim, deep shadow, warm
   accent glow). The owner asked for both.
3. Parallel assistants: up to 3 at once, a queue of up to 3 waiting
   requests per assistant, "meanwhile" to start one alongside, automatic
   close a few seconds after an extra assistant finishes.
4. Companion parity with the Mac app for the basics: point, the four v1
   draw lines (`circle`, `arrow`, `highlight`, `clear`), say, confirm,
   labels, task updates, stop. The Rust core rejects the four v1 lines
   today (`clients/core/src/lines.rs`, "unknown verb"); this project adds
   them to core as lines that post no input, which also fixes the
   headless clients' `bad_command` answers.
5. Voice in by push to talk, and spoken replies: the app reads `say` text
   aloud on the device, as the Mac app does (`app/Sources/FreefallClient/Speech.swift`).
6. Drive mode behind a one time consent and the confirm pill.
7. Shipped in the Arch `freefall-git` PKGBUILD and the Windows MSI.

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
- The Linux AppImage. It stays a terminal client for now; adding Qt to it
  is a later step.
- Live mode's streamed agent voice (`VoiceOut` frames are only sent in
  Live mode).
- Running or bundling a Dexter-1 server. The tray only points the brain's
  existing pointer lane at a server the owner runs (see Pointer model).
  Whether the owner's Ryzen AI Max+ 395 box is fast enough is a separate
  speed test.
- The ChatGPT app as an MCP client. It only reaches servers on the public
  internet, and exposing desktop control there is not acceptable. Codex CLI
  (local MCP) is covered.

## Anti-goals (a failure even if it works)

- Any path where an assistant posts input without the user having chosen
  that mode, or where two assistants move the pointer or type at once.
- A Wayland screen sharing or window prompt that repeats for something the
  user already allowed. The full screen stream is asked for once; each
  app for Background or Private mode is asked for once, then remembered.
- A countdown that approves by itself. Expiry always means No.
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
 │   ├─ Shared capture: one full screen stream, one stream per bound app
 │   ├─ Platform backends: freefall-linux / freefall-windows as libraries
 │   ├─ Voice: push to talk mic capture, spoken replies (TextToSpeech)
 │   └─ Brain supervisor: start, reuse or stop the local brain
 └─ Secret store: OS keyring for API keys
          │ ws://127.0.0.1:8765/v1/session (one connection per assistant)
          ▼
 Python brain (two small changes, see Brain changes)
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
- Core answers `confirm.request` at once from a fixed policy today
  (`clients/core/src/session.rs`, `ConfirmPolicy`). This project adds an
  asking policy: core hands the request to the app and sends
  `confirm.reply` when the pill is answered or expires. Headless clients
  keep the fixed policy.

### Session details

- Every assistant sends `session.create` with `client:
  "freefall-tray/<version>"` and an explicit `platform` ("linux" or
  "windows"). The explicit platform is required: `platform_of` does not
  know the name `freefall-tray`, and without it the brain would plan Mac
  shortcuts.
- Capabilities: those core already declares (`ax.query`, `ax.elements`).
  No `draw`, `draw.visible`, `live` or `voice.out` in this project.
- `drive_consent` is sent as true only after the consent sheet was
  accepted (see Drive consent).

## The coordinator (from Airglide's WorkerCoordinator, rebuilt in Rust)

States per assistant: idle, queued, running, waiting for approval,
waiting for input, completed, cancelled, failed.

Routing of a new request, in order:

1. Sent to a specific assistant (typed in its card, or replying to it):
   goes to that assistant. Busy: joins its queue. A hearing check is the
   exception: it is answered at once, as in rule 3, and never queues.
2. No parallel cue and the selected assistant is free: runs there.
3. No parallel cue and it is busy: a hearing check ("can you hear me")
   is answered at once by the app without the brain; anything else joins
   its queue. Queue full (3 waiting): refused with "Already 3 requests
   waiting. Wait or say stop."
4. A parallel cue ("meanwhile", "in parallel", "at the same time", "also",
   "on the side", "separately", "/parallel", and the other phrases of
   Airglide's cue pattern, `Worker.swift` line 25, except "in the
   background", which here would be confused with Background mode): opens a new assistant
   while fewer than 3 exist, otherwise reuses the free extra assistant
   used longest ago. None free: refused with "Three assistants are
   already working. Wait for one to finish or stop one." The cue words are
   removed from the request before it is sent.
5. A free assistant is one that is not busy, has nothing queued, is not
   under the pointer, has no unsent text in its field, and shows nothing
   outside its card (a point or drawing still on screen).

Queued requests run in order when the assistant finishes. Stop on an
assistant cancels its current task and clears its queue.

Modes are per assistant. The popover's mode switch sets the mode of the
selected assistant and of any assistant opened next. The brain fixes a
session's mode at `session.create` and has no event to change it, so
changing the mode of an idle assistant reopens that one assistant's
session (its earlier history goes; the others are untouched). A busy
assistant keeps its mode until its task ends; a queued request that needs
another mode waits for that. Words never change the mode.

Automatic close: an extra assistant (not the first) closes 5 seconds
after it completes or is stopped, unless hovered or it still shows something on screen.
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
- The user always wins. On Windows and X11 the existing user monitor
  (`Client::poll_user`) stops the lease holder when the user moves the
  pointer or types, and Esc twice stops every assistant.
- Wayland hides global keys and the pointer from apps
  (`clients/linux/src/monitor.rs`). Owner's decision: Drive is allowed on
  Wayland with these safeguards:
  - Pointer takeover through the screen stream's cursor data (portal
    ScreenCast cursor mode "metadata"): a cursor position that differs
    from where Drive last put it by more than 24 px stops the lease holder.
    Assumption, to be proven on a real Plasma desktop before Drive is
    enabled there.
  - The GlobalShortcuts stop key (Super+Esc, as the Linux client binds
    today) stops every assistant.
  - Risky steps still ask through the pill.
  - Typing does not stop Drive on Wayland. The consent sheet says so.

## Capture

Private mode is enforced when frames are grabbed, from the target app's
own windows (`clients/core/src/privacy.rs`, `backend.rs`; X11 window
pixmaps, Windows per-window capture, a Wayland window-source stream). It
cannot be applied to a full screen frame afterwards. So capture comes in
two kinds:

- **Full screen**, one stream for the whole app, shared by every
  assistant in Dry run, Guide or Drive. On Wayland the screen sharing
  portal asks once.
- **Per app**, one stream per bound target app, shared by every assistant
  bound to that app (Background mode, and any mode in Private). The
  popover gets a target app picker for these. Owner's decision for
  Wayland: KDE's window picker appears the first time an app is picked,
  and the choice is remembered with the portal's restore token
  (persist mode "persistent"). Assumption: Plasma honours restore tokens
  for window sources; to be tested on the real desktop.
- Drive on Wayland needs the RemoteDesktop portal in the same portal
  session as the screen stream (`clients/linux/src/portal.rs`). The app
  starts with ScreenCast only. The first time Drive is picked it reopens
  the shared session with RemoteDesktop too (one more prompt, once) and
  keeps that choice with its restore token.

The app's own windows (popover, overlay, pill):

- Windows: excluded from capture with
  `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`.
- Linux: portal streams cannot exclude windows, and the brain only uses
  `draw.visible` together with full `draw`, which is out of scope. So the
  marks are in frames without the brain being told. Mitigations: the
  popover closes while an assistant acts, the drop stays small and offset
  from the point it marks, and drawings clear when a task ends. A brain
  prompt note for this case is left for the `draw` project.

## The looks (Liquid Glass, mockup A; Smoked glass, mockup C)

Pieces, all in QML:

- **Popover** from the tray icon, 360 px wide: task field ("Ask Freefall
  anything"), mode switch (Dry run, Guide, Background, Drive), target app
  picker (shown for Background and Private), assistant cards (one per assistant: status, current task, queue count, Stop, ×).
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

Both looks share the structure: compositor blur behind the window where
available, a tint layer (enough for AA contrast), a 1 px inner rim, and a
shadow. They differ in tokens:

| Token | Liquid Glass (A) | Smoked glass (C) |
|---|---|---|
| Tint | light, high clarity | `rgba(16..28, 17..29, 24..38, 0.55..0.6)` |
| Blur behind | strong, bright | 30 to 40 px, saturation 170 to 180 % |
| Rim | 1 px, bright, brighter at the top | 1 px hairline `rgba(255,255,255,0.08..0.14)` |
| Shadow | soft | deep `0 24px 60px rgba(0,0,0,0.55)` |
| Text | dark | `#f4f4f7`, secondary `#b9bbc8` |
| Accent | deep purple `#6d28d9` (marks `#7c3aed`) | violet `#a78bfa` (marks `#8b5cf6`, fills `#7c3aed`) |
| Motion | slow diagonal sheen (one pass about every 8 s) | soft glow and shimmer, same pace |

Exact light values for Liquid Glass come from `Main.dc.html`; exact dark
values from `Smoke.dc.html`. Animations pause when the window is hidden.

Accent (owner decision, after the Task 11 renders): one deep purple in both
looks replaces the orange; amber stays for waiting, red for stop and errors.

Readability floor (owner decision, after the Task 10 renders): AA text
contrast must hold over any wallpaper, including pure white or black, so a
separate floor layer sits under the tint. Without blur behind (TintOnly:
no compositor blur, or the platform refuses it) the floor is strong enough
on its own (about 0.69 opaque for Liquid Glass and 0.82 for Smoked, as
rendered in Task 10). **With blur behind (KWin or Acrylic) the glass is
clearer**: the floor drops to the least value that still passes 4.5:1
over a blurred worst-case wallpaper, with the sheen at its peak. The
contrast check measures both cases. Task 12 switches the floor when it
knows the blur kind.

Choosing the look (Settings, "Look"): **Follow system** (default: light
mode uses Liquid Glass, dark mode uses Smoked glass), **Liquid Glass**,
or **Smoked glass**. The change applies at once to the popover, overlay,
pill and consent sheet, without a restart.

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
| Hotkey | xdg-desktop-portal GlobalShortcuts (press and release), in the same binding as the stop key | Same, KGlobalAccel fallback | `RegisterHotKey`, plus a low-level hook for release | Same |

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
  media frames, then `input.audio.end`.
- Today the brain transcribes and starts the task itself, never returns
  the words, and refuses while busy (`src/freefall/server/session.py`,
  `listen`). The app needs the words to route speech like typed text
  (cues, queue, hearing check, "stop"). So this project adds one optional
  field to the protocol: `input.audio.end` with `transcribe_only: true`
  makes the brain transcribe, send the text back as a final
  `live.transcript`, and start nothing, even while busy. Additive and
  backwards compatible; the JSON spec, the Rust and Swift protocol types
  and the spec tests change with it. The app then routes the text exactly
  like typed text. The brain's configured speech-to-text is used, so the
  privacy rules for voice stay where they are.
- Spoken replies: `say` text is read aloud on the device with Qt
  TextToSpeech (speech-dispatcher on Linux, the system voice on Windows),
  like the Mac app. Only the selected assistant speaks; others show their
  bubble. The mic is muted while it speaks plus a short cooldown, so
  Freefall never hears itself. A setting turns speech off.

## Drive consent

- First time Drive is picked: a sheet explains in plain words what Drive
  does (moves your pointer and types for you), how to stop it (Windows and
  X11: move the mouse, type, or Esc twice; Wayland: move the mouse or
  press Super+Esc, and typing does not stop it), and that risky steps
  still ask first. Accept
  stores consent in the app's settings; it can be revoked in Settings.
- Without stored consent, Drive is not selectable and the brain gets
  `drive_consent: false`.
- The headless CLI keeps refusing Drive; only the tray app unlocks it.
- `TODO(drive)` in `clients/core/src/runner.rs` also asks for the Drive
  fixes from upstream review #55 to be run on a real Windows desktop. Those
  checks are part of the owner's real-desktop checklist, and Drive ships
  enabled only after they pass (on Windows) and the cursor takeover is
  proven (on Wayland). Until then Drive stays locked on that platform.

## Brain supervisor and settings

- On start: if something already listens on the brain port, connect to it
  (keys then come from that brain). Otherwise start the bundled brain the
  way the launchers do today (Arch: `/opt/freefall/python`, Windows: the
  MSI's `brain\` folder) and stop it on quit.
- Settings: provider, model, API key, confirm countdown, push to talk
  key, start at login, look (follow system, Liquid Glass, Smoked glass),
  local model server, pointer model, Other AIs. Keys are stored in the
  OS secret store (Secret Service, which is KWallet on Plasma; Windows
  Credential Manager) and passed to the brain the app starts as the same
  environment variables the brain reads today. Keys are never written to
  config files or logs.
- Changing provider, model or key restarts the brain the app started; a
  brain someone else started is only reconnected.

### Providers and local models

- The provider list matches the Mac app (`app/Sources/FreefallCore/BrainLaunch.swift`):
  OpenRouter, OpenAI, Anthropic, Gemini, DeepSeek, Local, ChatGPT plan,
  Demo, with the same default models and key hints.
- **Local** needs no key, so a missing key never blocks it. Settings shows
  a server kind (Ollama, LM Studio, vLLM, OpenAI-compatible; vendors
  `ollama`, `lmstudio`, `vllm`, `openai-compatible`) and an address. An
  empty address uses the brain's default for that vendor; a filled one is
  passed as `FREEFALL_<VENDOR>_BASE_URL` (the brain's existing variable).
- The brain already refuses plain `http://` to a non-loopback host (keys
  and screenshots would cross the network unencrypted). Settings mirrors
  that before restarting the brain: such an address shows "Screenshots
  would cross your network unencrypted. Use https, an SSH tunnel, or allow
  it below." and a switch "Allow unencrypted on my network" (off by
  default) that sets `FREEFALL_ALLOW_CLEARTEXT_BASE_URL=1` for the brain
  the app starts. Addresses with a user name or password are refused, as
  the brain does.
- Assumption: the owner's local model box may be on another machine on
  the network (the Ryzen box at home), which is why the remote case gets
  copy instead of a silent failure.

### Pointer model (Dexter-1)

- The brain already has an optional pointer lane (`src/freefall/point/`,
  README "Pointer lane"): the planner writes `point "<instruction>"` and a
  Dexter-1 server finds the target; its clicks go through the same safety
  gate and modes. In Background mode it moves a virtual cursor, never the
  real one. It only sees the target app's frames, so it works in Private
  mode only (the brain enforces this).
- Settings, "Pointer model": **Auto** (default), Off, or one fixed server.
  Servers are a short list the owner keeps (address, optional key in the
  keyring under `FREEFALL_DEXTER_KEY` per server, and the same
  unencrypted-network switch as Local, `FREEFALL_DEXTER_ALLOW_CLEARTEXT=1`).
  A loopback server (`ws://127.0.0.1:8770/ws`) is always a candidate, so a
  PC that runs Dexter itself needs no entry.
- **Auto** makes the app work on any device. It times one step on every
  candidate and uses the fastest one under 700 ms per step (the point where
  Dexter's own card says quality drops; tunable). If none qualifies, the
  pointer lane stays off and the planner aims its own clicks, which works
  everywhere and only costs more tokens. Settings shows the outcome in one
  line: "Using home-box, 180 ms per step" or "Off: no Dexter fast enough
  (this PC 9.8 s). Normal clicking is used."
- When Auto runs: at start, when the server list changes, and after the
  chosen server fails (then it moves to the next candidate, then off).
  Choosing a server sets `FREEFALL_POINTER=dexter` and `FREEFALL_DEXTER_URL`
  for the brain the app starts; the restart waits until no assistant is
  running.
- Timing one step needs a brain addition (brain change 3): `freefall
  pointer-time --url URL` sends one synthetic blank frame (no screen
  content) and prints `{"ms": <round trip>}` as JSON, or an error line. Key
  from `FREEFALL_DEXTER_KEY` in the environment, never an argument.
- Measured in this project (owner request "Dexter on any device"): on a
  plain 4-core CPU one Dexter step took 9 to 11 s, about 70 times its
  trained 133 ms. CPU-only machines therefore get Dexter through a faster
  server (the owner's Ryzen AI Max+ 395 box over Tailscale or an SSH
  tunnel) or fall back to normal clicking. Running Dexter fast on Intel
  graphics or NPUs is a separate project (OpenVINO port).
- A "Test now" button reruns Auto and shows each candidate's time.
- Copy under the switch: "Works in Private mode. Frames of the chosen app
  go to this server."

### Other AIs (MCP)

- `freefall mcp` already exists (stdio, and HTTP with a bearer token). Over
  stdio it connects to whichever brain is running (Unix control socket on
  Linux; loopback port plus token file on Windows) and starts its own only
  when none is. With the tray open, another AI therefore drives the tray's
  oldest assistant (brain change 1 below), and its points, ink and confirm
  pills show in the tray like any other task, behind the same safety gate.
- Settings, "Other AIs": copy buttons for Claude Code
  (`claude mcp add freefall -- freefall mcp`), Codex (`~/.codex/config.toml`
  block) and Cursor (`.cursor/mcp.json`), exactly as the README shows. The
  path is the installed `freefall` (`/usr/bin/freefall`, or the MSI's
  `bin\freefall.exe` full path on Windows).
- An optional switch "HTTP server for other apps" (off by default) runs
  `freefall mcp --http 127.0.0.1:8766` as a child of the tray, loopback
  only, with `FREEFALL_MCP_TOKEN` set to 64 hex characters from the OS
  random source, kept in the OS keyring (account `FREEFALL_MCP_TOKEN`),
  never in the settings file or logs. Settings shows the URL, a copy button
  for the `Authorization: Bearer` header, and "New token" (restarts the
  child). If port 8766 is taken, the switch turns back off with "Port 8766
  is in use by another program."
- The tray stops the child on quit and when the switch goes off.

### Saving tokens (owner request, ideas from OpenDive)

OpenDive (github.com/elreco/opendive, MIT, at 59ac2ae) showed three ideas
worth having. Freefall reimplements them; no OpenDive code is copied, and
`clients/tray/THIRD_PARTY_NOTICES.md` credits the ideas.

1. **Instant commands.** The brain already matches a small grammar before
   any model call (`src/freefall/instant.py`: open, scroll, page, tabs,
   zoom, press, click, type, again). The tray inherits it. Additions:
   - Saved workflows (brain change 4): `save workflow <name> [<steps>]`,
     `run workflow <name> [with <value> | <json>]`, `list workflows`,
     `delete workflow <name>`. A workflow is a JSON array of at most 8
     instant steps, plus `wait` (400 ms), `wait for <name>` (an accessible
     control with that name appears, up to 4 s), `click <name>` (looked up
     again by accessible name just before the click) and `expect <name>`
     (checked once). `{{field}}` fills typed values, which stay literal.
     A failed check stops the rest; completed steps stay. Every step runs
     through the safety gate and the session's mode like any model line.
     Stored as `~/.freefall/workflows.json` (names and step templates only).
   - The tray marks a request that ran without a model with an "Instant"
     badge.
2. **Activity and cost.** The brain adds an optional `usage` object to
   `task.updated` (brain change 5): `model_calls`, `input_tokens`,
   `output_tokens`, `cost_usd` (only when the provider reports it, as
   OpenRouter does; never estimated from a price table), `elapsed_ms`,
   `instant` (true when no model ran) and `pointer` (`dexter`, `vlm` or
   absent). Missing numbers stay missing. The popover's Activity view keeps
   the last 50 requests in memory: title, steps, time, tokens, cost if
   known, and the badges Instant, Dexter or Local pointer. Clear and quit
   discard it.
3. **One-shot local pointer** (brain change 6): a second pointer kind,
   `pointer = "vlm:<vendor>:<model>"`, for example
   `vlm:ollama:qwen3-vl:2b-instruct`. For `point "<instruction>"` it sends
   the target app's newest frame to that local vision model once, asks for
   one coordinate pair as JSON, and returns a single click (or move) line
   through the safety gate. Same privacy rules as Dexter (Private mode
   only, loopback or https, the unencrypted-network switch). Unlike Dexter
   it needs no 133 ms loop, so 1 to 3 s per click on a CPU, NPU or
   integrated GPU is usable. OpenDive's own test put Qwen3-VL 2B on Ollama
   at about 1.1 s with 7 of 7 targets hit (their hardware, not measured
   here).

Auto pointer tiers (extends Pointer model): (1) a Dexter candidate under
700 ms per step; else (2) the local one-shot pointer if a vision model is
set up and one point takes under 3 s; else (3) off, and the planner aims
its own clicks. `freefall pointer-time` times both kinds.

### Local engines from the tray (owner request)

Settings, "Local engines", installs and removes engines the owner picks;
nothing is downloaded without that click.
- **Dexter-1 (download):** a managed environment under the app's data
  folder: dexter-server at a pinned commit, the PyTorch build that matches
  the hardware (CUDA on NVIDIA, ROCm on AMD Linux, CPU otherwise) and the
  weights at a pinned revision (4.4 GB, sha256 checked). The tray starts it
  on `ws://127.0.0.1:8770/ws` only when Auto chooses it and stops it on
  quit. Right after install it times one step and says plainly if this PC
  is too slow (measured here: 9 to 11 s per step on a 4-core CPU), offering
  removal. Running Dexter on Intel or AMD NPUs is the separate OpenVINO
  project.
- **Small pointer model:** if Ollama is installed, one click runs
  `ollama pull qwen3-vl:2b-instruct` and sets the pointer to it; without
  Ollama, Settings links to its download page.
- Local planners (Ollama, LM Studio, vLLM, OpenAI-compatible) stay as in
  "Providers and local models".
- Every download shows its size first, can be cancelled, and is verified
  before use. Telemetry of bundled third-party runtimes is switched off.

## Brain changes

1. `src/freefall/server/__init__.py` `Hub.control`: with several sessions
   open, MCP control requests go to the oldest open session instead of
   failing with "connect only one app for MCP control".
2. `transcribe_only` on `input.audio.end` (see Voice).
3. `freefall pointer-time --url URL`: times one Dexter step with a
   synthetic blank frame for the tray's Auto pointer mode (see Pointer
   model).
4. Saved workflows in the instant grammar (see Saving tokens).
5. Optional `usage` on `task.updated` (protocol spec, Rust core and the
   Swift text check updated together).
6. The one-shot `vlm:` pointer, and `pointer-time` for it.

All with tests.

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
- CI scope: the tray crate is left out of the workspace's default members,
  so the existing `cargo clippy/test --workspace` jobs on macOS and the
  macOS to Windows cross-check keep working without Qt. New jobs build and
  test it on Linux (with Qt 6) and on Windows (Qt installed and pinned).

## Testing

- Rust unit tests for the coordinator: every routing rule above, queue
  limits and messages, cue stripping, free assistant choice, automatic
  close, input lease (Drive exclusive, Background per app, user wins).
- Integration: the tray core against a real brain with
  `FREEFALL_PROVIDER=fake:demo` and core's fake backends, three
  assistants at once, a confirm request answered both ways and by expiry.
- QML: Qt Quick Test for the confirm pill (hover pause, expiry is No),
  mode switch (Drive locked without consent), assistant cards.
- Visual: offscreen renders of popover, pill and drop in both looks,
  checked for AA contrast of text over the glass on a busy and a plain
  background.
- Real desktops: a written checklist for the owner to run once on CachyOS
  Plasma and on Windows (tray, hotkey, blur, overlay click-through, voice,
  window picker remembered, one Drive task with consent, cursor takeover
  on Wayland, and the #55 Drive checks on Windows).

## Left to the builder

- cxx-qt and Qt versions (latest stable, pinned; Qt 6.8 or newer).
- Exact QML component structure, shader code for the sheen, and timings
  not fixed above.
- How the shared capture fans out frames inside the process.
- Whether the X11 overlay uses one window per screen or one spanning
  window.
- How Qt is installed on the Windows CI runner, as long as it is pinned.
