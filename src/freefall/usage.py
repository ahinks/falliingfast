"""What one task has used: model calls, tokens, cost and audio seconds, as the
providers reported them, by kind of call. A number nobody reported stays
unknown (None); nothing is estimated and there is no price table.

One `UsageSink` per task is handed to every component that calls a model (the
planner loop, the deciders, the grounder, the pointer lane, speech to text,
Live). Each reports a finished call with `record(kind, ...)`; a call made
outside any task has no sink and is not counted anywhere."""

from __future__ import annotations

from dataclasses import dataclass

POINTERS = ("dexter", "vlm")
# Every kind of model call, in the order the wire lists them.
KINDS = ("planner", "decider", "grounder", "pointer", "stt", "live")


def _number(value) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def cached_tokens(usage) -> int | None:
    """Input tokens the provider served from its prompt cache, out of a `usage`
    object: OpenAI/OpenRouter/Vercel `prompt_tokens_details.cached_tokens`,
    Responses `input_tokens_details.cached_tokens`, Anthropic
    `cache_read_input_tokens`, Gemini `cachedContentTokenCount`, Codex
    `cachedInputTokens`. None when the provider does not say."""
    if not isinstance(usage, dict):
        return None
    for key in ("cache_read_input_tokens", "cachedContentTokenCount", "cachedInputTokens"):
        if _number(usage.get(key)):
            return usage[key]
    for key in ("prompt_tokens_details", "input_tokens_details"):
        details = usage.get(key)
        if isinstance(details, dict) and _number(details.get("cached_tokens")):
            return details["cached_tokens"]
    return None


def cache_written_tokens(usage) -> int | None:
    """Input tokens written to the provider's prompt cache (billed at their own
    rate): Anthropic `cache_creation_input_tokens`. None when not reported."""
    if isinstance(usage, dict) and _number(usage.get("cache_creation_input_tokens")):
        return usage["cache_creation_input_tokens"]
    return None


def gemini_output_tokens(usage) -> int | None:
    """Gemini's billed output: the candidates plus the thinking tokens it counts apart."""
    if not isinstance(usage, dict) or not _number(usage.get("candidatesTokenCount")):
        return None
    thoughts = usage.get("thoughtsTokenCount")
    return usage["candidatesTokenCount"] + (thoughts if _number(thoughts) else 0)


def reported(usage) -> dict:
    """`record()` keyword numbers out of a provider's `usage` object (OpenAI,
    OpenRouter, Anthropic or Gemini spelling); anything not a number is None."""
    if not isinstance(usage, dict):
        return {}
    pick = lambda *keys: next((usage[k] for k in keys if _number(usage.get(k))), None)  # noqa: E731
    return dict(
        input_tokens=pick("input_tokens", "prompt_tokens", "promptTokenCount"),
        output_tokens=pick("output_tokens", "completion_tokens") or gemini_output_tokens(usage),
        cost_usd=pick("cost", "cost_usd"),
        cached_input_tokens=cached_tokens(usage),
        cache_write_input_tokens=cache_written_tokens(usage),
    )


def image_stats(images) -> dict:
    """`record()` keywords for the frames sent with a call: how many, and their
    total pixels (None when a frame does not say its size)."""
    images = list(images or ())
    sizes = [(getattr(f, "width", None), getattr(f, "height", None)) for f in images]
    known = all(_number(w) and _number(h) for w, h in sizes)
    return dict(images=len(images), image_px=sum(w * h for w, h in sizes) if images and known else None)


