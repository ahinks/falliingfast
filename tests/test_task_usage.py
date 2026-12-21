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
async def session(monkeypatch, provider=None, stt="fake:search"):
    if provider is not None:
        monkeypatch.setattr("freefall.server.session.get_provider", lambda *a, **k: provider)
    hub = Hub(Config(provider="fake:usage", decider="local", stt=stt))
    with socket_dir() as tmp:
        async with ws_connection(hub.websocket, tmp + "/ws") as ws:
            await send(ws, "session.create", mode="dry-run", modes=["dry-run"], drive_consent=True)
            await until(ws, "computer.label.updated", label="Listening")
            await ws.send(frame())
            await send(ws, "media.frame.meta", seq=17, display=1)
            ws.brain_session = next(iter(hub.sessions))
            await ws.brain_session.ring.wait_first()
            yield ws


async def finished(ws, not_task=()):
    """The task's `done` update (of a task other than `not_task`); client
    acknowledgements are sent as asked."""
    async with asyncio.timeout(5):
        while True:
            event = json.loads(await ws.recv())
            if event["type"] == "computer.commands":
                results = [dict(cmd_id=c["cmd_id"], at=1, ok=True) for c in event["data"]["cmds"]]
                await send(ws, "computer.command.results", results=results)
            if (
                event["type"] == "task.updated"
                and event["data"]["state"] in ("done", "stopped")
                and event["data"]["task_id"] not in not_task
            ):
                return event["data"]


def test_instant_task_reports_instant_and_no_tokens(monkeypatch):
    async def run():
        async with session(monkeypatch) as ws:
            await send(ws, "input.text.append", text="scroll down")
            return await finished(ws)

    usage = asyncio.run(run())["usage"]
    assert usage["instant"] is True and usage["model_calls"] == 0
    assert usage["scope"] == [] and "partial" not in usage  # nothing ran: no kind listed
    assert usage["modality"] == "text" and "by_kind" not in usage
    assert isinstance(usage["elapsed_ms"], int) and usage["elapsed_ms"] >= 0
    assert not {"input_tokens", "output_tokens", "cost_usd", "pointer"} & usage.keys()


