"""The Windows MSI's `freefall` launcher (clients/windows/packaging/launch.py).

Runs the launcher for real: the real brain with the scripted fake model on a
free loopback port, and a stand-in client script, so it needs no display and
no Windows. The installed MSI is tested on a Windows runner (the msi CI job,
clients/windows/packaging/check-msi.ps1).
"""

from __future__ import annotations

import os
import signal
import socket
import subprocess
import sys
import tempfile
import textwrap
import time
from pathlib import Path

import pytest

pytestmark = pytest.mark.skipif(
    sys.platform == "win32", reason="POSIX shebang stand-in client; Windows: CI installs the MSI"
)

PROMPT = b"What should Falling Fast do?"
LAUNCH = Path(__file__).resolve().parents[1] / "clients" / "windows" / "packaging" / "launch.py"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def listening(port: int) -> bool:
    with socket.socket() as s:
        s.settimeout(0.3)
        return s.connect_ex(("127.0.0.1", port)) == 0


@pytest.fixture
def env(tmp_path: Path):
    """A stand-in client that records its arguments and whether the brain listened.

    HOME is a short folder in /tmp: the brain's control socket lives under it,
    and a Unix socket path over 107 bytes fails to bind (a CI checkout's
    pytest folder is deep enough to cross that).
    """
    port = free_port()
    client = tmp_path / "client"
    client.write_text(
        textwrap.dedent(f"""\
        #!{sys.executable}
        import json, os, socket, sys, time
        s = socket.socket(); s.settimeout(0.3)
        up = s.connect_ex(("127.0.0.1", {port})) == 0
        with open({str(tmp_path / "calls.jsonl")!r}, "a") as f:
            f.write(json.dumps({{"argv": sys.argv[1:], "brain_up": up}}) + "\\n")
        with open({str(tmp_path / "owner.json")!r}, "w") as f:
            json.dump([os.environ.get("FREEFALL_OWNER_TOKEN"), os.environ.get("FREEFALL_OWNER_BRAIN")], f)
        if "--sleep" in sys.argv:
            time.sleep(60)
        """)
    )
    client.chmod(0o755)
    short = tempfile.TemporaryDirectory(prefix="ff-", dir="/tmp")
    home = Path(short.name)
    e = {
        **os.environ,
        "HOME": str(home),
        "USERPROFILE": str(home),
        "FREEFALL_CLIENT": str(client),
        "FREEFALL_PORT": str(port),
        "FREEFALL_PROVIDER": "fake:demo",
        "FREEFALL_DECIDER": "fake",
        "FREEFALL_STT": "fake:search",
    }
    with short:
        yield {"env": e, "port": port, "tmp": tmp_path, "home": home}


def calls(tmp: Path) -> list[dict]:
    import json

    f = tmp / "calls.jsonl"
    return [json.loads(line) for line in f.read_text().splitlines()] if f.exists() else []


