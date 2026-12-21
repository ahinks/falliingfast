#!/bin/sh
# Falling Fast on Linux.
#
#   freefall [client flags]   start the brain on 127.0.0.1:8765 unless one is
#                             running, then the client; the brain stops with it
#   freefall [flags]          in a terminal without --text: ask for tasks until
#                             an empty line
#   freefall brain [flags]    only the brain (serve, loopback)
#   freefall client [flags]   only the client
#   freefall mcp [flags]      the tools for other AIs (see the README)
#
# Client flags: freefall-linux --help. Dry-run is the default mode; full
# screen is the default capture, --private NAME binds one app instead.
# FREEFALL_PREFIX is for the package's own tests only.
set -eu
PREFIX=${FREEFALL_PREFIX:-}
PY="$PREFIX/opt/freefall/python/bin/python3"
CLIENT="$PREFIX/usr/bin/freefall-linux"
BRAIN="$PREFIX/usr/bin/freefall-brain"

listening() {
  "$PY" -I -c 'import socket, sys; s = socket.socket(); s.settimeout(0.3); sys.exit(s.connect_ex(("127.0.0.1", 8765)))'
}

case "${1:-}" in
  brain) shift; exec "$BRAIN" serve --host 127.0.0.1 "$@" ;;
  client) shift; exec "$CLIENT" "$@" ;;
  mcp) exec "$BRAIN" "$@" ;;
esac

# In a terminal without --text (or opened from the app menu): ask for tasks
# until an empty line, so the window stays open to show what happened.
interactive=0
has_text=0
for a in "$@"; do
  case "$a" in
    --text) has_text=1 ;;
    --help | -h) exec "$CLIENT" "$@" ;;
  esac
done
if [ "$has_text" = 0 ] && [ -t 0 ]; then
  interactive=1
fi

# Only the token made below proves a brain; never one from the environment.
unset FREEFALL_OWNER_TOKEN FREEFALL_OWNER_BRAIN
if ! listening; then
  # As the AppImage does: a fresh owner token for the brain started here. The
  # brain serves only who holds it, and the client sends nothing to a program
  # that merely holds the port. A brain that already runs gets no token: the
  # client uses it unverified, or says why that brain refuses it (the tray
  # app's serves the tray app alone).
  FREEFALL_OWNER_TOKEN=$("$PY" -I -c 'import secrets; print(secrets.token_hex(32))')
  FREEFALL_OWNER_BRAIN=ws://127.0.0.1:8765/v1/session
  export FREEFALL_OWNER_TOKEN FREEFALL_OWNER_BRAIN
  # A hosted safety check or speech to text only when the user named it.
  "$BRAIN" serve --host 127.0.0.1 --only-named-hosted &
  BRAIN_PID=$!
  trap 'kill "$BRAIN_PID" 2>/dev/null || true; wait "$BRAIN_PID" 2>/dev/null || true' EXIT
  trap 'exit 130' INT TERM
  i=0
  until listening; do
    i=$((i + 1))
    if [ "$i" -gt 150 ] || ! kill -0 "$BRAIN_PID" 2>/dev/null; then
      echo "the brain did not start (try: freefall-brain doctor)" >&2
      exit 1
    fi
    sleep 0.1
  done
fi

if [ "$interactive" = 0 ]; then
  "$CLIENT" "$@"
  exit $?
fi
while :; do
  printf '\nWhat should Falling Fast do? (dry-run unless you passed --mode; empty line quits)\n> '
  IFS= read -r task || break
  [ -n "$task" ] || break
  "$CLIENT" "$@" --text "$task" --seconds 120 || true
done
