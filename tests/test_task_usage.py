"""`task.updated.usage`: what a task cost so far, cumulative, with only the
numbers that are known. Tokens come from the provider's own report and cost
only when the provider says it (no price tables)."""

import asyncio
import json
from contextlib import asynccontextmanager

import pytest

from freefall.config import Config
from freefall.providers.base import StreamTiming
from freefall.providers.fake import FakeProvider
from freefall.providers.openrouter import OpenRouterProvider
from freefall.server import Hub
from test_instant import frame, send, until
from ws_test_server import socket_dir, ws_connection


class ReportingFake(FakeProvider):
    """A fake model whose every call reports `reports[i]`: a dict with any of
    input_tokens, output_tokens, cost_usd (missing keys stay unreported)."""

    def __init__(self, scripts, reports):
        super().__init__("usage", script=scripts)
        self.reports = reports

    async def stream(self, messages, **kwargs):
        i = len(self.calls)
        async for chunk in super().stream(messages, **kwargs):
            yield chunk
        report = self.reports[min(i, len(self.reports) - 1)]
        for key, value in report.items():
            setattr(self.timing, key, value)


@asynccontextmanager
async def session(monkeypatch, provider=None):
    if provider is not None:
        monkeypatch.setattr("freefall.server.session.get_provider", lambda *a, **k: provider)
    hub = Hub(Config(provider="fake:usage", decider="fake", stt="fake:search"))
    with socket_dir() as tmp:
        async with ws_connection(hub.websocket, tmp + "/ws") as ws:
            await send(ws, "session.create", mode="dry-run", modes=["dry-run"], drive_consent=True)
            await until(ws, "computer.label.updated", label="Listening")
            await ws.send(frame())
            await send(ws, "media.frame.meta", seq=17, display=1)
            await next(iter(hub.sessions)).ring.wait_first()
            yield ws


async def finished(ws):
    """The task's `done` update; client acknowledgements are sent as asked."""
    async with asyncio.timeout(5):
        while True:
            event = json.loads(await ws.recv())
            if event["type"] == "computer.commands":
                results = [dict(cmd_id=c["cmd_id"], at=1, ok=True) for c in event["data"]["cmds"]]
                await send(ws, "computer.command.results", results=results)
            if event["type"] == "task.updated" and event["data"]["state"] == "done":
                return event["data"]


def test_instant_task_reports_instant_and_no_tokens(monkeypatch):
    async def run():
        async with session(monkeypatch) as ws:
            await send(ws, "input.text.append", text="scroll down")
            return await finished(ws)

    usage = asyncio.run(run())["usage"]
    assert usage["instant"] is True and usage["model_calls"] == 0
    assert isinstance(usage["elapsed_ms"], int) and usage["elapsed_ms"] >= 0
    assert not {"input_tokens", "output_tokens", "cost_usd", "pointer"} & usage.keys()


def test_model_task_sums_tokens_over_calls(monkeypatch):
    # Two turns: the first only clicks, without `done`, so the brain asks the model again.
    provider = ReportingFake(
        ['click 10 10\n', 'done "ok"\n'],
        [dict(input_tokens=100, output_tokens=7), dict(input_tokens=250, output_tokens=11)],
    )

    async def run():
        async with session(monkeypatch, provider) as ws:
            await send(ws, "input.text.append", text="show me a dry run")
            return await finished(ws)

    usage = asyncio.run(run())["usage"]
    assert usage["instant"] is False
    assert usage["model_calls"] == len(provider.calls) == 2
    assert usage["input_tokens"] == 350
    assert usage["output_tokens"] == 18
    assert "cost_usd" not in usage


def test_cost_only_when_the_provider_reports_it(monkeypatch):
    provider = ReportingFake(['done "ok"\n'], [dict(input_tokens=10, output_tokens=2, cost_usd=0.0042)])

    async def run():
        async with session(monkeypatch, provider) as ws:
            await send(ws, "input.text.append", text="show me a dry run")
            return await finished(ws)

    assert asyncio.run(run())["usage"]["cost_usd"] == pytest.approx(0.0042)


def test_missing_numbers_stay_missing(monkeypatch):
    provider = ReportingFake(['done "ok"\n'], [dict()])

    async def run():
        async with session(monkeypatch, provider) as ws:
            await send(ws, "input.text.append", text="show me a dry run")
            return await finished(ws)

    usage = asyncio.run(run())["usage"]
    assert usage["model_calls"] == 1
    assert not {"input_tokens", "output_tokens", "cost_usd"} & usage.keys()


def test_openrouter_carries_the_cost_it_reports():
    p = OpenRouterProvider("some/model", "key", "http://x")
    p.timing = StreamTiming()
    p.read_usage({"prompt_tokens": 12, "completion_tokens": 3, "cost": 0.0007})
    assert (p.timing.input_tokens, p.timing.output_tokens, p.timing.cost_usd) == (12, 3, 0.0007)
    p.timing = StreamTiming()
    p.read_usage({"prompt_tokens": 12, "completion_tokens": 3})
    assert p.timing.cost_usd is None