def test_model_task_sums_tokens_over_calls(monkeypatch):
    # Two turns: the first only clicks, without `done`, so the brain asks the model again.
    provider = ReportingFake(
        ["click 10 10\n", 'done "ok"\n'],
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
    assert usage["scope"] == ["planner"]
    assert "cost_usd" not in usage and "partial" not in usage  # every call reported its tokens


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
    assert usage["partial"] is True  # a call went uncounted in the sums


def test_openrouter_carries_the_cost_it_reports():
    p = OpenRouterProvider("some/model", "key", "http://x")
    p.timing = StreamTiming()
    p.read_usage({"prompt_tokens": 12, "completion_tokens": 3, "cost": 0.0007})
    assert (p.timing.input_tokens, p.timing.output_tokens, p.timing.cost_usd) == (12, 3, 0.0007)
    p.timing = StreamTiming()
    p.read_usage({"prompt_tokens": 12, "completion_tokens": 3})
    assert p.timing.cost_usd is None


class FailingFake(FakeProvider):
    """Streams a little, then the connection drops."""

    async def stream(self, messages, **kwargs):
        self.timing = StreamTiming()
        self.calls.append({})
        yield "say "
        raise RuntimeError("connection dropped")


def test_a_call_that_errors_mid_stream_is_still_counted(monkeypatch):
    async def run():
        async with session(monkeypatch, FailingFake("boom")) as ws:
            await send(ws, "input.text.append", text="show me a dry run")
            return await finished(ws)

    update = asyncio.run(run())
    assert update["state"] == "stopped"
    assert update["usage"]["model_calls"] == 1 and update["usage"]["partial"] is True


def test_reactivating_a_task_keeps_adding_to_its_usage(monkeypatch):
    provider = ReportingFake(['done "ok"\n'], [dict(input_tokens=10, output_tokens=2)])

    async def run():
        async with session(monkeypatch, provider) as ws:
            await send(ws, "input.text.append", text="show me a dry run")
            first = await finished(ws)
            await send(ws, "task.activate", task_id=first["task_id"])
            return first, await finished(ws)

    first, second = asyncio.run(run())
    assert first["task_id"] == second["task_id"]
    assert (first["usage"]["model_calls"], first["usage"]["input_tokens"]) == (1, 10)
    assert (second["usage"]["model_calls"], second["usage"]["input_tokens"]) == (2, 20)
    assert second["usage"]["output_tokens"] == 4
    assert second["usage"]["elapsed_ms"] >= first["usage"]["elapsed_ms"]


def test_stopping_a_task_freezes_its_elapsed_time(monkeypatch):
    slow = ReportingFake(["click 10 10\n"], [dict()])
    slow.delay_s = 5  # still streaming when the user stops it

    async def run():
        async with session(monkeypatch, slow) as ws:
            await send(ws, "input.text.append", text="show me a dry run")
            async with asyncio.timeout(5):
                while True:
                    event = json.loads(await ws.recv())
                    if event["type"] == "task.updated" and event["data"]["state"] == "active":
                        break
            task_id = event["data"]["task_id"]
            await asyncio.sleep(0.1)  # Windows' clock ticks every 16 ms: well over the 50 asserted
            await send(ws, "task.dismiss", task_id=task_id)
            stopped = await finished(ws)
            s = ws.brain_session
            before = s.runs[task_id].wire()["elapsed_ms"]
            await asyncio.sleep(0.15)
            return stopped, before, s.runs[task_id].wire()["elapsed_ms"]

    stopped, before, after = asyncio.run(run())
    assert stopped["state"] == "stopped" and stopped["usage"]["elapsed_ms"] >= 50
    assert before == after


def test_pointer_calls_add_pointer_to_scope_and_mark_missing_tokens_partial():
    from types import SimpleNamespace

    from freefall.usage import TaskUsage

    u = TaskUsage()
    u.add_call(SimpleNamespace(input_tokens=10, output_tokens=5, cost_usd=None))
    assert u.wire(1, False)["scope"] == ["planner"]
    u.add_pointer_result(SimpleNamespace(model_calls=1, input_tokens=7, output_tokens=None, cost_usd=None))
    wire = u.wire(1, False)
    assert wire["scope"] == ["planner", "pointer"]
    assert wire["model_calls"] == 2 and wire["input_tokens"] == 17 and wire["output_tokens"] == 5
    assert wire["partial"] is True


# ---------------------------------------------------------------- every model call, by kind

from types import SimpleNamespace  # noqa: E402

import httpx  # noqa: E402

from freefall.commands import parse_line  # noqa: E402
from freefall.decide.base import step_done  # noqa: E402
from freefall.decide.fake import FakeDecider  # noqa: E402
from freefall.decide.openai_decisions import OpenAIDecisions  # noqa: E402
from freefall.decide.structured import StructuredDecider  # noqa: E402
from freefall.providers import _http  # noqa: E402
from freefall.safety.gate import SafetyGate  # noqa: E402
from freefall.usage import UsageSink  # noqa: E402

from test_brain import make as make_brain  # noqa: E402


class AnswerProvider(FakeProvider):
    """A model that answers one predicate question and reports its tokens."""

    def __init__(self, **reported):
        super().__init__("decide", script='{"answers":[{"name":"step_done","type":"predicate","probability":0.9}]}')
        self.reported = reported

    async def stream(self, messages, **kwargs):
        async for chunk in super().stream(messages, **kwargs):
            yield chunk
        for key, value in self.reported.items():
            setattr(self.timing, key, value)


def test_decider_calls_are_counted_with_their_kind(monkeypatch):
    sink = UsageSink()
    asyncio.run(StructuredDecider(AnswerProvider(input_tokens=40, output_tokens=6)).decide([step_done()], usage=sink))
    assert sink.by_kind["decider"].calls == 1
    assert (sink.by_kind["decider"].input_tokens, sink.by_kind["decider"].output_tokens) == (40, 6)

    # The Decisions API: tokens only when the response says them.
    def reply(usage):
        body = {"answers": [{"name": "step_done", "type": "predicate", "probability": 0.9}]}
        return httpx.Response(200, json=dict(body, usage=usage) if usage else body)

    for usage, expect in (({"input_tokens": 30, "output_tokens": 2}, 30), (None, None)):
        http = httpx.AsyncClient(transport=httpx.MockTransport(lambda r, u=usage: reply(u)))
        monkeypatch.setattr(_http, "client", lambda base_url="", http=http: http)
        monkeypatch.setattr("freefall.decide.openai_decisions.client", lambda base_url="", http=http: http)
        sink = UsageSink()
        asyncio.run(OpenAIDecisions(api_key="k").decide([step_done()], usage=sink))
        assert sink.by_kind["decider"].calls == 1 and sink.by_kind["decider"].input_tokens == expect
        assert sink.wire(1, False)["scope"] == ["decider"]
        assert ("partial" in sink.wire(1, False)) == (expect is None)

    # The brain's own decider questions count into the task's sink.
    decider = FakeDecider({"step_done": 0.9})
    brain, *_ = make_brain('done "ok"\n', decider)
    asyncio.run(brain._decide([step_done()], text="x"))
    assert brain.usage.by_kind["decider"].calls == 1


def test_safety_gate_checks_count_as_decider():
    brain, _, _, decider = make_brain('click 10 10\ndone "ok"\n', FakeDecider({"risk": 0}))
    asyncio.run(brain.run("test"))
    risk_calls = [c for c in decider.calls if c["questions"] == ["risk"]]
    assert risk_calls and brain.gate.usage is brain.usage
    assert brain.usage.by_kind["decider"].calls == len(decider.calls)
    gate = SafetyGate(FakeDecider({"risk": 0}))
    gate.usage = sink = UsageSink()
    asyncio.run(gate.check(parse_line("click 10 10")))
    assert sink.by_kind["decider"].calls == 1


def test_grounder_calls_are_counted():
    from freefall.live.resolve import ProviderGrounder, Resolver
    from freefall.types import Frame

    class Stub(AnswerProvider):
        coordinate_space = "pixels"

        async def stream(self, msgs, images=None, max_tokens=0):
            self.timing = SimpleNamespace(input_tokens=500, output_tokens=8, cost_usd=0.001)
            yield "click 5 5"

    g = ProviderGrounder.__new__(ProviderGrounder)
    g.provider, g.calls, g.input_tokens, g.output_tokens, g.name = Stub(), 0, 0, 0, "stub"
    sink = UsageSink()
    frame = Frame(b"\xff\xd8jpeg", 100, 100, 0.0)
    assert asyncio.run(g.locate("OK", frame, usage=sink)) == (5, 5)
    k = sink.by_kind["grounder"]
    assert (k.calls, k.input_tokens, k.output_tokens, k.cost_usd) == (1, 500, 8, 0.001)

    # The Resolver counts into whichever task is running; with none, nowhere.
    chooser = FakeDecider({"target": "none of these"})
    for current in (sink, None):
        resolver = Resolver(None, g, lambda: frame, chooser=chooser, usage=lambda c=current: c)
        asyncio.run(resolver.find("OK", wait_s=0))
    assert sink.by_kind["grounder"].calls == 2


def test_speech_to_text_is_counted_in_audio_seconds():
    from freefall.audio.stt import FakeSTT, OpenAITranscription

    sink = UsageSink()
    pcm = b"\x01\x00" * 24000  # 1 s at 24 kHz
    asyncio.run(FakeSTT("open the mail app").transcribe(pcm, 24000, usage=sink))
    k = sink.by_kind["stt"]
    assert (k.calls, k.audio_s, k.input_tokens, k.cost_usd) == (1, 1.0, None, None)
    assert "partial" not in sink.wire(1, False)  # seconds are the measure; no tokens expected

    # A provider that reports tokens: they are added, and the seconds stay.
    http = httpx.AsyncClient(
        transport=httpx.MockTransport(
            lambda r: httpx.Response(200, json={"text": "hi", "usage": {"input_tokens": 12, "output_tokens": 3}})
        )
    )
    old = _http.client
    try:
        import freefall.audio.stt as stt_mod

        stt_mod.client = lambda base_url="": http
        asyncio.run(OpenAITranscription("whisper-1", "k", "http://x").transcribe(pcm, 24000, usage=sink))
    finally:
        stt_mod.client = old
    k = sink.by_kind["stt"]
    assert (k.calls, k.audio_s, k.input_tokens, k.output_tokens) == (2, 2.0, 12, 3)
    assert sink.wire(1, False)["by_kind"]["stt"]["audio_s"] == 2.0


def test_voice_request_is_marked_voice(monkeypatch):
    import array
    import math

    from freefall.server.session import HEADER

    pcm = array.array("h", (int(8000 * math.sin(2 * math.pi * 220 * i / 24000)) for i in range(24000))).tobytes()

    async def run():
        async with session(monkeypatch) as ws:
            await ws.send(HEADER.pack(2, 0.1, 1) + pcm)
            await send(ws, "input.audio.end")
            voice = await finished(ws)
            await send(ws, "input.text.append", text="scroll up")
            typed = await finished(ws, not_task=[voice["task_id"]])
            return voice, typed

    voice, typed = asyncio.run(run())
    assert voice["usage"]["modality"] == "voice"
    assert voice["usage"]["by_kind"]["stt"] == {"calls": 1, "audio_s": pytest.approx(1.0)}
    assert "stt" in voice["usage"]["scope"]
    assert typed["usage"]["modality"] == "text" and "stt" not in typed["usage"]["scope"]


def test_by_kind_sums_to_the_totals():
    u = UsageSink()
    u.add_call(SimpleNamespace(input_tokens=100, output_tokens=10, cost_usd=0.002))
    u.record("decider", input_tokens=20, output_tokens=2)
    u.record("grounder", input_tokens=7, output_tokens=1, cost_usd=0.001)
    u.record("stt", audio_s=1.5)
    u.record("live", input_tokens=5, output_tokens=5)
    wire = u.wire(10, False)
    by = wire["by_kind"]
    assert wire["scope"] == ["planner", "decider", "grounder", "stt", "live"] == list(by)
    assert wire["model_calls"] == sum(k["calls"] for k in by.values()) == 5
    for field in ("input_tokens", "output_tokens"):
        assert wire[field] == sum(k.get(field, 0) for k in by.values())
    assert wire["cost_usd"] == pytest.approx(sum(k.get("cost_usd", 0) for k in by.values()))
    assert "partial" not in wire
    u.record("decider")  # a call that reported nothing: totals are a lower bound
    assert u.wire(10, False)["partial"] is True


# ------------------------------------------------ cached input tokens and images


def test_cached_input_tokens_are_read_from_each_providers_spelling():
    from freefall.usage import cached_tokens

    assert cached_tokens({"prompt_tokens": 9, "prompt_tokens_details": {"cached_tokens": 6}}) == 6  # OpenAI, OpenRouter
    assert cached_tokens({"input_tokens": 9, "input_tokens_details": {"cached_tokens": 5}}) == 5  # Responses API
    assert cached_tokens({"input_tokens": 3, "cache_read_input_tokens": 800}) == 800  # Anthropic
    assert cached_tokens({"promptTokenCount": 9, "cachedContentTokenCount": 7}) == 7  # Gemini
    assert cached_tokens({"inputTokens": 9, "cachedInputTokens": 4}) == 4  # Codex
    assert cached_tokens({"prompt_tokens": 9}) is None  # not reported: unknown, not zero
    assert cached_tokens({"prompt_tokens_details": {"cached_tokens": "many"}}) is None
    assert cached_tokens(None) is None


def test_providers_carry_the_cache_numbers_they_report():
    from freefall.providers.openai_compatible import OpenAICompatibleProvider

    p = OpenRouterProvider("some/model", "key", "http://x")
    p.timing = StreamTiming()
    p.read_usage({"prompt_tokens": 100, "completion_tokens": 3, "prompt_tokens_details": {"cached_tokens": 64}})
    assert p.timing.cached_input_tokens == 64
    p.timing = StreamTiming()
    p.read_usage({"prompt_tokens": 100, "completion_tokens": 3})
    assert p.timing.cached_input_tokens is None
    assert issubclass(OpenRouterProvider, OpenAICompatibleProvider)


def test_cached_tokens_and_images_are_counted_per_kind_and_in_the_totals():
    from freefall.types import Frame
    from freefall.usage import image_stats

    u = UsageSink()
    shots = [Frame(b"x", 1280, 800, 0.0), Frame(b"x", 640, 400, 0.0)]
    u.add_call(SimpleNamespace(input_tokens=1000, output_tokens=5, cached_input_tokens=800, cost_usd=None), shots)
    u.add_call(SimpleNamespace(input_tokens=1000, output_tokens=5, cached_input_tokens=None, cost_usd=None), shots[:1])
    u.record("decider", input_tokens=50, output_tokens=2, cached_input_tokens=10, images=1, image_px=100)
    u.record("stt", audio_s=1.0)  # no images, no cache numbers
    wire = u.wire(1, False)
    planner = wire["by_kind"]["planner"]
    assert planner["cached_input_tokens"] == 800  # the call that did not say adds nothing
    assert (planner["images"], planner["image_px"]) == (3, 1280 * 800 * 2 + 640 * 400)
    assert "cached_input_tokens" not in wire["by_kind"]["stt"] and "images" not in wire["by_kind"]["stt"]
    assert wire["cached_input_tokens"] == 810 and wire["images"] == 4
    assert wire["image_px"] == planner["image_px"] + 100
    # Unknown stays unknown: nothing reported, nothing written.
    bare = UsageSink()
    bare.add_call(SimpleNamespace(input_tokens=1, output_tokens=1, cost_usd=None))
    assert not {"cached_input_tokens", "images", "image_px"} & bare.wire(1, False).keys()
    # A frame that does not say its size gives a count but no pixels.
    odd = UsageSink()
    odd.record("grounder", input_tokens=1, output_tokens=1, **image_stats([object()]))
    assert odd.wire(1, False)["by_kind"]["grounder"] == {"calls": 1, "input_tokens": 1, "output_tokens": 1, "images": 1}


def test_decider_and_grounder_calls_report_the_images_they_were_sent(monkeypatch):
    from freefall.types import Frame

    frame = Frame(b"\xff\xd8jpeg", 100, 50, 0.0)
    sink = UsageSink()
    asyncio.run(
        StructuredDecider(AnswerProvider(input_tokens=40, output_tokens=6, cached_input_tokens=30)).decide(
            [step_done()], images=[frame, frame], usage=sink
        )
    )
    k = sink.by_kind["decider"]
    assert (k.cached_input_tokens, k.images, k.image_px) == (30, 2, 10000)
    sink = UsageSink()
    brain, *_ = make_brain('click 10 10\ndone "ok"\n', FakeDecider({"risk": 0}))
    brain.usage = sink
    asyncio.run(brain.run("test"))
    assert sink.by_kind["planner"].images >= 1 and sink.by_kind["planner"].image_px > 0


# ------------------------------------------- the tray's path: transcribe_only, then text


def speech(seconds=1.0):
    import array
    import math

    n = int(24000 * seconds)
    return array.array("h", (int(8000 * math.sin(2 * math.pi * 220 * i / 24000)) for i in range(n))).tobytes()


async def transcribe(ws, seconds=1.0):
    """Push-to-talk the way the tray does it: audio, then a transcribe_only end."""
    from freefall.server.session import HEADER

    await ws.send(HEADER.pack(2, 0.1, 1) + speech(seconds))
    await send(ws, "input.audio.end", transcribe_only=True)
    async with asyncio.timeout(5):
        while True:
            event = json.loads(await ws.recv())
            if event["type"] == "live.transcript" and event["data"]["role"] == "user":
                return event["data"]


def test_transcribe_only_reports_its_usage_and_the_task_absorbs_it_once(monkeypatch):
    async def run():
        async with session(monkeypatch) as ws:
            heard = await transcribe(ws, 2.0)
            await send(ws, "input.text.append", text="scroll up", transcript_id=heard["id"])
            first = await finished(ws)
            # The same id again: already used, so this task is plain text.
            await send(ws, "input.text.append", text="scroll down", transcript_id=heard["id"])
            second = await finished(ws, not_task=[first["task_id"]])
            await send(ws, "input.text.append", text="scroll up", transcript_id="nope")
            third = await finished(ws, not_task=[first["task_id"], second["task_id"]])
            return heard, first, second, third

    heard, first, second, third = asyncio.run(run())
    assert heard["usage"] == {"calls": 1, "audio_s": pytest.approx(2.0)} and heard["id"]
    assert first["usage"]["modality"] == "voice"
    assert first["usage"]["by_kind"]["stt"] == {"calls": 1, "audio_s": pytest.approx(2.0)}
    for later in (second, third):  # reused and unknown ids are ignored: no double counting
        assert later["usage"]["modality"] == "text" and "stt" not in later["usage"]["scope"]


def test_asserted_voice_without_a_transcript_marks_voice_and_absorbs_nothing(monkeypatch):
    async def run():
        async with session(monkeypatch) as ws:
            # Heard by this session but run as words another session asserts were spoken.
            heard = await transcribe(ws, 2.0)
            await send(ws, "input.text.append", text="scroll up", modality="voice")
            voiced = await finished(ws)
            # The transcript is still there for a task that names it.
            await send(ws, "input.text.append", text="scroll down", transcript_id=heard["id"], modality="voice")
            named = await finished(ws, not_task=[voiced["task_id"]])
            return voiced, named

    voiced, named = asyncio.run(run())
    assert voiced["usage"]["modality"] == "voice"
    assert "stt" not in voiced["usage"]["scope"] and "stt" not in voiced["usage"].get("by_kind", {})
    assert named["usage"]["modality"] == "voice" and named["usage"]["by_kind"]["stt"]["calls"] == 1


def test_modality_on_text_must_be_voice(monkeypatch):
    async def run():
        async with session(monkeypatch) as ws:
            await send(ws, "input.text.append", text="scroll up", modality="loud")
            async with asyncio.timeout(5):
                while True:
                    event = json.loads(await ws.recv())
                    if event["type"] == "error":
                        return event["data"]

    assert asyncio.run(run())["code"]


def test_a_stop_utterance_reports_its_usage_on_the_transcript(monkeypatch):
    from freefall.server.session import HEADER

    async def run():
        async with session(monkeypatch, stt="fake:stop") as ws:
            await ws.send(HEADER.pack(2, 0.1, 1) + speech())
            await send(ws, "input.audio.end")  # a spoken request that is not transcribe_only
            async with asyncio.timeout(5):
                while True:
                    event = json.loads(await ws.recv())
                    if event["type"] == "live.transcript":
                        return event["data"], ws.brain_session.transcripts

    heard, pending = asyncio.run(run())
    assert heard["text"] == "stop" and heard["usage"]["calls"] == 1 and heard["id"]
    assert pending == {}  # nothing waits for a task: it is reported, not kept


def test_cache_writes_are_counted_apart_from_cache_reads():
    from freefall.usage import cache_written_tokens

    assert cache_written_tokens({"cache_creation_input_tokens": 120}) == 120
    assert cache_written_tokens({"cache_read_input_tokens": 5}) is None
    u = UsageSink()
    u.add_call(SimpleNamespace(input_tokens=10, output_tokens=1, cached_input_tokens=800, cache_write_input_tokens=120))
    u.record("decider", input_tokens=1, output_tokens=1, cache_write_input_tokens=30)
    wire = u.wire(1, False)
    assert wire["by_kind"]["planner"]["cache_write_input_tokens"] == 120
    assert wire["cache_write_input_tokens"] == 150 and wire["cached_input_tokens"] == 800
    bare = UsageSink()
    bare.add_call(SimpleNamespace(input_tokens=1, output_tokens=1))
    assert "cache_write_input_tokens" not in bare.wire(1, False)


# --------------------------------------- real-shaped provider replies (fix round 2)


def sse(*events):
    return "".join(f"data: {json.dumps(e)}\n\n" for e in events)


def serve(monkeypatch, handler):
    """Route the providers' HTTP through `handler` (request -> httpx.Response)."""

    http = httpx.AsyncClient(transport=httpx.MockTransport(handler))
    monkeypatch.setattr(_http, "client", lambda base_url="": http)
    return http


async def drain(provider, **kw):
    from freefall.providers.base import Message

    return [c async for c in provider.stream([Message("user", "hi")], **kw)]


def test_anthropic_input_tokens_include_the_cache_and_cache_parts_are_reported(monkeypatch):
    from freefall.providers.anthropic import AnthropicProvider

    body = sse(
        {
            "type": "message_start",
            "message": {
                "id": "m",
                "usage": {
                    "input_tokens": 12,
                    "cache_creation_input_tokens": 300,
                    "cache_read_input_tokens": 4000,
                    "output_tokens": 1,
                },
            },
        },
        {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "ok"}},
        {"type": "message_delta", "delta": {}, "usage": {"output_tokens": 9}},
        {"type": "message_stop"},
    )
    serve(monkeypatch, lambda r: httpx.Response(200, text=body))
    p = AnthropicProvider("claude", "k", "https://x")
    asyncio.run(drain(p))
    t = p.timing
    assert (t.input_tokens, t.cached_input_tokens, t.cache_write_input_tokens, t.output_tokens) == (4312, 4000, 300, 9)
    sink = UsageSink()
    sink.add_call(t)
    wire = sink.wire(1, False)
    assert wire["input_tokens"] == 4312 and wire["cached_input_tokens"] + wire["cache_write_input_tokens"] <= 4312


