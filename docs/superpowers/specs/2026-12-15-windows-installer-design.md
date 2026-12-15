# Windows installer: design

## Intent
Phase 1 for Windows, matching the CachyOS package: one MSI that installs the
client, the brain (with voice) and a `freefall` command that starts the brain
and asks for a task. Built and tested on a real Windows machine (GitHub's
windows-latest runner, free on this public fork), since no Windows box is
available to the builder.

## Goals
- Double-click `Freefall-<version>-x64.msi`: Program Files, `bin\` on PATH,
  Start Menu entry, uninstall from Settings.
- `freefall`, `freefall-brain`, `freefall-windows` behave like the Linux
  package's commands.
- CI builds the MSI on every push touching Windows packaging, installs it
  silently, smoke-tests the installed commands with the fake model,
  uninstalls, and uploads the MSI as a download.

## Non-goals
- Code signing (SmartScreen will warn; needs a certificate the user buys).
- winget or a release page; tray app (phase 2); drive mode.

## Approaches for the `freefall` launcher
| Approach | Trade-off | Pick |
|---|---|---|
| Python script run by the bundled Python | Stdlib only, testable on any OS, same logic as freefall.sh | **Yes** |
| PowerShell script | Blocked by the default execution policy when run from PATH | No |
| New Rust launcher binary | Touches client code, more to review | No |

## Decisions
- Python pinned like the Linux package: python-build-standalone 3.12.16
  20261124 x86_64-pc-windows-msvc, SHA-256
  8152ff5b6c6c044ddbbaa3531dda59cb9ce5bd6cb670d4c9ac2e3ab91afa8778 (matches
  the release's SHA256SUMS). Default in build-msi.ps1; no repo variables.
- Brain installed with the `voice` extra (sounddevice's Windows wheel bundles
  PortAudio).
- MSI version `0.1.<commit count>` so each build upgrades the last.
- Per-machine install (kept from upstream).
- The MSI job moves from ci.yml to its own workflow so it runs on branch
  pushes too.
