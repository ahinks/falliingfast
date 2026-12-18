"""VlmPointer: a one-shot pointer lane backed by a vision model.

One request to an OpenAI-compatible endpoint (Ollama, LM Studio, vLLM, a hosted
vendor) with the newest target-app frame: the model answers with one pixel
coordinate, and this lane dispatches one `click X Y` (or `move X Y` for "point
at" and "hover"). No loop, no steps.

Privacy is the same as the Dexter lane: frames come only from the session ring
(target-app frames, Private mode only), the optional guard box checks the frame
before it leaves the brain, and the vendor's base URL passes Config.base_url's
checks (https, or loopback http unless the owner opted in).
"""

from __future__ import annotations

import base64
import json
import re
import time
from collections.abc import Awaitable, Callable

from ..config import Config
from ..providers import _http
from ..providers.base import ProviderError
from ..providers.openai_compatible import OLLAMA_THINK_OFF, create
from ..usage import cached_tokens
from .dexter import PointerError, PointResult

MAX_TOKENS = 60
REQUEST_TIMEOUT_S = 30.0
HOVER = re.compile(r"\s*(point|hover)\b", re.I)

PROMPT = (
    "You see one screenshot, {w}x{h} pixels, origin at the top left. Instruction: {instruction}\n"
    "Find the one place on the screenshot that the instruction targets. Answer with JSON only, no other text:\n"
    '{{"x": <int>, "y": <int>}} for that place in screenshot pixels, or {{"none": true}} if it is not visible.'
)


def parse_reply(text: str) -> dict | None:
    """The first JSON object in a reply that wraps it in prose or code fences."""
    decoder = json.JSONDecoder()
    for i, ch in enumerate(text):
        if ch != "{":
            continue
        try:
            obj, _ = decoder.raw_decode(text, i)
        except ValueError:
            continue
        if isinstance(obj, dict) and (obj.get("none") is True or ("x" in obj and "y" in obj)):
            return obj
    return None


def _is_int(v) -> bool:
    return isinstance(v, int) and not isinstance(v, bool)


def spec_parts(rest: str) -> tuple[str, str]:
    vendor, _, model = rest.partition(":")
    vendor, model = vendor.strip().lower(), model.strip()
    if not vendor or not model:
        raise PointerError("pointer vlm needs vlm:<vendor>:<model> (for example vlm:ollama:qwen3-vl)")
    return vendor, model


def check_vendor(vendor: str, cfg: Config) -> str:
    """The vendor's checked base URL, or a PointerError that never echoes it."""
    try:
        url = cfg.base_url(vendor)
    except ValueError as exc:
        raise PointerError(str(exc)) from None
    if not url:
        raise PointerError(f"pointer vlm needs an OpenAI-compatible vendor with a base URL; {vendor!r} has none")
    return url