@dataclass
class KindUsage:
    calls: int = 0
    input_tokens: int | None = None
    output_tokens: int | None = None
    cost_usd: float | None = None
    audio_s: float | None = None
    cached_input_tokens: int | None = None  # part of the input served from the provider's cache
    cache_write_input_tokens: int | None = None  # input written to the cache (billed at a different rate)
    images: int = 0  # screenshots sent to the model
    image_px: int | None = None  # their total pixels, only while every counted image said its size
    px_unknown: bool = False  # some counted image did not: image_px would be a silent lower bound

    def wire(self) -> dict:
        out: dict = {"calls": self.calls}
        for field in (
            "input_tokens",
            "output_tokens",
            "cached_input_tokens",
            "cache_write_input_tokens",
            "cost_usd",
            "audio_s",
            "image_px",
        ):
            if field == "image_px" and self.px_unknown:
                continue
            if (value := getattr(self, field)) is not None:
                out[field] = value
        if self.images:
            out["images"] = self.images
        return out


def usage_kw(sink: UsageSink | None) -> dict:
    """The `usage=` keyword for a model call, only when something counts it: a
    decider or speech model that does not take it still works uncounted."""
    return {} if sink is None else {"usage": sink}


class UsageSink:
    def __init__(self) -> None:
        self.by_kind: dict[str, KindUsage] = {}
        self.pointer: str | None = None  # the pointer lane that ran, if one did
        self.modality = "text"  # "voice" when the request came from speech
        self.partial = False  # a counted call did not report its tokens: the sums are a lower bound

    def record(
        self,
        kind: str,
        *,
        calls: int = 1,
        input_tokens=None,
        output_tokens=None,
        cost_usd=None,
        audio_s=None,
        cached_input_tokens=None,
        cache_write_input_tokens=None,
        images: int = 0,
        image_px=None,
    ) -> None:
        """One finished model call (or `calls` of them) of this kind. Speech to
        text is measured in audio seconds: its tokens are optional, so a call
        without them does not make the sums partial."""
        if calls <= 0:
            return
        k = self.by_kind.setdefault(kind, KindUsage())
        k.calls += calls
        if kind != "stt" and not (_number(input_tokens) and _number(output_tokens)):
            self.partial = True
        for field, value in (
            ("input_tokens", input_tokens),
            ("output_tokens", output_tokens),
            ("cost_usd", cost_usd),
            ("audio_s", audio_s),
            ("cached_input_tokens", cached_input_tokens),
            ("cache_write_input_tokens", cache_write_input_tokens),
            ("image_px", image_px),
        ):
            if _number(value):
                setattr(k, field, (getattr(k, field) or 0) + value)
        if images > 0 and not _number(image_px):
            k.px_unknown = True
        k.images += max(0, int(images))

    def record_timing(self, kind: str, timing, images=()) -> None:
        """A finished provider call; `timing` is its StreamTiming (or None);
        `images`: the frames it was sent. Requests it retried first (a rejected
        first try) are calls too, with nothing reported."""
        if earlier := getattr(timing, "earlier_requests", 0):
            self.record(kind, calls=earlier)
        self.record(
            kind,
            input_tokens=getattr(timing, "input_tokens", None),
            output_tokens=getattr(timing, "output_tokens", None),
            cost_usd=getattr(timing, "cost_usd", None),
            cached_input_tokens=getattr(timing, "cached_input_tokens", None),
            cache_write_input_tokens=getattr(timing, "cache_write_input_tokens", None),
            **image_stats(images),
        )

    def record_reported(self, kind: str, usage, images=()) -> None:
        """A finished call whose response carried a `usage` object (or none)."""
        self.record(kind, **reported(usage), **image_stats(images))

    def add_call(self, timing, images=()) -> None:
        """One finished planner call; `timing` is the provider's StreamTiming (or None)."""
        self.record_timing("planner", timing, images)

    def add_pointer_result(self, result) -> None:
        """The pointer lane's own model call (vlm), as its endpoint reported it.
        Dexter runs on its own server and reports no model_calls."""
        calls = getattr(result, "model_calls", 0)
        if not calls:
            return
        self.record(
            "pointer",
            calls=calls,
            input_tokens=getattr(result, "input_tokens", None),
            output_tokens=getattr(result, "output_tokens", None),
            cost_usd=getattr(result, "cost_usd", None),
            cached_input_tokens=getattr(result, "cached_input_tokens", None),
            cache_write_input_tokens=getattr(result, "cache_write_input_tokens", None),
            images=getattr(result, "images", 0),
            image_px=getattr(result, "image_px", None),
        )

    def note_pointer(self, name: str) -> None:
        if name in POINTERS:
            self.pointer = name

    def absorb(self, other: "UsageSink") -> None:
        """Add what `other` counted before this task existed (the speech that
        started it) and take over its modality."""
        for kind, k in other.by_kind.items():
            self.record(
                kind,
                calls=k.calls,
                input_tokens=k.input_tokens,
                output_tokens=k.output_tokens,
                cost_usd=k.cost_usd,
                audio_s=k.audio_s,
                cached_input_tokens=k.cached_input_tokens,
                cache_write_input_tokens=k.cache_write_input_tokens,
                images=k.images,
                image_px=None if k.px_unknown else k.image_px,
            )
        self.partial = self.partial or other.partial
        if other.modality == "voice":
            self.modality = "voice"

    @property
    def pointer_counted(self) -> bool:
        return "pointer" in self.by_kind

    def _total(self, field: str):
        values = [v for k in self.by_kind.values() if (v := getattr(k, field)) is not None]
        return sum(values) if values else None

    model_calls = property(lambda self: sum(k.calls for k in self.by_kind.values()))
    input_tokens = property(lambda self: self._total("input_tokens"))
    output_tokens = property(lambda self: self._total("output_tokens"))
    cost_usd = property(lambda self: self._total("cost_usd"))
    cached_input_tokens = property(lambda self: self._total("cached_input_tokens"))
    cache_write_input_tokens = property(lambda self: self._total("cache_write_input_tokens"))
    image_px = property(
        lambda self: None if any(k.px_unknown for k in self.by_kind.values()) else self._total("image_px")
    )
    images = property(lambda self: sum(k.images for k in self.by_kind.values()))

    @property
    def scope(self) -> list[str]:
        """The kinds that actually ran for this task."""
        return [kind for kind in KINDS if kind in self.by_kind]

    def kind_wire(self, kind: str) -> dict | None:
        """One kind's numbers as on the wire (KindUsage), or None if it never ran."""
        return self.by_kind[kind].wire() if kind in self.by_kind else None

    def wire(self, elapsed_ms: int, instant: bool) -> dict:
        """The `usage` object of `task.updated`: unknown numbers are left out."""
        out: dict = {
            "model_calls": self.model_calls,
            "elapsed_ms": max(0, int(elapsed_ms)),
            "instant": instant,
            "scope": self.scope,
            "modality": self.modality,
        }
        if self.by_kind:
            out["by_kind"] = {kind: self.by_kind[kind].wire() for kind in self.scope}
        if self.partial:
            out["partial"] = True
        for field in (
            "input_tokens",
            "output_tokens",
            "cached_input_tokens",
            "cache_write_input_tokens",
            "cost_usd",
            "image_px",
            "pointer",
        ):
            if (value := getattr(self, field)) is not None:
                out[field] = value
        if self.images:
            out["images"] = self.images
        return out


TaskUsage = UsageSink  # the name the brain and older callers use


class TaskRun:
    """One task's usage and wall time, across every run of it (a re-activated
    task keeps adding to the same numbers)."""

    def __init__(self, clock, instant: bool) -> None:
        self.clock = clock
        self.usage = UsageSink()
        self.instant = instant
        self.elapsed_s = 0.0
        self.started: float | None = None

    def start(self, instant: bool) -> None:
        self.instant = instant
        self.started = self.clock.now()

    def finish(self) -> None:
        if self.started is not None:
            self.elapsed_s += self.clock.now() - self.started
            self.started = None

    def wire(self) -> dict:
        running = self.clock.now() - self.started if self.started is not None else 0.0
        return self.usage.wire((self.elapsed_s + running) * 1000, self.instant)
