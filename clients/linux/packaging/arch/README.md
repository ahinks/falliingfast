# Falling Fast on Arch Linux and CachyOS

One package, `freefall-git`: the tray app (Qt 6, made for KDE Plasma), the
command line client (X11 and Wayland, PipeWire capture), the brain on its own
pinned Python 3.12 under `/opt/freefall`, the live microphone extra,
launchers and app-menu entries.

## Install

```bash
git clone https://github.com/ahinks/falliingfast
cd falliingfast/clients/linux/packaging/arch
makepkg -si
```

`makepkg` clones the repo again from its `main` branch, builds the tray app
and the client with cargo, runs the client's Rust tests and loads the tray
app's UI once offscreen, installs the brain's exactly pinned dependencies
(wheels only) and asks pacman to install the result. About 325 MB installed,
most of it the brain's own Python.

On KDE Plasma (the CachyOS default) you also want `xdg-desktop-portal-kde`. It
is usually installed already; `pacman -S --needed xdg-desktop-portal-kde`
makes sure. GNOME, Hyprland and sway users: see `optdepends` in the PKGBUILD.

## First run

Open **Falling Fast** from the app menu (or run `freefall-tray`). It lives in the
system tray, opens Settings when it has no key yet, and keeps keys in KWallet
or GNOME Keyring. Tap Ctrl+Space to open it, hold it to talk; Super+Esc stops
everything. Go through [the checklist](../../../tray/CHECKLIST.md) once: it
starts with the parts that never touch your mouse.

## From a terminal

Set a key for the model you use (any provider in the main README works), then
check the setup:

```bash
export OPENROUTER_API_KEY=...
freefall-brain doctor
```

Settings live in `~/.config/freefall/config.toml`. Then:

```bash
freefall
```

It asks what to do and runs it as a dry run: it plans every click and key and
posts nothing. It keeps asking until you enter an empty line, so the window
stays open to show what happened. The app menu has it as "Falling Fast
(terminal)".

| Command | What it does |
|---|---|
| `freefall` | start the brain on 127.0.0.1:8765 (unless one runs), ask for tasks until an empty line; the brain stops with it |
| `freefall --text "..." --mode background` | act through accessibility only; pointer and keyboard untouched |
| `freefall --private firefox` | capture and read only that app (fails closed) |
| `freefall-tray` | the tray app |
| `freefall mcp` | the tools for other AIs, such as Claude Code (see the main README) |
| `freefall brain` / `freefall client ...` | run one half only |
| `freefall-brain run`, `models`, `mcp`, `doctor` | the full brain command line |
| `freefall-linux --help` | every client flag |

While the tray app runs, its brain serves the tray app alone, so `freefall`
says another one is running and sends nothing. Quit the tray app first, or
use `freefall mcp` with "Other AIs" on in its Settings.

On Wayland the first capture opens KDE's "share your screen" dialog. The stop
shortcut is registered through the desktop's global shortcuts (default
Super+Esc). Background mode refuses to start if the desktop did not bind it.

## What has run where

- Tested off Arch with `test-pkgbuild.sh --smoke` (Ubuntu 26.04 with Qt
  6.10, no display): the package builds, links PipeWire, ships no build paths,
  the tray app loads its UI, the brain and the voice extra import, `freefall`
  starts and stops the brain, reuses a running one, and reports a brain that
  cannot start.
- **Not yet run on real CachyOS or any live Wayland session.** The portal
  dialogs, KDE's stop shortcut and real capture are the first things to try.
  Run `freefall --mode guide` first, then send the output if anything fails.
- Hold to talk is in the tray app; the command line client has none.
- Drive mode (taking over the pointer) stays locked in the tray app until the
  checklist's last part passes on a real desktop, and the command line client
  always refuses it.

## Updating

```bash
cd falliingfast/clients/linux/packaging/arch
git pull
makepkg -si
```

The version is `<version>.r<commits>.g<hash>` (now 0.3.0), so each new commit on `main` is a
newer package.

## For contributors

`test-pkgbuild.sh [--source DIR] [--smoke]` runs this PKGBUILD the way makepkg
does on any Linux with cargo, clang, lld, the PipeWire headers and the Qt 6
and KDE packages the PKGBUILD lists, then checks the staged package. After
changing `freefall.sh`, `freefall-brain.sh` or a `.desktop` file, update their `sha256sums` (`updpkgsums` on Arch).
