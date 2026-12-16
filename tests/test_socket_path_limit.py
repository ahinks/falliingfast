"""A control socket path over the AF_UNIX limit gets its own error, not "port in use".

The brain's control socket lives at ~/.freefall/control-<port>.sock. With a
deep HOME that path can pass the limit for a Unix socket path (107 bytes on
Linux, 103 on macOS), and the bind fails with an OSError that has no errno.
"""

from __future__ import annotations

import os
import socket
import subprocess
import sys

import pytest

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="Windows uses a loopback port, not a Unix socket")

# sun_path holds 108 bytes on Linux and 104 on macOS, one of them the closing NUL.
LIMIT = 107 if sys.platform.startswith("linux") else 103


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test_brain_names_a_socket_path_too_long_to_bind(tmp_path):
    home = tmp_path / ("h" * 120)
    home.mkdir()
    port = free_port()
    sock = home / ".freefall" / f"control-{port}.sock"
    env = {**os.environ, "HOME": str(home), "FREEFALL_PROVIDER": "fake:demo", "FREEFALL_DECIDER": "fake"}
    run = subprocess.run(
        [sys.executable, "-m", "freefall.cli", "serve", "--port", str(port)],
        env=env,
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert run.returncode == 2
    assert "already in use" not in run.stderr
    assert str(sock) in run.stderr
    assert f"{len(os.fsencode(sock))} bytes" in run.stderr
    assert f"{LIMIT}-byte limit" in run.stderr
