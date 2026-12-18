"""One-shot local vision pointer: a fake OpenAI-compatible endpoint, no model."""

import asyncio
import json
from io import BytesIO

import httpx
import pytest
from PIL import Image

from freefall.capture.ring import FrameRing
from freefall.cli import main
from freefall.config import Config
from freefall.point import PointerError, get_pointer, pointer_url
from freefall.point.vlm import VlmPointer
from freefall.providers import _http
from freefall.server.session import Session
from freefall.types import Frame

W, H = 400, 300
SPEC = "vlm:ollama:qwen3-vl"


def jpeg(size=(W, H)):
    buf = BytesIO()
    Image.new("RGB", size, (200, 200, 200)).save(buf, "JPEG")
    return buf.getvalue()


def ring():
    r = FrameRing()
    r.push(Frame(jpeg(), W, H, 0.0), seq=1)
    return r


class FakeEndpoint:
    """Stands in for /chat/completions; remembers the requests."""

    def __init__(self, reply):
        self.reply = reply
        self.requests: list[httpx.Request] = []

    def __call__(self, request):
        self.requests.append(request)
        return httpx.Response(200, json={"choices": [{"message": {"content": self.reply}}]})

    def body(self):
        return json.loads(self.requests[0].content)


@pytest.fixture
def endpoint(monkeypatch):
    def make(reply):
        fake = FakeEndpoint(reply)
        client = httpx.AsyncClient(transport=httpx.MockTransport(fake))
        monkeypatch.setattr(_http, "client", lambda base_url="": client)
        return fake

    return make


async def run(pointer, instruction="Click the Search button", **kw):
    lines = []

    async def dispatch(line):
        lines.append(line)
        return True

    result = await pointer.point(instruction, frames=ring(), dispatch=dispatch, **kw)
    return result, lines


def pointer(cfg=None):
    return get_pointer(SPEC, cfg or Config())


def test_vlm_point_clicks_the_returned_coordinate(endpoint):
    fake = endpoint('Sure! ```json\n{"x": 120, "y": 45}\n```')
    result, lines = asyncio.run(run(pointer()))
    assert lines == ["click 120 45"] and result.status == "done" and result.lines == lines
    body = fake.body()
    assert body["model"] == "qwen3-vl" and body["stream"] is False
    parts = body["messages"][-1]["content"]
    assert parts[0]["image_url"]["url"].startswith("data:image/jpeg;base64,")
    text = next(p["text"] for p in parts if p["type"] == "text")
    assert "Click the Search button" in text and "JSON only" in text and f"{W}x{H}" in text
    assert str(fake.requests[0].url) == "http://localhost:11434/v1/chat/completions"
    assert result.first_press_ms is not None and result.step_ms and result.steps == 1


def test_vlm_point_moves_when_the_instruction_says_point_or_hover(endpoint):
    endpoint('{"x": 10, "y": 20}')
    _, lines = asyncio.run(run(pointer(), "Point at the Apply button"))
    assert lines == ["move 10 20"]
    _, lines = asyncio.run(run(pointer(), "hover over the menu"))
    assert lines == ["move 10 20"]


def test_vlm_point_stops_after_the_press_in_dry_run(endpoint):
    endpoint('{"x": 10, "y": 20}')
    result, _ = asyncio.run(run(pointer(), stop_after_press=True))
    assert result.status == "pressed"


@pytest.mark.parametrize(
    "reply",
    ['{"x": 400, "y": 10}', '{"x": 10, "y": 300}', '{"x": -1, "y": 10}', '{"x": true, "y": 10}', '{"x": "5", "y": 1}'],
)
def test_vlm_point_refuses_coordinates_outside_the_frame(endpoint, reply):
    endpoint(reply)
    result, lines = asyncio.run(run(pointer()))
    assert lines == [] and result.status == "error" and "frame" in result.detail


def test_vlm_point_none_reports_not_found(endpoint):
    endpoint('I cannot see it. {"none": true}')
    result, lines = asyncio.run(run(pointer()))
    assert lines == [] and result.status == "impossible" and "not found" in result.detail


def test_vlm_point_unreadable_reply_is_an_error(endpoint):
    endpoint("The button is at the top.")
    result, lines = asyncio.run(run(pointer()))
    assert lines == [] and result.status == "error"


def test_vlm_point_server_error_is_an_error_without_secrets(monkeypatch):
    client = httpx.AsyncClient(transport=httpx.MockTransport(lambda r: httpx.Response(500, text="boom")))
    monkeypatch.setattr(_http, "client", lambda base_url="": client)
    result, lines = asyncio.run(run(pointer()))
    assert lines == [] and result.status == "error" and "500" in result.detail
    assert result.model_calls == 1  # the request was sent, so it counts
    assert result.input_tokens is None and result.output_tokens is None


def test_vlm_point_a_denied_line_stops(endpoint):
    endpoint('{"x": 1, "y": 2}')

    async def go():
        async def deny(line):
            return False

        return await pointer().point("Click OK", frames=ring(), dispatch=deny)

    assert asyncio.run(go()).status == "stopped"


