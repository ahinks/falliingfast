"""Saved workflows: named lists of instant steps that replay without a model.

The idea comes from OpenDive (github.com/elreco/opendive, MIT); this is a
fresh implementation on Freefall's instant grammar.

A workflow is at most 8 steps. A step is any instant phrase (instant.py:
`open "Notes"`, `type "{{message}}"`, `press return`, ...) or one of

    wait                  pause a moment
    wait for <name>       until a control with that accessible name shows up
    click <name>          look the control up again, then click its centre
    expect <name>         stop the workflow unless that control is on screen

`wait for`, `click` and `expect` ask the client for its accessibility
elements (`ax.query`) by accessible name. `{{field}}` in a step is filled
with the value given at run time, literally: the value is put into the
parsed step, never re-parsed as a command, and never written to the store.

The store (~/.freefall/workflows.json) holds names and step texts only.
Steps run as ordinary command lines through the session's safety gate and
mode, exactly like instant commands.
"""

from __future__ import annotations

import asyncio
import json
import os
import re
import tempfile
from dataclasses import dataclass, replace
from pathlib import Path

from .commands import MAX_TYPE_CHARS, element_name
from .instant import WORKFLOW_NAME as NAME_RE
from .instant import Intent, InstantError, match, plan

MAX_STEPS = 8
MAX_STEP_CHARS = 200
MAX_NAME_CHARS = 80
WAIT_S = 0.4  # a bare `wait`
WAIT_FOR_S = 4.0  # `wait for <name>` gives up after this
POLL_S = 0.5

_FIELD = re.compile(r"\{\{([a-z][a-z0-9_]{0,31})\}\}")
_WAIT_FOR = re.compile(r"^wait\s+for\s+(.+)$", re.I)
_CLICK_NAME = re.compile(r"^click\s+(.+)$", re.I)
_EXPECT = re.compile(r"^expect\s+(.+)$", re.I)


class WorkflowError(InstantError):
    """A workflow that cannot be saved or run; the message is for the user."""


@dataclass(frozen=True)
class Step:
    kind: str  # instant | wait | wait_for | click | expect
    text: str  # the step as written (placeholders filled when run)
    intent: Intent | None = None  # instant steps
    name: str = ""  # wait_for, click, expect: the accessible name

    def label(self) -> str:
        return self.text


def _unquote(s: str) -> str:
    s = s.strip()
    if len(s) >= 2 and (s[0], s[-1]) in {('"', '"'), ("'", "'"), ("“", "”")}:
        return s[1:-1].strip()
    return s


def parse_step(text: str, platform: str | None = None) -> Step:
    """One step from its text; WorkflowError when it is not in the grammar."""
    if not isinstance(text, str):
        raise WorkflowError("A step must be text.")
    s = " ".join(text.split())
    if not s or len(s) > MAX_STEP_CHARS or not s.isprintable():
        raise WorkflowError(f"Not a usable step: {s[:40]!r}.")
    if s.lower() == "wait":
        return Step("wait", s)
    for kind, rx in (("wait_for", _WAIT_FOR), ("expect", _EXPECT)):
        m = rx.match(s)
        if m:
            return _named(kind, s, m.group(1))
    intent = match(s, platform=platform)
    if intent is not None and intent.kind not in ("repeat", "workflow", "wf_save", "wf_list", "wf_delete"):
        if intent.kind == "scroll" and intent.pages == 0 and intent.dy == 0:
            raise WorkflowError(f"Not a usable step: {s[:40]!r}.")
        return Step("instant", s, intent=intent)
    m = _CLICK_NAME.match(s)
    if m:
        return _named("click", s, m.group(1))
    raise WorkflowError(f"Step {s[:40]!r} is not something a workflow can run.")


def _named(kind: str, text: str, raw_name: str) -> Step:
    name = _unquote(raw_name)
    if not name or len(name) > MAX_NAME_CHARS:
        raise WorkflowError(f"Step {text[:40]!r} needs a control name.")
    return Step(kind, text, name=name)


def _fill(text: str, values: dict, limit: int) -> str:
    """`text` with each {{field}} replaced by its value, once, literally."""

    def one(m: re.Match) -> str:
        v = values.get(m.group(1))
        if not isinstance(v, str):
            raise WorkflowError(f"This workflow needs a value for {m.group(1)}.")
        if not v or "\n" in v or "\r" in v or not v.isprintable():
            raise WorkflowError(f"The value for {m.group(1)} must be one line of plain text.")
        return v

    out = _FIELD.sub(one, text)
    if len(out) > limit:
        raise WorkflowError("A filled-in value is too long.")
    return out


def fill_step(step: Step, values: dict) -> Step:
    if step.kind == "instant":
        i = step.intent
        if i.kind != "type" or not _FIELD.search(i.text):
            return step
        return replace(step, intent=replace(i, text=_fill(i.text, values, MAX_TYPE_CHARS)))
    if step.kind in ("wait_for", "click", "expect") and _FIELD.search(step.name):
        return replace(step, name=_fill(step.name, values, MAX_NAME_CHARS))
    return step


