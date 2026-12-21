"""`freefall` on Windows: the brain and the client in one command.

    freefall [client flags]   start the brain on 127.0.0.1:8765 unless one is
                              running, then the client; the brain stops with it
    freefall [flags]          in a terminal without --text: ask for tasks until
                              an empty line
    freefall brain [flags]    only the brain (serve, loopback)
    freefall client [flags]   only the client
    freefall mcp [flags]      the tools for other AIs (see the README)
    freefall doctor | models | run | speech-model | update ...   the brain's other commands

Client flags: freefall-windows --help. Dry-run is the default mode; full
screen is the default capture, --private APP binds one app instead.

Installed by the MSI as brain\\launch.py and run by the bundled Python through
bin\\freefall.cmd. Standard library only. FREEFALL_CLIENT and FREEFALL_PORT
are for tests.
"""

from __future__ import annotations

import os
import secrets
import socket
import subprocess
import sys
import time
from pathlib import Path

HOST = "127.0.0.1"
# A first start is slow while Windows scans the files; the Start menu entry
# and the client's own brain start wait as long.
START_TIMEOUT = 60.0
# The owner handshake (clients/core/src/owner.rs): the brain we start serves
# only a client that holds this token, and the client checks the brain has it.
TOKEN_ENV = "FREEFALL_OWNER_TOKEN"
BRAIN_ENV = "FREEFALL_OWNER_BRAIN"
CLI = ("mcp", "doctor", "models", "run", "speech-model", "update")


def port() -> int:
    return int(os.environ.get("FREEFALL_PORT", "8765"))


def client_cmd(args: list[str]) -> list[str]:
    exe = os.environ.get("FREEFALL_CLIENT") or str(
        Path(__file__).resolve().parent.parent / "bin" / "freefall-windows.exe"
    )
    return [exe, *args]


def brain_cmd(args: list[str]) -> list[str]:
    # -I: ignore the user's PYTHON* variables and site-packages; -B: /Program Files is read-only.
    return [sys.executable, "-I", "-B", "-m", "freefall.cli", "serve", "--host", HOST, "--port", str(port()), *args]


def listening() -> bool:
    with socket.socket() as s:
        s.settimeout(0.3)
        return s.connect_ex((HOST, port())) == 0


def brain_url() -> str:
    return f"ws://{HOST}:{port()}/v1/session"


def with_brain_url(args: list[str]) -> list[str]:
    if port() == 8765 or "--brain" in args:
        return args
    return [*args, "--brain", brain_url()]


def ask() -> str:
    """One task from the terminal; empty means quit."""
    try:
        return input("\nWhat should Falling Fast do? (dry-run unless you passed --mode; empty line quits)\n> ").strip()
    except EOFError:
        return ""


def start_brain() -> subprocess.Popen | None:
    """Start the brain and wait until it listens. None: it did not start."""
    os.environ[TOKEN_ENV] = secrets.token_hex(32)  # inherited by the brain and each client run
    os.environ[BRAIN_ENV] = brain_url()
    # --only-named-hosted: a key in the environment alone never picks a hosted
    # safety checker or speech-to-text (as freefall.cmd and the client do).
    brain = subprocess.Popen(brain_cmd(["--only-named-hosted"]))
    deadline = time.monotonic() + START_TIMEOUT
    while not listening():
        if brain.poll() is not None or time.monotonic() > deadline:
            stop(brain)
            print("the brain did not start (try: freefall doctor)", file=sys.stderr)
            return None
        time.sleep(0.1)
    return brain


def stop(brain: subprocess.Popen) -> None:
    if brain.poll() is None:
        brain.terminate()
        try:
            brain.wait(5)
        except subprocess.TimeoutExpired:
            brain.kill()
            brain.wait()


def main(argv: list[str]) -> int:
    if argv[:1] == ["brain"]:
        return subprocess.call(brain_cmd(argv[1:]))
    if argv[:1] == ["client"]:
        return subprocess.call(client_cmd(argv[1:]))
    if argv and argv[0] in CLI:
        return subprocess.call([sys.executable, "-I", "-B", "-m", "freefall.cli", *argv])
    if "--help" in argv or "-h" in argv:
        return subprocess.call(client_cmd(argv))

    # In a terminal without --text (the Start Menu entry, or plain `freefall`):
    # ask, run, ask again, so the window stays open to show what happened.
    interactive = "--text" not in argv and sys.stdin.isatty()
    args = with_brain_url(argv)
    brain = None
    # Left over from elsewhere, a token would make the client refuse every brain.
    os.environ.pop(TOKEN_ENV, None)
    os.environ.pop(BRAIN_ENV, None)
    if not listening():
        brain = start_brain()
        if brain is None:
            return 1
    try:
        if not interactive:
            return subprocess.call(client_cmd(args))
        while task := ask():
            subprocess.call(client_cmd([*args, "--text", task, "--seconds", "120"]))
        return 0
    except KeyboardInterrupt:
        return 130
    finally:
        if brain is not None:
            stop(brain)


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except KeyboardInterrupt:  # Ctrl+C at the prompt
        sys.exit(130)
