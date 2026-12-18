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


def reported_tokens(usage) -> tuple[int | None, int | None, float | None]:
    """Input tokens, output tokens and cost out of a provider's `usage` object
    (OpenAI, OpenRouter or Gemini spelling); anything not a number is None."""
    if not isinstance(usage, dict):
        return None, None, None
    pick = lambda *keys: next((usage[k] for k in keys if _number(usage.get(k))), None)  # noqa: E731
    return (
        pick("input_tokens", "prompt_tokens", "promptTokenCount"),
        pick("output_tokens", "completion_tokens", "candidatesTokenCount"),
        pick("cost", "cost_usd"),
    )


@dataclass
class KindUsage:
    calls: int = 0
    input_tokens: int | None = None
    output_tokens: int | None = None
    cost_usd: float | None = None
    audio_s: float | None = None

    def wire(self) -> dict:
        out: dict = {"calls": self.calls}
        for field in ("input_tokens", "output_tokens", "cost_usd", "audio_s"):
            if (value := getattr(self, field)) is not None:
                out[field] = value
        return out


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
        ):
            if _number(value):
                setattr(k, field, (getattr(k, field) or 0) + value)

    def record_timing(self, kind: str, timing) -> None:
        """A finished provider call; `timing` is its StreamTiming (or None)."""
        self.record(
            kind,
            input_tokens=getattr(timing, "input_tokens", None),
            output_tokens=getattr(timing, "output_tokens", None),
            cost_usd=getattr(timing, "cost_usd", None),
        )

    def record_reported(self, kind: str, usage) -> None:
        """A finished call whose response carried a `usage` object (or none)."""
        i, o, c = reported_tokens(usage)
        self.record(kind, input_tokens=i, output_tokens=o, cost_usd=c)

    def add_call(self, timing) -> None:
        """One finished planner call; `timing` is the provider's StreamTiming (or None)."""
        self.record_timing("planner", timing)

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

    @property
    def scope(self) -> list[str]:
        """The kinds that actually ran for this task."""
        return [kind for kind in KINDS if kind in self.by_kind]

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
        for field in ("input_tokens", "output_tokens", "cost_usd", "pointer"):
            if (value := getattr(self, field)) is not None:
                out[field] = value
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