def test_gemini_counts_thinking_tokens_and_cache_and_records_a_retried_request(monkeypatch):
    from freefall.providers.gemini import GeminiProvider

    reply = sse(
        {
            "candidates": [{"content": {"parts": [{"text": "ok"}]}}],
            "usageMetadata": {
                "promptTokenCount": 500,
                "candidatesTokenCount": 7,
                "thoughtsTokenCount": 40,
                "cachedContentTokenCount": 320,
            },
        }
    )
    calls = []

    def handler(request):
        calls.append(request)
        if len(calls) == 1:
            return httpx.Response(400, json={"error": {"status": "INVALID_ARGUMENT"}})
        return httpx.Response(200, text=reply)

    serve(monkeypatch, handler)
    p = GeminiProvider("gemini-3.5-flash", "k", "https://x", thinking={"thinkingBudget": 0})
    asyncio.run(drain(p))
    assert len(calls) == 2 and p.timing.earlier_requests == 1
    assert (p.timing.input_tokens, p.timing.output_tokens, p.timing.cached_input_tokens) == (500, 47, 320)
    sink = UsageSink()
    sink.add_call(p.timing)
    wire = sink.wire(1, False)
    assert wire["model_calls"] == 2 and wire["output_tokens"] == 47  # both requests are calls
    assert wire["by_kind"]["planner"]["cached_input_tokens"] == 320