def run(env, *args, timeout=60):
    return subprocess.run(
        [sys.executable, str(LAUNCH), *args],
        env=env["env"],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def test_starts_the_brain_runs_the_client_then_stops_the_brain(env):
    r = run(env, "--fake", "--text", "show me a dry run")
    assert r.returncode == 0, r.stderr
    [call] = calls(env["tmp"])
    assert call["brain_up"] is True
    assert call["argv"] == [
        "--fake",
        "--text",
        "show me a dry run",
        "--brain",
        f"ws://127.0.0.1:{env['port']}/v1/session",
    ]
    time.sleep(0.3)
    assert not listening(env["port"])


def owner(tmp: Path) -> list:
    import json

    return json.loads((tmp / "owner.json").read_text())


def test_the_brain_it_starts_and_the_client_share_a_fresh_owner_token(env):
    tokens = set()
    for _ in range(2):
        r = run(env, "--text", "x")
        assert r.returncode == 0, r.stderr
        token, url = owner(env["tmp"])
        assert len(token) == 64 and url == f"ws://127.0.0.1:{env['port']}/v1/session"
        assert token not in r.stdout + r.stderr
        tokens.add(token)
    assert len(tokens) == 2


@pytest.mark.parametrize("command", ["doctor", "models", "speech-model"])
def test_the_brains_other_commands_pass_through(env, command):
    r = run(env, command, "--help")
    assert r.returncode == 0 and command in r.stdout, r.stderr
    assert calls(env["tmp"]) == []


def test_reuses_a_running_brain(env):
    brain = subprocess.Popen(
        [sys.executable, str(LAUNCH), "brain"],
        env=env["env"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    try:
        for _ in range(150):
            if listening(env["port"]):
                break
            time.sleep(0.1)
        assert listening(env["port"])
        env["env"]["FREEFALL_OWNER_TOKEN"] = "stale" * 13
        r = run(env, "--text", "reuse")
        assert r.returncode == 0, r.stderr
        assert calls(env["tmp"])[0]["brain_up"] is True
        assert owner(env["tmp"]) == [None, None], "no token for a brain it did not start"
        assert brain.poll() is None, "the launcher must not stop a brain it did not start"
        assert listening(env["port"])
    finally:
        os.killpg(brain.pid, signal.SIGTERM)  # the launcher and the brain under it
        brain.wait(10)


def test_reports_a_brain_that_cannot_start(env):
    cfg = env["home"] / ".config" / "freefall"
    cfg.mkdir(parents=True)
    (cfg / "config.toml").write_text("not = = toml\n")
    r = run(env, "--text", "x")
    assert r.returncode == 1
    assert "the brain did not start" in r.stderr
    assert calls(env["tmp"]) == []


def test_help_goes_to_the_client_without_a_brain(env):
    r = run(env, "--help")
    assert r.returncode == 0
    assert calls(env["tmp"])[0]["argv"][:1] == ["--help"]
    assert calls(env["tmp"])[0]["brain_up"] is False


def test_client_subcommand_passes_through(env):
    r = run(env, "client", "--fake")
    assert r.returncode == 0
    assert calls(env["tmp"]) == [{"argv": ["--fake"], "brain_up": False}]


def test_mcp_goes_to_the_brains_command_line(env):
    """`freefall mcp` is the command the README gives other AIs."""
    r = run(env, "mcp", "--help")
    assert r.returncode == 0, r.stderr
    assert "--http" in r.stdout
    assert calls(env["tmp"]) == [], "not the client"


def test_interrupt_stops_the_brain(env):
    p = subprocess.Popen(
        [sys.executable, str(LAUNCH), "--text", "long", "--sleep"],
        env=env["env"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    try:
        for _ in range(150):
            if calls(env["tmp"]):
                break
            time.sleep(0.1)
        assert listening(env["port"])
        os.killpg(p.pid, signal.SIGINT)  # what Ctrl+C sends: the whole console group
        assert p.wait(15) == 130
        time.sleep(0.3)
        assert not listening(env["port"])
    finally:
        if p.poll() is None:
            os.killpg(p.pid, signal.SIGKILL)


def test_in_a_terminal_asks_until_an_empty_line(env):
    """The Start Menu entry opens a terminal: ask, run, ask again; the window stays open."""
    import pty

    pid, fd = pty.fork()
    if pid == 0:  # child: the launcher on a real terminal
        os.execve(sys.executable, [sys.executable, str(LAUNCH), "--fake"], env["env"])
    out = b""

    def prompts(n: int, timeout: float = 30) -> None:
        """Read the terminal until the launcher has asked n times."""
        nonlocal out
        deadline = time.monotonic() + timeout
        while out.count(PROMPT) < n:
            assert time.monotonic() < deadline, out.decode(errors="replace")
            out += os.read(fd, 4096)

    prompts(1)
    os.write(fd, b"first task\n")
    prompts(2)
    os.write(fd, b"second task\n")
    prompts(3)
    os.write(fd, b"\n")
    _, status = os.waitpid(pid, 0)
    assert os.waitstatus_to_exitcode(status) == 0
    texts = [c["argv"][c["argv"].index("--text") + 1] for c in calls(env["tmp"])]
    assert texts == ["first task", "second task"]
    assert all(c["brain_up"] for c in calls(env["tmp"]))
    time.sleep(0.3)
    assert not listening(env["port"])
