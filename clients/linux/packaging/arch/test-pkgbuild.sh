#!/usr/bin/env bash
# Run this folder's PKGBUILD the way makepkg does, on any Linux, and check
# what it installs. For machines without pacman (CI, this repo's dev boxes);
# on Arch or CachyOS just run `makepkg -si`.
#
#   test-pkgbuild.sh [--source DIR] [--smoke]
#
#   --source DIR  build from this checkout instead of cloning the PKGBUILD's
#                 git source (it is copied, never modified)
#   --smoke       also run the installed launchers against a brain with the
#                 scripted fake model (no key, loopback only). Uses the staged
#                 package in place: nothing is installed into /.
#
# Needs: bash, git, curl, sha256sum, cargo, clang, lld, libpipewire-0.3 headers,
# libportaudio2 (for the sounddevice import check), Qt 6 with Quick, Multimedia,
# TextToSpeech, Svg and Shader Tools, LayerShellQt, KF6 WindowSystem and
# desktop-file-validate.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
SOURCE=""
SMOKE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --source) SOURCE=$(cd "$2" && pwd); shift 2 ;;
    --smoke) SMOKE=1; shift ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done

WORK=${FREEFALL_PKG_WORK:-$(mktemp -d)}
mkdir -p "$WORK"
startdir="$WORK/start"
srcdir="$WORK/src"
pkgdir="$WORK/pkg"
rm -rf "$startdir" "$pkgdir"
mkdir -p "$startdir" "$srcdir" "$pkgdir"
cp "$HERE"/PKGBUILD "$HERE"/*.sh "$HERE"/*.desktop "$startdir/"
export startdir srcdir pkgdir

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "ok: $*"; }

# shellcheck source-path=SCRIPTDIR source=PKGBUILD
source "$startdir/PKGBUILD"

echo "== sources"
for i in "${!source[@]}"; do
  entry=${source[$i]}
  sum=${sha256sums[$i]}
  name=${entry%%::*}
  url=${entry#*::}
  [ "$name" = "$entry" ] && name=$(basename "$url")
  case "$url" in
    git+*)
      if [ -n "$SOURCE" ]; then
        rm -rf "${srcdir:?}/$name"
        git clone -q --no-hardlinks "$SOURCE" "$srcdir/$name"
        # Bring along uncommitted work so the harness tests the tree as it is.
        (cd "$SOURCE" && git ls-files -m -o --exclude-standard -z) | (cd "$SOURCE" && xargs -0r cp --parents -t "$srcdir/$name")
      elif [ ! -d "$srcdir/$name/.git" ]; then
        repo=${url#git+}
        git clone -q "${repo%%#*}" "$srcdir/$name"
      fi
      continue ;;
    https://*)
      [ -f "$srcdir/$name" ] || curl --fail --location --proto '=https' -sS -o "$srcdir/$name" "$url" ;;
    *)
      cp "$startdir/$url" "$srcdir/$name" ;;
  esac
  [ "$sum" = SKIP ] && continue
  echo "$sum  $srcdir/$name" | sha256sum --check --status || fail "checksum mismatch for $name"
done
# makepkg extracts tarballs into srcdir (noextract aside).
for f in "$srcdir"/*.tar.gz; do
  [ -e "$f" ] || continue
  tar -xzf "$f" -C "$srcdir"
done
pass "sources fetched and checked"

echo "== build"
cd "$srcdir"
ver=$(set -e; pkgver)
echo "pkgver $ver"
[[ $ver =~ ^[0-9]+\.[0-9]+\.[0-9]+\.r[0-9]+\.g[0-9a-f]+$ ]] || fail "pkgver $ver"
(set -e; cd "$srcdir"; prepare)
(set -e; cd "$srcdir"; build)
BIN="$srcdir/$_pkgname/clients/target/release/freefall-linux"
TRAY="$srcdir/$_pkgname/clients/tray/target/release/freefall-tray"
before=$(sha256sum "$BIN" "$TRAY")
(set -e; cd "$srcdir"; check)
[ "$(sha256sum "$BIN" "$TRAY")" = "$before" ] || fail "check() rebuilt a binary"
pass "check() left build()'s binaries alone"
(set -e; cd "$srcdir"; package)

echo "== layout"
P="$pkgdir"
for f in usr/bin/freefall usr/bin/freefall-brain usr/bin/freefall-linux usr/bin/freefall-tray opt/freefall/python/bin/python3; do
  [ -x "$P/$f" ] || fail "$f missing or not executable"
done
for f in usr/share/applications/freefall.desktop usr/share/applications/freefall-tray.desktop \
  usr/share/icons/hicolor/scalable/apps/freefall.svg \
  "usr/share/licenses/$pkgname/LICENSE"; do
  [ -f "$P/$f" ] || fail "$f missing"
done
pass "layout"

desktop-file-validate "$P"/usr/share/applications/*.desktop || fail "a desktop file is not valid"
pass "desktop files are valid"

# Qt Quick itself is loaded with the QML, so ldd does not list it: the self-test
# below is what proves it.
libs=$(ldd "$P/usr/bin/freefall-tray")
for lib in libQt6Qml libQt6Multimedia libQt6TextToSpeech libLayerShellQtInterface libKF6WindowSystem libpipewire; do
  grep -q "$lib" <<<"$libs" || fail "the tray app does not link $lib"
done
grep -q 'not found' <<<"$libs" && fail "the tray app misses libraries: $libs"
[ "$(QT_QPA_PLATFORM=offscreen "$P/usr/bin/freefall-tray" --self-test 2>"$WORK/tray.log")" = ok ] \
  || { cat "$WORK/tray.log"; fail "freefall-tray --self-test"; }
pass "the tray app loads its UI and links Qt, LayerShellQt and KWindowSystem"

LEAKS=$(grep -rlF --binary-files=text -e "$srcdir" -e "$WORK" "$P" || true)
[ -z "$LEAKS" ] || fail "build paths in: $LEAKS"
pass "no build paths in the package"

SITE=$(echo "$P"/opt/freefall/python/lib/python3*/site-packages)
compgen -G "$SITE/freefall/__pycache__/*.pyc" >/dev/null || fail "no compiled bytecode for the brain"
pass "bytecode shipped"