def test_the_responses_api_populates_cached_input_tokens(monkeypatch):
    from freefall.providers.openai_responses import OpenAIResponses

    body = sse(
        {"type": "response.output_text.delta", "delta": "ok"},
        {
            "type": "response.completed",
            "response": {
                "usage": {"input_tokens": 900, "output_tokens": 4, "input_tokens_details": {"cached_tokens": 640}}
            },
        },
    )
    real = httpx.AsyncClient
    monkeypatch.setattr(
        "freefall.providers.openai_responses.httpx.AsyncClient",
        lambda **kw: real(transport=httpx.MockTransport(lambda r: httpx.Response(200, text=body)), **kw),
    )
    p = OpenAIResponses(api_key="k", base_url="https://x")
    asyncio.run(drain(p))
    assert (p.timing.input_tokens, p.timing.cached_input_tokens) == (900, 640)


def test_codex_populates_cached_input_tokens():
    from test_chatgpt_provider import note, run_memory

    async def turn(t):
        await t.from_codex.put(note("item/agentMessage/delta", itemId="a", delta="ok"))
        await t.from_codex.put(
            note(
                "thread/tokenUsage/updated",
                tokenUsage={"last": {"inputTokens": 1200, "outputTokens": 30, "cachedInputTokens": 700}},
            )
        )
        await t.from_codex.put(note("turn/completed", turn={"id": "U", "status": "completed"}))

    seen = {}

    async def consume(p):
        out = await drain(p)
        seen["timing"] = p.timing
        return out

    run_memory(turn, consume)
    assert (seen["timing"].input_tokens, seen["timing"].cached_input_tokens) == (1200, 700)