def test_vlm_point_guard_blocks_a_frame_before_the_request(endpoint):
    fake = endpoint('{"x": 1, "y": 2}')
    p = VlmPointer("ollama", "m", Config(), guard=lambda j: (_ for _ in ()).throw(ValueError("lit outside")))
    result, lines = asyncio.run(run(p))
    assert result.status == "error" and "lit outside" in result.detail and fake.requests == []


def test_vlm_point_needs_private_mode_like_dexter():
    cfg = Config(pointer=SPEC)
    s = Session.__new__(Session)
    s.cfg, s.target_app, s.local = cfg, "FixtureApp", False
    s.capture_mode = "screen"
    assert s.pointer() is None  # whole-screen capture: never
    s.capture_mode = "app"
    assert isinstance(s.pointer(), VlmPointer)
    s.target_app = None
    assert s.pointer() is None


def test_vlm_spec_uses_the_vendor_base_url_checks(monkeypatch):
    cfg = Config()
    assert pointer_url(SPEC, cfg) == "http://localhost:11434/v1"
    assert pointer_url("vlm:openrouter:google/gemini-3.1-flash-lite", cfg) == "https://openrouter.ai/api/v1"
    with pytest.raises(PointerError, match="vlm:<vendor>:<model>"):
        pointer_url("vlm:ollama", cfg)  # no model
    with pytest.raises(PointerError, match="has none"):
        pointer_url("vlm:nowhere:m", cfg)  # no base URL for the vendor
    monkeypatch.delenv("FREEFALL_ALLOW_CLEARTEXT_BASE_URL", raising=False)
    cleartext = Config(base_urls={"vllm": "http://10.0.0.5:8000/v1"})
    with pytest.raises(PointerError, match="cleartext"):
        pointer_url("vlm:vllm:m", cleartext)
    with pytest.raises(PointerError):
        pointer_url("vlm:vllm:m", Config(base_urls={"vllm": "https://me:pw" + chr(64) + "gpu.example/v1"}))
    with pytest.raises(PointerError):
        pointer_url("vlm:anthropic:m", Config(base_urls={"anthropic": "ftp://x/v1"}))


def test_pointer_time_times_a_vlm_point(endpoint, capsys):
    fake = endpoint('{"x": 200, "y": 150}')
    assert main(["pointer-time", "--pointer", SPEC]) == 0
    out = json.loads(capsys.readouterr().out)
    assert out["ms"] >= 0
    assert len(fake.requests) == 1  # one request, nothing clicked


def test_pointer_time_reports_failure_with_exit_1(monkeypatch, capsys):
    client = httpx.AsyncClient(transport=httpx.MockTransport(lambda r: httpx.Response(500, text="boom")))
    monkeypatch.setattr(_http, "client", lambda base_url="": client)
    assert main(["pointer-time", "--pointer", SPEC]) == 1
    assert capsys.readouterr().err.count("\n") == 1


def test_pointer_time_without_a_pointer_exits_1(capsys):
    assert main(["pointer-time"]) == 1
    assert "needs" in capsys.readouterr().err


def test_vlm_call_usage_is_counted_when_reported_and_left_unknown_when_not(endpoint, monkeypatch):
    from freefall.usage import TaskUsage

    client = httpx.AsyncClient(
        transport=httpx.MockTransport(
            lambda r: httpx.Response(
                200,
                json={
                    "choices": [{"message": {"content": '{"x": 5, "y": 6}'}}],
                    "usage": {"prompt_tokens": 900, "completion_tokens": 12, "cost": 0.0004},
                },
            )
        )
    )
    monkeypatch.setattr(_http, "client", lambda base_url="": client)
    result, _ = asyncio.run(run(pointer()))
    usage = TaskUsage()
    usage.add_pointer_result(result)
    assert (usage.model_calls, usage.input_tokens, usage.output_tokens, usage.cost_usd) == (1, 900, 12, 0.0004)
    assert usage.pointer_counted
    assert usage.by_kind["pointer"].images == 1 and usage.by_kind["pointer"].image_px > 0  # the frame it was sent

    endpoint('{"x": 5, "y": 6}')  # no usage object
    result, _ = asyncio.run(run(pointer()))
    bare = TaskUsage()
    bare.add_pointer_result(result)
    assert bare.model_calls == 1 and bare.input_tokens is None and bare.cost_usd is None

    other = TaskUsage()
    other.add_pointer_result(type("R", (), {})())  # a Dexter result reports no model call
    assert other.model_calls == 0 and not other.pointer_counted


def test_pointer_time_dexter_without_timing_support_says_so(monkeypatch, capsys):
    import builtins

    real_import = builtins.__import__

    def no_time_step(name, globals=None, locals=None, fromlist=(), level=0):
        if name.endswith("point.dexter") and fromlist and "time_step" in fromlist:
            raise ImportError("cannot import name 'time_step'")
        return real_import(name, globals, locals, fromlist, level)

    monkeypatch.setattr(builtins, "__import__", no_time_step)
    assert main(["pointer-time", "--url", "ws://127.0.0.1:8770/ws"]) == 1
    err = capsys.readouterr().err
    assert "not available in this build" in err and "cannot import" not in err