class Workflows:
    """The workflow store: one JSON file, replaced atomically on every change."""

    def __init__(self, path) -> None:
        self.path = Path(path).expanduser()

    def _load(self) -> dict[str, list[str]]:
        try:
            data = json.loads(self.path.read_text("utf-8"))
        except FileNotFoundError:
            return {}
        except (OSError, ValueError):
            raise WorkflowError(f"The workflows file {self.path} is unreadable.") from None
        flows = data.get("workflows") if isinstance(data, dict) else None
        if not isinstance(flows, dict):
            raise WorkflowError(f"The workflows file {self.path} is unreadable.")
        return {k: v for k, v in flows.items() if isinstance(k, str) and isinstance(v, list)}

    def _store(self, flows: dict[str, list[str]]) -> None:
        try:
            self._write(flows)
        except OSError as exc:
            raise WorkflowError(f"Could not save the workflows file: {exc.strerror or 'write failed'}.") from None

    def _write(self, flows: dict[str, list[str]]) -> None:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=self.path.parent, prefix=".workflows-", suffix=".tmp")
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                json.dump({"version": 1, "workflows": flows}, f, indent=2, sort_keys=True)
            os.replace(tmp, self.path)
        except BaseException:
            Path(tmp).unlink(missing_ok=True)
            raise

    def save(self, name: str, steps_json: str) -> None:
        """Store `name` with the steps in `steps_json` (a JSON list of step texts)."""
        if not isinstance(name, str) or not NAME_RE.match(name):
            raise WorkflowError("A workflow name is lowercase letters, digits and dashes, at most 48 characters.")
        try:
            steps = json.loads(steps_json)
        except (TypeError, ValueError):
            raise WorkflowError("The steps must be a JSON list of texts.") from None
        if not isinstance(steps, list) or not steps:
            raise WorkflowError("A workflow needs at least one step.")
        if len(steps) > MAX_STEPS:
            raise WorkflowError(f"A workflow has at most {MAX_STEPS} steps.")
        texts = [parse_step(s).text for s in steps]
        flows = self._load()
        flows[name] = texts
        self._store(flows)

    def run(self, name: str, values: dict | None = None, platform: str | None = None) -> list[Step]:
        """The steps of `name` with `values` filled in, ready to play."""
        texts = self._load().get(name)
        if texts is None:
            raise WorkflowError(f"No saved workflow named {name}.")
        try:
            steps = [parse_step(t, platform) for t in texts]
        except WorkflowError:
            raise WorkflowError(f"The saved workflow {name} is damaged.") from None
        values = dict(values or {})
        known = set(_FIELD.findall(" ".join(texts)))
        unknown = sorted(k for k in values if k and k not in known)
        if unknown:
            raise WorkflowError(
                f"The workflow {name} has no field named {', '.join(unknown)}."
                + (f" Its fields: {', '.join(sorted(known))}." if known else "")
            )
        if "" in values:  # `run workflow x with <value>`: the workflow's one field
            fields = sorted(set(_FIELD.findall(" ".join(texts))))
            if len(fields) != 1:
                raise WorkflowError(
                    f"The workflow {name} has no field to fill."
                    if not fields
                    else f"The workflow {name} has several fields ({', '.join(fields)}). "
                    "Give them as JSON: run workflow " + name + ' with {"' + fields[0] + '": "..."}'
                )
            values[fields[0]] = values.pop("")
        return [fill_step(s, values) for s in steps]

    def list(self) -> list[dict]:
        return [{"name": n, "steps": list(t)} for n, t in sorted(self._load().items())]

    def names(self) -> list[str]:
        return sorted(self._load())

    def delete(self, name: str) -> bool:
        flows = self._load()
        if flows.pop(name, None) is None:
            return False
        self._store(flows)
        return True


def _named_controls(elements, name: str) -> list[dict]:
    """The enabled controls whose accessible name is `name` (case and spacing aside)."""
    want = " ".join(name.split()).casefold()
    return [
        e for e in elements if " ".join(element_name(e).split()).casefold() == want and e.get("enabled") is not False
    ]


async def play(steps: list[Step], s, b) -> str | None:
    """Run `steps` on session `s` through brain `b`; None when all ran, else why it stopped.

    Steps that ran stay done (they are in `b.confirmed`). Every command goes
    through `b.raw`: the safety gate and the session's mode apply to it.
    """
    needs_ax = any(st.kind in ("wait_for", "click", "expect") for st in steps)
    if needs_ax and "ax.query" not in s.capabilities:
        return "this client cannot look up controls by name"
    for n, st in enumerate(steps, 1):
        where = f"step {n} ({st.label()})"
        if b.interrupted.is_set():
            return "stopped"
        if st.kind == "wait":
            await asyncio.sleep(WAIT_S)
        elif st.kind in ("wait_for", "expect"):
            deadline = asyncio.get_running_loop().time() + (WAIT_FOR_S if st.kind == "wait_for" else 0.0)
            while True:
                els = await s.ax_query()
                if els is None:
                    return f"{where}: the client did not answer"
                if _named_controls(els, st.name):
                    break
                if asyncio.get_running_loop().time() >= deadline:
                    return f"{where}: no control named {st.name} on screen"
                await asyncio.sleep(POLL_S)
        else:
            frame = s.ring.newest()
            if frame is None:
                return f"{where}: no screen frame yet"
            if st.kind == "click":
                els = await s.ax_query()  # fresh: the control may have moved since an earlier step
                if els is None:
                    return f"{where}: the client did not answer"
                hits = _named_controls(els, st.name)
                if len(hits) != 1:
                    return f"{where}: " + (
                        f"no control named {st.name} on screen"
                        if not hits
                        else f"more than one control is named {st.name}"
                    )
                el = hits[0]
                lines = [f"click {el['x'] + el['w'] // 2} {el['y'] + el['h'] // 2}"]
            else:
                try:
                    lines = plan(st.intent, frame.width, frame.height, s.pointer_px(frame))
                except InstantError as exc:
                    return f"{where}: {exc}"
            since = len(b.timings)
            await b.raw(lines)
            if (why := s.instant_failure(b, since, len(lines))) is not None:
                return f"{where}: {why}"
    return None