def test_a_failed_decider_request_is_still_a_counted_call(monkeypatch):
    http = httpx.AsyncClient(transport=httpx.MockTransport(lambda r: httpx.Response(500, json={})))
    monkeypatch.setattr("freefall.decide.openai_decisions.client", lambda base_url="": http)
    sink = UsageSink()
    with pytest.raises(httpx.HTTPStatusError):
        asyncio.run(OpenAIDecisions(api_key="k").decide([step_done()], usage=sink))
    assert sink.by_kind["decider"].calls == 1 and sink.wire(1, False)["partial"] is True


def test_image_px_is_dropped_once_any_counted_image_lacks_it():
    u = UsageSink()
    u.record("decider", input_tokens=1, output_tokens=1, images=1, image_px=100)
    assert u.wire(1, False)["image_px"] == 100
    u.record("decider", input_tokens=1, output_tokens=1, images=1)  # a frame that did not say its size
    wire = u.wire(1, False)
    assert wire["images"] == 2 and "image_px" not in wire and "image_px" not in wire["by_kind"]["decider"]
    other = UsageSink()
    other.record("planner", input_tokens=1, output_tokens=1, images=1, image_px=50)
    other.absorb(u)  # unknown stays unknown after merging
    assert "image_px" not in other.wire(1, False)
    assert other.wire(1, False)["by_kind"]["planner"]["image_px"] == 50  # a kind that knows everything keeps it


