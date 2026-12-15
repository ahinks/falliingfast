# CachyOS PKGBUILD Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `makepkg -si` on CachyOS installs `freefall-git`: the Linux client (PipeWire on), the brain with voice on a pinned standalone CPython, launchers and a desktop entry.

**Architecture:** AUR-style folder `clients/linux/packaging/arch/` (PKGBUILD, `freefall.sh` launcher, `freefall-brain.sh`, `freefall.desktop`). The PKGBUILD clones the fork, builds the client with cargo, installs the brain into the standalone CPython, stages it under /opt/freefall. A bash harness runs the PKGBUILD's functions off-Arch so it is tested here.

**Tech Stack:** makepkg/PKGBUILD (bash), cargo, python-build-standalone 3.12.16, pip (wheels only).

**Spec:** `docs/superpowers/specs/2026-12-15-cachyos-pkgbuild-design.md`

## Global Constraints
- Every download pinned with SHA-256 (CPython tarball: same URL and sum as `build-appimage.sh`).
- `cargo build --frozen --release --features pipewire`; `cargo fetch --locked` in prepare().
- Python deps: exact pins from pyproject, `--only-binary ':all:'`, extra `voice`.
- No `$srcdir` or `$HOME` path in any installed file.
- Brain binds 127.0.0.1 only.
- `options=('!lto' '!debug')`.

## Review Focus
1. A brain already listening on 8765: `freefall` must reuse it, not start a second one. (Task 2 test)
2. The brain fails to start: `freefall` exits non-zero with "the brain did not start", no orphan process. (Task 2 test)
3. Bytecode can't be written under /opt at runtime: package ships compiled .pyc. (Task 1 assert)
4. Arch upgrades system Python: nothing under /opt/freefall links to /usr/lib/libpython. (Task 1 assert)
5. `freefall-brain doctor` works from any cwd with no repo present. (Task 2 test)

---

### Task 1: PKGBUILD and the off-Arch harness

**Files:**
- Create: `clients/linux/packaging/arch/PKGBUILD`, `freefall.desktop`
- Create: `clients/linux/packaging/arch/test-pkgbuild.sh` (harness)

**Interfaces:**
- Produces: installed layout `/usr/bin/freefall`, `/usr/bin/freefall-brain`, `/usr/bin/freefall-linux`, `/opt/freefall/python/bin/python3`, `/usr/share/applications/freefall.desktop`, `/usr/share/icons/hicolor/scalable/apps/freefall.svg`, `/usr/share/licenses/freefall-git/LICENSE`.
- Harness: `test-pkgbuild.sh [--source DIR]` sources PKGBUILD, fetches + checks sources itself, runs prepare/build/package with `srcdir`/`pkgdir` in a scratch dir, then asserts.

- [ ] Write harness asserts: each layout path exists and is executable where needed; `grep -rF "$srcdir"` in pkgdir finds nothing; at least one `.pyc` under site-packages/freefall; `python3 -c "import freefall, sounddevice"` imports from pkgdir python (sounddevice import may need portaudio: install libportaudio2 here); `freefall-linux --help` prints usage; `ldd` of freefall-linux shows libpipewire.
- [ ] Run harness: fails (no PKGBUILD).
- [ ] Write PKGBUILD per constraints; pkgver `0.1.0.r<count>.g<short>`.
- [ ] Run harness: passes. Run `bash -n` and shellcheck on PKGBUILD.
- [ ] Commit.

### Task 2: launchers and the smoke test

**Files:**
- Create: `clients/linux/packaging/arch/freefall.sh`, `freefall-brain.sh`
- Modify: `test-pkgbuild.sh` (smoke stage)

- [ ] Smoke tests in harness (install pkgdir into / in a throwaway container only with `--install`): with `FREEFALL_PROVIDER=fake:demo FREEFALL_DECIDER=fake FREEFALL_STT=fake:search`, `freefall --fake --text "show me a dry run" --seconds 5` exits 0 and the brain stops afterwards; with a listener already on 8765, `freefall client` path is used and no second brain starts; `freefall-brain doctor` runs from `/`; a broken brain (FREEFALL_PROVIDER=nope) gives "the brain did not start" and exit 1.
- [ ] Run: fails.
- [ ] Write launchers (AppRun behavior, paths fixed to /opt/freefall and /usr/bin).
- [ ] Run: passes. Commit.

### Task 3: docs
- [ ] `clients/linux/packaging/arch/README.md`: install, first run, KDE portal notes, what has and has not run. Link from `clients/README.md`. Commit and push the branch.
