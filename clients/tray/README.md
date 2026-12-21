# Falling Fast tray app (`freefall-tray`)

The Falling Fast tray app for KDE Plasma and Windows: a tray icon, a glass
popover and a companion overlay (drops, confirm pill, bubbles, ink) in QML
(Qt 6), with the Rust side bridged through
[cxx-qt](https://github.com/KDAB/cxx-qt). It is its own Cargo workspace,
left out of `clients/Cargo.toml`, so the other client builds never need Qt.

## Build and test

Needs Qt 6.8 or newer with Qt Quick, Qt Quick Controls, Qt Widgets, Qt Svg,
Qt TextToSpeech and Qt Multimedia, plus a C++17 compiler; the build runs Qt
Shader Tools' `qsb` for the glass's sheen. On Linux also
LayerShellQt (the overlay's layer on Wayland; found in `/usr/include`, or
set `LAYER_SHELL_QT_INCLUDE`, empty to build without it), KF6 WindowSystem
(KWin's blur behind the glass and activation tokens; found in
`/usr/include/KF6/KWindowSystem`, or set `KWINDOWSYSTEM_INCLUDE`, empty to
build without it), libpipewire and clang (Wayland capture, freefall-linux's
`pipewire` feature), and `lld` (cxx-qt-build links with lld,
gold or mold and warns that GNU ld.bfd will likely fail). `FREEFALL_REQUIRE_KDE=1`
makes the build fail without LayerShellQt or KF6 WindowSystem instead of
leaving out the floating companion and the blur (CI sets it). cxx-qt finds Qt through `qmake6` or `qmake` on
`PATH`, or the `QMAKE` environment variable.

From the repo root:

```
make build-tray    # release build: clients/tray/target/release/freefall-tray
make test-tray     # build, qmllint (warnings are errors), the QML tests, then the tests, offscreen
make clippy-tray   # clippy, warnings are errors
```

Packages: Arch `qt6-declarative qt6-speech qt6-multimedia qt6-shadertools
qt6-svg layer-shell-qt kwindowsystem pipewire clang lld`. On Windows, install Qt with the
online installer or aqtinstall (modules `qtmultimedia qtspeech
qtshadertools`), run from a shell where `qmake` is on `PATH`, and put Qt's
`bin` folder on `PATH` to run the binary.

`tests/assistants.rs` runs assistants against a real brain (`freefall
serve` with the scripted fake model) when `FREEFALL_PYTHON` names a Python
with the brain installed; `make test-tray` passes `.venv/bin/python` when
`make venv` made one. Without it those tests are skipped and say so.

`freefall-tray` runs the app: it reuses a brain listening on port 8765 or
starts the bundled one (keys from the OS keyring), then the assistants with
the desktop's own capture, accessibility and input, and binds push to talk
(Ctrl+Space: a tap opens the popover, a hold listens) and the stop key
(Super+Esc) through the GlobalShortcuts portal (KDE asks once), X11 key
grabs, or RegisterHotKey on Windows. `freefall-tray --fake` runs it with
core's fake backends (a fixture frame, no input). `freefall-tray
--self-test` loads the UI offscreen (no brain, no global keys), prints what
the desktop offers on stderr and `ok` on stdout, and exits 0.
`freefall-tray --version` prints the version. `freefall-tray --render
<popover|overlay> <light|dark> <background.png> <out.png>` renders the
popover, or the overlay's drops, pill, bubbles and ink, offscreen in one look
over a background (used by the contrast check below).

The QML tests (`qml/tests/tst_*.qml`) run with Qt's `qmltestrunner`. The
contrast check (`tests/looks.rs`, `scripts/contrast.py`, Python standard
library only) renders the popover and the overlay in both looks over
`tests/backgrounds/busy.png` (pure white, pure black, saturated tiles,
stripes) and `plain.png`, and fails if any text run is under 4.5:1 against
any pixel behind it. With `--blur` it checks the popover's lighter floor
for when KWin or Acrylic blurs behind it, over the same backgrounds blurred
as the desktop roughly does (`tests/backgrounds/*-blurred.png`, drawn by
`scripts/blur.py`: a 6 px Gaussian, about KWin's default). `make test-tray`
runs both. `scripts/contrast.py --bin <freefall-tray> --keep DIR` keeps the
renders. Text needs a font: offscreen runs use the system's
(Arch `ttf-dejavu` in CI).

The glass's drop shadows are pictures drawn ahead of time by
`scripts/shadows.py` from the look's shadow values (`qml/shadows/`); run it
after changing a shadow and copy the numbers it prints into `Theme.qml`
(the tests check both).

Local runs for this repo used an Ubuntu 26.04 chroot (Qt 6.10.2), since
Ubuntu 24.04 ships Qt 6.4. CI builds on Arch Linux and Windows
(`tray-linux`, `tray-windows` in `.github/workflows/ci.yml`).

## Layout

- `src/main.rs`: arguments, the Qt application and the QML engine.
- `src/lib.rs`: the rest, which the tests use. Without Qt: `coordinator.rs`
  (routing, queues, automatic close), `cue.rs`, `lease.rs` (who may post
  input), `capture.rs` (one stream for the full screen and one per bound
  app, one grab per tick) and `assistant.rs` (one brain session per
  assistant on its own thread; stops, reconnects, task generations).
- `src/app.rs`, `src/app.cpp`: the application object, a `QApplication`, so
  the QML tray icon and its menu fall back to `QSystemTrayIcon` and `QMenu`
  where the platform has no native ones.
- `src/ui.rs`: the popover's side of the core (`Assistants`: routing to
  cards, sessions per mode, the input lease, refusals) and the QObject QML
  binds to (`AssistantsModel`). It starts its assistants through
  `ui::install`, which `main` calls with `launch::launch`; without it (the
  self-test, renders) the popover shows "Brain disconnected".
- `src/overlay.rs`, `src/overlay.cpp`: where the drop, pill and ink go
  (frame pixels to global points to a screen, `to_screen`) and the overlay's
  windows per platform (`OverlayHost`: a LayerShellQt `overlay` layer on
  Wayland, override-redirect on X11, `WDA_EXCLUDEFROMCAPTURE` on Windows).
- `src/platform/`: the desktop under the app, decisions pure and tested
  (blur kind, tap or hold, where the companion shows, reduce motion), with
  `linux.rs` and `windows.rs` asking the system through freefall-linux and
  freefall-windows (global keys, capture, accessibility, input, the app
  list). `src/desktop.rs`, `src/desktop.cpp`: the `Desktop` QObject QML binds
  to (KWindowEffects blur, activation tokens, window handles).
- `src/launch.rs`: how the app starts its assistants (`ui::install`): the
  brain, one capture stream per kind on its own thread (closed after a
  minute without a task), one OS input behind the lease, each session's own
  accessibility. On Wayland (`platform/linux.rs`, `Portal`) each stream's
  portal session reopens with its restore token, and once Drive is picked
  the full screen's session carries RemoteDesktop for Drive.
- `src/takeover.rs`: the user takes the pointer back from Drive on Wayland:
  the stream's cursor more than 24 px from where Drive put it stops the
  Drive lease holder.
- `src/platform_flags.rs`: Drive stays locked per platform until its
  real-desktop checks pass. Where it is unlocked, `ConsentSheet.qml` asks
  the first time Drive is picked.
- `qml/`: the UI, compiled into the binary as the `org.freefall.tray` module.
  `Theme.qml` holds both looks (Liquid Glass, Smoked glass) as tokens;
  `Glass.qml` is the slab (shadow, tint, sheen in `shaders/sheen.frag`,
  rim); `Popover.qml`, `ModeSwitch.qml`, `TargetPicker.qml`,
  `AssistantCard.qml` and `CardButton.qml` build the popover from it.
  `Overlay.qml` is the companion overlay: a click-through window per screen
  with `Drop.qml` (flight, motion states, number), `SayBubble.qml` and
  `Ink.qml`, and a window per `ConfirmPill.qml`, the only part that takes
  input. `Render.qml` is the `--render` scene.

Ported code from Airglide keeps its MIT notice in `THIRD_PARTY_NOTICES.md`.
