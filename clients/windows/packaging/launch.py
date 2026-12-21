"""`freefall` on Windows: the brain and the client in one command.

    freefall [client flags]   start the brain on 127.0.0.1:8765 unless one is
                              running, then the client; the brain stops with it
    freefall [flags]          in a terminal without --text: ask for tasks until
                              an empty line
    freefall brain [flags]    only the brain (serve, loopback)
    freefall client [flags]   only the client
    freefall mcp [flags]      the tools for other AIs (see the README)

Client flags: freefall-windows --help. Dry-run is the default mode; full
screen is the default capture, --private APP binds one app instead.

Installed by the MSI as brain\\launch.py and run by the bundled Python through
bin\\freefall.cmd. Standard library only. FREEFALL_CLIENT and FREEFALL_PORT
are for tests.
"""

from __future__ import annotations

import os
import socket
import subprocess
import sys
import time
from pathlib import Path

HOST = "127.0.0.1"
START_TIMEOUT = 15.0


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


def with_brain_url(args: list[str]) -> list[str]:
    if port() == 8765 or "--brain" in args:
        return args
    return [*args, "--brain", f"ws://{HOST}:{port()}/v1/session"]


def ask() -> str:
    """One task from the terminal; empty means quit."""
    try:
        return input("\nWhat should Freefall do? (dry-run unless you passed --mode; empty line quits)\n> ").strip()
    except EOFError:
        return ""


def start_brain() -> subprocess.Popen | None:
    """Start the brain and wait until it listens. None: it did not start."""
    brain = subprocess.Popen(brain_cmd([]))
    deadline = time.monotonic() + START_TIMEOUT
    while not listening():
        if brain.poll() is not None or time.monotonic() > deadline:
            stop(brain)
            print("the brain did not start (try: freefall-brain doctor)", file=sys.stderr)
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
    if argv[:1] == ["mcp"]:
        return subprocess.call([sys.executable, "-I", "-B", "-m", "freefall.cli", *argv])
    if "--help" in argv or "-h" in argv:
        return subprocess.call(client_cmd(argv))

    # In a terminal without --text (the Start Menu entry, or plain `freefall`):
    # ask, run, ask again, so the window stays open to show what happened.
    interactive = "--text" not in argv and sys.stdin.isatty()
    args = with_brain_url(argv)
    brain = None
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
