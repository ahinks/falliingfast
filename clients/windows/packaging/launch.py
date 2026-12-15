"""`freefall` on Windows: the brain and the client in one command.

    freefall [client flags]   start the brain on 127.0.0.1:8765 unless one is
                              running, then the client; the brain stops with it
    freefall [flags]          in a terminal without --text: ask what to do first
    freefall brain [flags]    only the brain (serve, loopback)
    freefall client [flags]   only the client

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


def ask(args: list[str]) -> list[str] | None:
    """In a terminal without --text: the task, appended to the flags. None: nothing asked for."""
    if "--text" in args or not sys.stdin.isatty():
        return args
    try:
        task = input("What should Freefall do? (dry-run unless you passed --mode)\n> ").strip()
    except EOFError:
        return None
    return [*args, "--text", task, "--seconds", "120"] if task else None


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
    if "--help" in argv or "-h" in argv:
        return subprocess.call(client_cmd(argv))

    args = ask(argv)
    if args is None:
        return 0
    args = with_brain_url(args)
    if listening():
        return subprocess.call(client_cmd(args))

    brain = subprocess.Popen(brain_cmd([]))
    try:
        deadline = time.monotonic() + START_TIMEOUT
        while not listening():
            if brain.poll() is not None or time.monotonic() > deadline:
                print("the brain did not start (try: freefall-brain doctor)", file=sys.stderr)
                return 1
            time.sleep(0.1)
        return subprocess.call(client_cmd(args))
    except KeyboardInterrupt:
        return 130
    finally:
        stop(brain)


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except KeyboardInterrupt:  # Ctrl+C at the prompt
        sys.exit(130)
