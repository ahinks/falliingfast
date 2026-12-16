"""`input.audio.end` with transcribe_only hands the words back and starts nothing.

Voice: synthesized PCM and a fake recognizer (`stt="fake:search"`), never the microphone."""

import asyncio
import json

from test_server import HEADER, ack, client, send, until

from freefall.providers.fake import FakeProvider

SPEECH = HEADER.pack(2, 0, 1) + b"\x00\x10\x00\xf0" * 1200  # a square wave, not silence
SILENCE = HEADER.pack(2, 0, 1) + b"\x00\x00" * 4800


async def quiet_for(ws, seconds=0.3):
    """Every event that arrives in the next `seconds`."""
    seen = []
    try:
        async with asyncio.timeout(seconds):
            while True:
                seen.append(json.loads(await ws.recv()))
    except TimeoutError:
        return seen


def test_transcribe_only_returns_words_and_starts_nothing():
    async def run():
        async with client() as (ws, _):
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", transcribe_only=True)
            words = await until(ws, "live.transcript", role="user", final=True)
            assert words["text"] == "search"
            assert [e for e in await quiet_for(ws) if e["type"] == "task.updated"] == []

    asyncio.run(run())


def test_transcribe_only_works_while_a_task_runs(monkeypatch):
    release = asyncio.Event()

    class Slow(FakeProvider):
        async def stream(self, *a, **kw):
            await release.wait()
            yield 'done "ok"'

    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: Slow())

    async def run():
        async with client() as (ws, _):
            await send(ws, "input.text.append", text="search")
            await until(ws, "task.updated", title="search")
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", transcribe_only=True)
            assert (await until(ws, "live.transcript", role="user", final=True))["text"] == "search"
            assert [e for e in await quiet_for(ws) if e["type"] == "error"] == []
            release.set()
            # The running task is untouched: it still plans, acts and finishes.
            await ack(ws, (await until(ws, "computer.commands"))["cmds"][0])
            await until(ws, "task.updated", state="done")

    asyncio.run(run())


def test_transcribe_only_silence_still_says_no_speech():
    async def run():
        async with client() as (ws, _):
            await ws.send(SILENCE)
            await send(ws, "input.audio.end", transcribe_only=True)
            assert (await until(ws, "error", code="audio"))["message"] == "No speech heard"

    asyncio.run(run())


def test_plain_audio_end_is_unchanged():
    async def run():
        async with client() as (ws, _):
            await ws.send(SPEECH)
            await send(ws, "input.audio.end")
            await until(ws, "task.updated", title="search")

    asyncio.run(run())
