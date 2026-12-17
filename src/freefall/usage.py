"""What one task has used: model calls, tokens and cost, as the providers
reported them. A number nobody reported stays unknown (None); nothing is
estimated and there is no price table."""

from __future__ import annotations

from dataclasses import dataclass

POINTERS = ("dexter", "vlm")
# The model kinds the numbers include. Decider, grounder and Live calls are
# not counted (see the spec's TaskUsage); a pointer lane adds "pointer".
SCOPE = ["planner"]


def _number(value) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


@dataclass
class TaskUsage:
    model_calls: int = 0
    input_tokens: int | None = None
    output_tokens: int | None = None
    cost_usd: float | None = None
    pointer: str | None = None  # the pointer lane that ran, if one did
    pointer_counted: bool = False  # a pointer's own model call is in the numbers (scope gets "pointer")
    partial: bool = False  # a counted call did not report its tokens: the sums are a lower bound

    def add_call(self, timing) -> None:
        """One finished model call; `timing` is the provider's StreamTiming (or None)."""
        self.model_calls += 1
        if any(not _number(getattr(timing, f, None)) for f in ("input_tokens", "output_tokens")):
            self.partial = True
        for field in ("input_tokens", "output_tokens", "cost_usd"):
            value = getattr(timing, field, None)
            if _number(value):
                setattr(self, field, (getattr(self, field) or 0) + value)

    def add_pointer_result(self, result) -> None:
        """The pointer lane's own model call (vlm), as its endpoint reported it.
        Dexter runs on its own server and reports no model_calls."""
        calls = getattr(result, "model_calls", 0)
        if not calls:
            return
        self.model_calls += calls
        self.pointer_counted = True
        if any(not _number(getattr(result, f, None)) for f in ("input_tokens", "output_tokens")):
            self.partial = True
        for field in ("input_tokens", "output_tokens", "cost_usd"):
            value = getattr(result, field, None)
            if _number(value):
                setattr(self, field, (getattr(self, field) or 0) + value)

    def note_pointer(self, name: str) -> None:
        if name in POINTERS:
            self.pointer = name

    def wire(self, elapsed_ms: int, instant: bool) -> dict:
        """The `usage` object of `task.updated`: unknown numbers are left out."""
        out: dict = {
            "model_calls": self.model_calls,
            "elapsed_ms": max(0, int(elapsed_ms)),
            "instant": instant,
            "scope": SCOPE + (["pointer"] if self.pointer_counted else []),
        }
        if self.partial:
            out["partial"] = True
        for field in ("input_tokens", "output_tokens", "cost_usd", "pointer"):
            if (value := getattr(self, field)) is not None:
                out[field] = value
        return out


class TaskRun:
    """One task's usage and wall time, across every run of it (a re-activated
    task keeps adding to the same numbers)."""

    def __init__(self, clock, instant: bool) -> None:
        self.clock = clock
        self.usage = TaskUsage()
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