if ldd "$P/opt/freefall/python/bin/python3" | grep -q '/usr/lib.*libpython'; then
  fail "standalone python links the system libpython"
fi
pass "python is the standalone one"

# sounddevice starts PortAudio when imported. Without a sound server (CI, a
# container) that fails after the library loaded, which is all this checks; a
# missing module or library still fails here.
"$P/opt/freefall/python/bin/python3" -I -B - <<'PY' || fail "brain imports"
import freefall, mcp, PIL
try:
    import sounddevice
except Exception as e:
    if type(e).__name__ != "PortAudioError":
        raise
    print("note: PortAudio loads, but this machine has no sound server")
PY
pass "brain, voice and MCP import"

# --help prints the usage and exits 2.
help=$("$P/usr/bin/freefall-linux" --help 2>&1 || true)
grep -q -- '--private' <<<"$help" || fail "client --help: $help"
ldd "$P/usr/bin/freefall-linux" | grep -q libpipewire || fail "client built without PipeWire"
pass "client runs and links PipeWire"

if [ "$SMOKE" = 1 ]; then
  echo "== smoke"
  # The launchers look for /opt/freefall and /usr/bin; point them at the stage.
  export FREEFALL_PREFIX="$P"
  export FREEFALL_PROVIDER=fake:demo FREEFALL_DECIDER=fake FREEFALL_STT=fake:search
  export HOME="$WORK/home"
  mkdir -p "$HOME"
  port_open() { (exec 3<>/dev/tcp/127.0.0.1/8765) 2>/dev/null; }
  port_open && fail "something already listens on 8765; stop it first"

  (cd / && "$P/usr/bin/freefall-brain" --help) | grep -q serve || fail "freefall-brain --help from /"
  pass "freefall-brain runs from any folder"

  "$P/usr/bin/freefall" mcp --help | grep -q -- --http || fail "freefall mcp does not reach the brain's MCP server"
  pass "freefall mcp is the brain's MCP server"

  out=$("$P/usr/bin/freefall" --fake --text "show me a dry run" --seconds 5 2>&1) || { echo "$out"; fail "freefall --fake"; }
  grep -q "brain verified" <<<"$out" || { echo "$out"; fail "the brain freefall starts is not proven to the client"; }
  sleep 0.5
  port_open && fail "brain still running after the client exited"
  pass "freefall starts the brain, runs the client, stops the brain"

  "$P/usr/bin/freefall" brain >"$WORK/brain.log" 2>&1 &
  OUTER=$!
  for _ in $(seq 100); do port_open && break; sleep 0.1; done
  port_open || fail "standalone brain did not listen"
  "$P/usr/bin/freefall" --fake --text "reuse" --seconds 3 >/dev/null 2>&1 || fail "client against a running brain"
  [ "$(pgrep -fc 'freefall-brain.* serve')" -le 1 ] || fail "a second brain started"
  kill "$OUTER"; wait "$OUTER" 2>/dev/null || true
  pass "a running brain is reused"

  out=$(printf 'first task\nsecond task\n\n' | script -qec "$P/usr/bin/freefall --fake" /dev/null 2>&1) || { echo "$out"; fail "interactive freefall"; }
  [ "$(grep -c 'say: This is a dry run' <<<"$out")" = 2 ] || { echo "$out"; fail "interactive: expected two tasks run"; }
  sleep 0.5
  port_open && fail "brain still running after the interactive session"
  pass "in a terminal it asks until an empty line, then stops the brain"

  # A config file the brain cannot read stops it at startup.
  mkdir -p "$WORK/badhome/.config/freefall"
  echo 'not = = toml' >"$WORK/badhome/.config/freefall/config.toml"
  if HOME="$WORK/badhome" "$P/usr/bin/freefall" --fake --text x --seconds 2 >"$WORK/bad.log" 2>&1; then
    fail "a broken brain config should fail"
  fi
  grep -q "the brain did not start" "$WORK/bad.log" || { cat "$WORK/bad.log"; fail "no clear error for a broken brain"; }
  pass "a brain that cannot start is reported"
fi

echo "ALL PASSED (work dir $WORK)"