class VlmPointer:
    name = "vlm"

    def __init__(
        self,
        vendor: str,
        model: str,
        cfg: Config,
        *,
        guard: Callable[[bytes], None] | None = None,
        max_seconds: float | None = None,
    ):
        self.vendor, self.model = vendor, model
        self.guard = guard
        self.timeout = min(max_seconds or REQUEST_TIMEOUT_S, REQUEST_TIMEOUT_S)
        self.base_url = check_vendor(vendor, cfg)
        self._provider = create(model, cfg, vendor)

    def _payload(self, frame, instruction: str) -> dict:
        url = "data:image/jpeg;base64," + base64.b64encode(frame.jpeg).decode()
        text = PROMPT.format(w=frame.width, h=frame.height, instruction=instruction.strip())
        payload = {
            "model": self.model,
            "messages": [
                {
                    "role": "user",
                    "content": [{"type": "image_url", "image_url": {"url": url}}, {"type": "text", "text": text}],
                }
            ],
            "max_tokens": MAX_TOKENS,
            "temperature": 0,
            "stream": False,
        }
        if self._provider.think_off:
            payload.update(OLLAMA_THINK_OFF)
        return payload

    async def ask(self, frame, instruction: str) -> tuple[str, dict]:
        """One request. Returns (reply text, the endpoint's usage object)."""
        data = await _http.post_json(
            f"{self.base_url}/chat/completions",
            headers=self._provider.headers(),
            payload=self._payload(frame, instruction),
            base_url=self.base_url,
            timeout=self.timeout,
        )
        try:
            text = data["choices"][0]["message"]["content"] or ""
        except (KeyError, IndexError, TypeError):
            raise ProviderError("the vision model sent no answer") from None
        usage = data.get("usage")
        return str(text), usage if isinstance(usage, dict) else {}

    async def point(
        self,
        instruction: str,
        *,
        frames,
        dispatch: Callable[[str], Awaitable[bool]],
        should_stop: Callable[[], bool] = lambda: False,
        stop_after_press: bool = False,
    ) -> PointResult:
        if not instruction.strip():
            return PointResult("error", "empty instruction")
        frame = frames.newest()
        if frame is None:
            return PointResult("error", "no frame")
        if self.guard is not None:
            try:
                self.guard(frame.jpeg)
            except Exception as exc:
                return PointResult("error", f"frame guard: {str(exc)[:200]}")
        if should_stop():
            return PointResult("stopped", "interrupted")
        t0 = time.perf_counter()
        sent = dict(images=1, image_px=frame.width * frame.height)
        try:
            text, usage = await self.ask(frame, instruction)
        except ProviderError as exc:
            # The request was sent: it counts as a model call (tokens unknown).
            return PointResult("error", str(exc)[:300], model_calls=1, **sent)
        except Exception as exc:
            return PointResult("error", f"vision model request: {type(exc).__name__}", model_calls=1, **sent)
        ms = (time.perf_counter() - t0) * 1000
        result = PointResult("error", steps=1, step_ms=[ms], inference_ms=[ms], setup_ms=0.0, model_calls=1, **sent)
        result.cached_input_tokens = cached_tokens(usage)
        result.input_tokens = _number(usage.get("prompt_tokens"))
        result.output_tokens = _number(usage.get("completion_tokens"))
        result.cost_usd = _number(usage.get("cost"))
        reply = parse_reply(text)
        if reply is None:
            result.detail = "the vision model did not answer with JSON"
            return result
        if reply.get("none") is True:
            result.status, result.detail = "impossible", "target not found in the frame"
            return result
        x, y = reply["x"], reply["y"]
        if not (_is_int(x) and _is_int(y) and 0 <= x < frame.width and 0 <= y < frame.height):
            result.detail = f"the vision model answered outside the {frame.width}x{frame.height} frame"
            return result
        if should_stop():
            result.status, result.detail = "stopped", "interrupted"
            return result
        line = f"{'move' if HOVER.match(instruction) else 'click'} {x} {y}"
        result.lines.append(line)
        try:
            ok = await dispatch(line)
        except Exception as exc:
            ok = False
            result.detail = f"command not run: {type(exc).__name__}"
        if not ok:
            result.status = "stopped"
            result.detail = result.detail or f"command not run: {line}"
            return result
        if line.startswith("click"):
            result.first_press_ms = (time.perf_counter() - t0) * 1000
        result.status = "pressed" if stop_after_press and line.startswith("click") else "done"
        return result


def _number(v) -> int | float | None:
    return v if isinstance(v, (int, float)) and not isinstance(v, bool) else None


async def time_point(spec: str, cfg: Config) -> float:
    """Milliseconds for one request on a synthetic frame. Nothing is clicked."""
    from io import BytesIO

    from PIL import Image

    from ..config import split_spec
    from ..types import Frame

    vendor, model = spec_parts(split_spec(spec)[1])
    w, h = 640, 400
    buf = BytesIO()
    Image.new("RGB", (w, h), (235, 235, 235)).save(buf, "JPEG", quality=70)

    class _Ring:
        def newest(self):
            return Frame(buf.getvalue(), w, h, 0.0, 1)

    async def dispatch(line: str) -> bool:
        return True

    t0 = time.perf_counter()
    result = await VlmPointer(vendor, model, cfg).point(
        "Click the middle of the window", frames=_Ring(), dispatch=dispatch
    )
    if result.status == "error":
        raise PointerError(result.detail)
    return (time.perf_counter() - t0) * 1000
