"""`freefall pointer-time --url URL` for a Dexter server: one blank frame, one step, the time."""

import asyncio
import json
import threading
from contextlib import contextmanager

import pytest
from test_pointer import FakeDexter, rows
from websockets.asyncio.server import serve

from freefall.cli import main

URL = "ws://127.0.0.1:{port}/ws"


@contextmanager
def server(steps=None, headers=None):
    """A fake dexter-server on a loopback port, in a thread of its own (the CLI runs its own loop)."""
    fake = FakeDexter(steps if steps is not None else [(rows(0.5, 0.5), None)])
    ready, box = threading.Event(), {}

    async def handler(ws):
        if headers is not None:
            headers.append(ws.request.headers.get("Authorization"))
        await fake.handler(ws)

    async def run():
        async with serve(handler, "127.0.0.1", 0) as srv:
            box["port"] = srv.sockets[0].getsockname()[1]
            box["stop"] = asyncio.Event()
            box["loop"] = asyncio.get_running_loop()
            ready.set()
            await box["stop"].wait()

    thread = threading.Thread(target=lambda: asyncio.run(run()), daemon=True)
    thread.start()
    assert ready.wait(5)
    try:
        yield fake, URL.format(port=box["port"])
    finally:
        box["loop"].call_soon_threadsafe(box["stop"].set)
        thread.join(5)


def test_pointer_time_sends_one_blank_frame_and_reports_ms(capsys, monkeypatch):
    monkeypatch.delenv("FREEFALL_DEXTER_KEY", raising=False)
    with server() as (fake, url):
        assert main(["pointer-time", "--url", url]) == 0
    out = json.loads(capsys.readouterr().out)
    assert set(out) == {"ms"} and out["ms"] >= 0
    obs = [d for kind, d in fake.seen if kind == "obs"]
    assert len(obs) == 1 and obs[0]["request"] is True
    # The smallest view is asked for, and the one blank frame is the size the server set.
    assert [d["display"]["w"] for kind, d in fake.seen if kind == "view"] == [320]
    assert fake.obs_sizes == {(300, 220)}
    assert [k for k, _ in fake.seen] == [
        "config",
        "view",
        "warmup",
        "session_begin",
        "instruction",
        "obs",
        "session_end",
    ]


def test_pointer_time_unreachable_exits_1(capsys):
    assert main(["pointer-time", "--url", "ws://127.0.0.1:9/ws"]) == 1
    captured = capsys.readouterr()
    assert captured.out == ""
    assert len(captured.err.strip().splitlines()) == 1 and captured.err.startswith("error:")


def test_pointer_time_reads_the_key_from_env_only(capsys, monkeypatch):
    monkeypatch.setenv("FREEFALL_DEXTER_KEY", "dx-secret-0123456789")
    seen = []
    with server(headers=seen) as (_, url):
        assert main(["pointer-time", "--url", url]) == 0
    assert seen == ["Bearer dx-secret-0123456789"]
    captured = capsys.readouterr()
    assert "dx-secret" not in captured.out + captured.err
    # There is no key option.
    with pytest.raises(SystemExit):
        main(["pointer-time", "--url", "ws://127.0.0.1:1/ws", "--key", "x"])