def test_the_fake_decider_tolerates_image_numbers_in_its_reported_dict():
    from freefall.types import Frame

    d = FakeDecider({"step_done": 0.9})
    d.reported = dict(input_tokens=1, output_tokens=1, images=5, image_px=7)
    sink = UsageSink()
    asyncio.run(d.decide([step_done()], images=[Frame(b"x", 2, 2, 0.0)], usage=sink))
    assert (sink.by_kind["decider"].images, sink.by_kind["decider"].image_px) == (5, 7)


@pytest.mark.parametrize("status", [200, 500])
def test_nemotron_and_gemini_decisions_count_their_calls(monkeypatch, status):
    from freefall.decide.base import MalformedDecision
    from freefall.decide.gemini_decisions import GeminiDecider
    from freefall.decide.nemotron import NemotronDecider

    body = {"usage": {"total_input_tokens": 321, "total_output_tokens": 0}}
    http = httpx.AsyncClient(transport=httpx.MockTransport(lambda r: httpx.Response(status, json=body)))
    monkeypatch.setattr("freefall.decide.gemini_decisions.client", lambda base_url="": http)
    monkeypatch.setattr("freefall.decide.nemotron.client", lambda base_url="": http)
    for decider, tokens in ((GeminiDecider(api_key="k"), 321), (NemotronDecider(), None)):
        sink = UsageSink()
        with pytest.raises(
            (RuntimeError, MalformedDecision)
        ):  # no answers in the body: a failed decision, still a counted call
            asyncio.run(decider.decide([step_done()], text="done?", usage=sink))
        k = sink.by_kind["decider"]
        assert (k.calls, k.input_tokens) == (1, tokens)


def test_an_early_transcription_is_counted_even_when_it_is_discarded():
    from freefall.audio.early import EarlyTranscriber
    from freefall.audio.stt import FakeSTT

    async def run():
        sink = UsageSink()
        early = EarlyTranscriber(FakeSTT("open Notes"), 24000, usage=sink)
        early._start(b"\0\0" * 24000)
        await asyncio.sleep(0)
        await early._task
        early._valid = False  # they went on talking
        assert await early.take() is None
        assert sink.by_kind["stt"].calls == 1 and sink.by_kind["stt"].audio_s == 1.0

    asyncio.run(run())
