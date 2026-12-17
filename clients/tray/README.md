# freefall-tray

The Freefall tray app for KDE Plasma and Windows: a tray icon and a glass
popover in QML (Qt 6), with the Rust side bridged through
[cxx-qt](https://github.com/KDAB/cxx-qt). It is its own Cargo workspace,
left out of `clients/Cargo.toml`, so the other client builds never need Qt.

## Build and test

Needs Qt 6.8 or newer with Qt Quick, Qt Quick Controls, Qt Widgets, Qt Svg,
Qt TextToSpeech and Qt Multimedia, plus a C++17 compiler. On Linux also
LayerShellQt and KF6 WindowSystem, and `lld` (cxx-qt-build links with lld,
gold or mold and warns that GNU ld.bfd will likely fail). cxx-qt finds Qt through `qmake6` or `qmake` on
`PATH`, or the `QMAKE` environment variable.

From the repo root:

```
make build-tray    # release build: clients/tray/target/release/freefall-tray
make test-tray     # qmllint (warnings are errors), then the tests, offscreen
make clippy-tray   # clippy, warnings are errors
```

Packages: Arch `qt6-declarative qt6-speech qt6-multimedia qt6-shadertools
qt6-svg layer-shell-qt kwindowsystem lld`. On Windows, install Qt with the
online installer or aqtinstall (modules `qtmultimedia qtspeech
qtshadertools`), run from a shell where `qmake` is on `PATH`, and put Qt's
`bin` folder on `PATH` to run the binary.

`tests/assistants.rs` runs assistants against a real brain (`freefall
serve` with the scripted fake model) when `FREEFALL_PYTHON` names a Python
with the brain installed; `make test-tray` passes `.venv/bin/python` when
`make venv` made one. Without it those tests are skipped and say so.

`freefall-tray --self-test` loads the UI offscreen, prints `ok` and exits 0.
`freefall-tray --version` prints the version.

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
- `src/platform_flags.rs`: Drive stays locked per platform until its
  real-desktop checks pass.
- `qml/`: the UI, compiled into the binary as the `org.freefall.tray` module.

Ported code from Airglide keeps its MIT notice in `THIRD_PARTY_NOTICES.md`.
