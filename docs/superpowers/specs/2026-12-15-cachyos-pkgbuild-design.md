# CachyOS (Arch) package for Freefall: design

## Intent
Run Freefall on CachyOS (KDE Plasma on Wayland by default) the way the macOS
build runs: one install command, the brain and the client together, every
feature the Linux client has. Phase 1 of the Windows and Linux plan; the tray
app (phase 2) comes later.

## Goals
- `makepkg -si` in one folder installs everything: the Linux client with
  Wayland capture (PipeWire), the brain, live microphone voice.
- `freefall` starts the brain on loopback if none is running, then the client
  (same behavior as the AppImage entry point).
- `freefall-brain <subcommand>` exposes the full brain CLI (doctor, run, serve,
  models, mcp, update).
- Survives Arch's rolling Python upgrades.

## Non-goals
- Publishing to the AUR (can follow once it runs on real hardware).
- A GUI or tray app (phase 2).
- Fixing Wayland runtime bugs before we see them on a real machine.

## Anti-goals
- Loosening the project's exact dependency pins to fit Arch's system Python
  packages.
- Shipping build machine paths in the package.

## Approaches considered
| Approach | Trade-off | Pick |
|---|---|---|
| Brain on a pinned standalone CPython in /opt/freefall (same pinned, checksummed tarball as the AppImage) | Bigger package; immune to Arch Python upgrades; same bytes as upstream's AppImage | **Yes** |
| Brain in a venv on system Python | Smaller; breaks on every Python minor upgrade (3.13 to 3.14) until rebuilt | No |
| Brain from Arch's python-* packages | Conflicts with the exact pins the project requires for safety | No |

## Decisions
- VCS package `freefall-git`, built from github.com/ahinks/falliingfast main.
  Launcher, desktop file live next to the PKGBUILD so any commit builds.
- Rust: Arch packaging guidelines (`cargo fetch --locked`, `--frozen`),
  `--features pipewire`. `!lto` (the cc-built PipeWire shim and CachyOS's
  -flto CFLAGS do not mix with rustc's LTO); Rust LTO stays on via the
  workspace profile.
- Python deps: the `voice` extra, wheels only, exact pins from pyproject.
  Depends on `portaudio` for the mic.
- Runtime depends: pipewire, xdg-desktop-portal, at-spi2-core, portaudio.
  Optional: the portal backend for your desktop (kde, gnome, hyprland, wlr).

## Left to the builder
- Exact optdepends wording; the smoke test harness (no Arch host here, so a
  harness runs prepare/build/package on Ubuntu with Arch's conventions).
