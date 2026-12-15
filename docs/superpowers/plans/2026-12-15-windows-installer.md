# Windows Installer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** an MSI with client, brain (voice), `freefall`/`freefall-brain` on PATH and a Start Menu entry, built and smoke-tested on windows-latest.

**Architecture:** `launch.py` (stdlib) next to the bundled Python; `.cmd` shims in `bin\`; build-msi.ps1 stages; Freefall.wxs adds the shortcut; `.github/workflows/windows-installer.yml` builds, installs, smoke-tests, uninstalls, uploads.

**Tech Stack:** Python 3.12 stdlib, PowerShell 7, WiX 5.0.2, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-15-windows-installer-design.md`

## Global Constraints
- Actions pinned by commit SHA; `permissions: contents: read`; `persist-credentials: false`.
- No build paths in the MSI (existing check stays).
- Brain on 127.0.0.1 only.

## Review Focus
1. A brain already on 8765: reused, no second brain. (Task 1 test)
2. Brain fails to start: exit 1, "the brain did not start". (Task 1 test)
3. Ctrl+C while the client runs: the brain is stopped too. (Task 1 test)
4. Upgrade over an older install: MajorUpgrade replaces it. (Task 3: install twice in CI)
5. Uninstall removes PATH entry and files. (Task 3 check)

### Task 1: launch.py with tests (Linux-testable)
- Create `clients/windows/packaging/launch.py`, `clients/windows/packaging/test_launch.py`.
- `main(argv) -> int`; env `FREEFALL_CLIENT` overrides the client path (tests).
- Tests: brain+client run and brain stopped after; reuse; broken config; SIGINT to the launcher stops the brain; `--help` passes straight through without starting a brain.

### Task 2: build-msi.ps1 and Freefall.wxs
- Pinned Python default, `[voice]`, `--no-binary freefall`, `-x` tests in compileall, `bin\freefall.cmd`, `bin\freefall-brain.cmd`, `brain\launch.py`, icon from assets via the staged Pillow, version from commit count, Start Menu shortcut, ARP icon.
- Verify: PowerShell parser accepts the script (pwsh on Linux); real build in Task 3.

### Task 3: workflow
- `.github/workflows/windows-installer.yml`; remove the msi job from ci.yml.
- Build, `msiexec /i /qn`, smoke (`freefall-brain --help`, `freefall --fake --text ...`), install again (upgrade), uninstall, check PATH and files gone, upload artifact.
- Verify: actionlint and zizmor clean; the run on the fork passes.
