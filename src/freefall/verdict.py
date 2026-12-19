"""Honest results for instant commands: did it happen, did it not, or can we not tell.

A shortcut that was sent is not a shortcut that worked. Every instant step
ends in one of three verdicts, each with a plain reason:

    Happened      a reading shows the effect (the scroll position moved, the
                  screen changed, the client launched the app)
    DidNotHappen  a reading that WOULD have shown the effect was available
                  before and after, and it stayed the same
    CannotTell    no usable reading (accessibility not readable, no new frame
                  arrived, the command was only planned): never reported as done

The rule is Airglide's "deny only what a reading proves" (castor639/airglide,
MIT licence; ideas reimplemented here, no code copied): a missing or unequal
reading proves nothing, so it is CannotTell, not a failure.

Also here: a loop guard that stops one command repeating more than three
times in a row while the screen stays the same, and the small readers the
verdicts use (scroll position from accessibility values).
"""

from __future__ import annotations

import re
from dataclasses import dataclass

MAX_SAME_COMMAND = 3  # the fourth identical command in a row, with no change on screen, is stopped
MAX_READ_S = 0.3  # a reading that takes longer than this counts as unreadable (Airglide's cap)


@dataclass(frozen=True)
class Verdict:
    kind: str  # "happened" | "did_not_happen" | "cannot_tell"
    reason: str = ""
    # "observed": a reading showed the effect (or its absence). "delivered":
    # the client only acknowledged the input; nothing checked what it did.
    basis: str = "observed"

    @property
    def happened(self) -> bool:
        return self.kind == "happened"

    @property
    def sent_only(self) -> bool:
        return self.kind == "happened" and self.basis == "delivered"

    def wire(self) -> dict:
        return {"kind": self.kind, "basis": self.basis, "reason": self.reason}

    def note(self) -> str:
        """For the task's notes: never claims an unchecked step worked."""
        if self.sent_only:
            return "verdict: Sent. Not checked."
        text = "verdict: " + self.kind.replace("_", " ")
        return text + (f" ({self.reason})" if self.reason else "")

    def sentence(self) -> str | None:
        """What to say aloud; None when nothing needs saying: a verified
        success, and a plain send (no "could not check" after every press)."""
        if self.kind == "did_not_happen":
            text = self.reason[:1].upper() + self.reason[1:] if self.reason else "That did not happen"
            return text.rstrip(".") + "."
        if self.kind == "cannot_tell":
            return "I could not check that it worked."
        return None


def Happened(reason: str = "") -> Verdict:  # noqa: N802  (reads like the type it stands for)
    return Verdict("happened", reason)


def Sent(reason: str = "the client confirmed it") -> Verdict:  # noqa: N802
    """Input the client acknowledged and nothing verified."""
    return Verdict("happened", reason, "delivered")


def DidNotHappen(reason: str) -> Verdict:  # noqa: N802
    return Verdict("did_not_happen", reason)


def CannotTell(reason: str) -> Verdict:  # noqa: N802
    return Verdict("cannot_tell", reason)


_SCROLLBAR = re.compile(r"scroll\s*[-_]?\s*bar", re.I)


def _number(v) -> float | None:
    if isinstance(v, bool):
        return None
    if isinstance(v, (int, float)):
        return float(v)
    if isinstance(v, str):
        m = re.fullmatch(r"\s*(-?\d+(?:[.,]\d+)?)\s*%?\s*", v)
        if m:
            return float(m.group(1).replace(",", "."))
    return None


def scroll_position(elements) -> tuple[tuple[tuple, float], ...] | None:
    """The page's scroll bars from accessibility: (identity, value) per bar that
    reports a value, in table order. Identity is the client's element `id` when
    it gives one, else role, name and rectangle. None when none is readable."""
    if not isinstance(elements, list):
        return None
    out = []
    for el in elements:
        if isinstance(el, dict) and _SCROLLBAR.search(str(el.get("role", ""))):
            n = _number(el.get("value"))
            if n is not None:
                who = el.get("id") or (
                    el.get("role"),
                    el.get("title") or el.get("label"),
                    *(el.get(k) for k in ("x", "y", "w", "h")),
                )
                out.append(((who,), n))
    return tuple(out) or None


def scroll_verdict(
    before,
    after,
    *,
    direction: int,
    screen_changed: bool | None,
) -> Verdict:
    """Did the scroll we sent move what we scrolled? `direction` is +1 for
    down (or right), -1 for up (or left).

    Accessibility first: the bars must match one to one by identity before and
    after. Happened needs a matched bar whose value moved in the scroll's
    direction; all equal is DidNotHappen; bars that cannot be matched (other
    count, other identities: the page re-populated) or a value that moved the
    other way prove nothing (CannotTell). Without both readings the screen
    decides and says only what it shows: it changed, or did not.
    """
    if before is not None and after is not None:
        old, new = dict(before), dict(after)
        if len(old) != len(before) or len(new) != len(after) or old.keys() != new.keys():
            return CannotTell("the scroll bars could not be matched before and after")
        deltas = [new[k] - old[k] for k in old]
        if any(d * direction > 0 for d in deltas):
            return Happened("the scroll position moved")
        if any(deltas):
            return CannotTell("the scroll position moved the other way")
        return DidNotHappen("the page did not move")
    return _screen_verdict(screen_changed, "the screen did not change", unchanged_proves=True)


def zoom_verdict(screen_changed: bool | None) -> Verdict:
    return _screen_verdict(screen_changed, "the screen did not change", unchanged_proves=True)


def tab_verdict(screen_changed: bool | None) -> Verdict:
    """A changed screen shows something changed. An unchanged one proves
    nothing: two tabs can look the same, and so can a single tab."""
    return _screen_verdict(screen_changed, "", unchanged_proves=False)


def _screen_verdict(changed: bool | None, none_reason: str, *, unchanged_proves: bool) -> Verdict:
    if changed is None:
        return CannotTell("no newer screen picture to compare")
    if changed:
        return Happened("the screen changed")
    if unchanged_proves:
        return DidNotHappen(none_reason)
    return CannotTell("the screen looked the same after it")


class LoopGuard:
    """Stops a task that sends the same command again and again.

    `before(key, changes)` is asked ahead of every acting command. `key` is the
    command as written; `changes` is a counter that rises whenever the screen
    changed (FrameRing.changes). The same key more than `limit` times in a row
    with no screen change in between is refused, which also covers a step
    that keeps failing the same way (a failed step changes nothing). Another
    command, or a change on screen since the last attempt, starts the count over.
    """

    def __init__(self, limit: int = MAX_SAME_COMMAND) -> None:
        self.limit = limit
        self._key: str | None = None
        self._count = 0
        self._changes: int | None = None

    def before(self, key: str, changes: int | None = None) -> bool:
        """True: run it. False: this would be the repeat past the limit."""
        moved = changes is not None and changes != self._changes
        self._changes = changes
        if key != self._key or moved:
            self._key, self._count = key, 1
            return True
        self._count += 1
        return self._count <= self.limit
