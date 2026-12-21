"""Saved workflows: stored as text, replayed through the safety gate and the
session's mode, no model. Controls are found by name through the client's
`ax.query`; a fake client answers it."""

import asyncio
import json
from contextlib import asynccontextmanager

import pytest

from freefall import instant, workflows
from freefall.commands import parse_line
from freefall.config import Config
from freefall.server import Hub
from freefall.workflows import WorkflowError, Workflows
from test_instant import NoNetwork, frame, send, until
from ws_test_server import socket_dir, ws_connection


# ------------------------------------------------------------------- store
def store(tmp_path):
    return Workflows(tmp_path / "workflows.json")


def test_save_then_run_types_the_value_literally(tmp_path):
    w = store(tmp_path)
    w.save("reply", json.dumps(["open Notes", 'type "Hi {{name}}, {{name}}"', "press return"]))
    steps = w.run("reply", {"name": 'Ann" and then press cmd+q {{name}}'})
    assert [s.kind for s in steps] == ["instant"] * 3
    # The value is one literal piece of typed text: never re-parsed, never re-expanded.
    assert steps[1].intent.kind == "type"
    assert steps[1].intent.text == 'Hi Ann" and then press cmd+q {{name}}, Ann" and then press cmd+q {{name}}'
    line = instant.plan(steps[1].intent, 100, 100)[0]
    assert parse_line(line).args["text"] == steps[1].intent.text  # the gate sees exactly the typed text
    assert w.list() == [{"name": "reply", "steps": ["open Notes", 'type "Hi {{name}}, {{name}}"', "press return"]}]
    with pytest.raises(WorkflowError, match="needs a value for name"):
        w.run("reply", {})
    with pytest.raises(WorkflowError, match="one line"):
        w.run("reply", {"name": "a\nb"})


def test_more_than_8_steps_is_refused(tmp_path):
    w = store(tmp_path)
    w.save("eight", json.dumps(["next tab"] * 8))
    with pytest.raises(WorkflowError, match="at most 8"):
        w.save("nine", json.dumps(["next tab"] * 9))
    assert [f["name"] for f in w.list()] == ["eight"]


@pytest.mark.parametrize("name", ["", "Upper", "-dash", "a b", "a/b", "x" * 49, "../etc"])
def test_bad_names_are_refused(tmp_path, name):
    with pytest.raises(WorkflowError, match="name"):
        store(tmp_path).save(name, json.dumps(["next tab"]))


@pytest.mark.parametrize(
    "step",
    [
        "do the thing",
        "open settings and turn on dark mode",
        "again",
        "run workflow other",
        "type a reply to Anna",
        "",
        "delete workflow other",
        "list workflows",
        'save workflow x ["next tab"]',
    ],
)
def test_steps_must_be_in_the_grammar(tmp_path, step):
    with pytest.raises(WorkflowError):
        store(tmp_path).save("bad", json.dumps(["next tab", step]))
    assert store(tmp_path).list() == []


def test_store_has_no_runtime_values(tmp_path):
    w = store(tmp_path)
    w.save("login", json.dumps(['type "{{secret}}"', "click Sign in"]))
    w.run("login", {"secret": "hunter2-do-not-store"})
    assert "hunter2" not in (tmp_path / "workflows.json").read_text()
    assert "{{secret}}" in (tmp_path / "workflows.json").read_text()
    assert [p.name for p in tmp_path.iterdir()] == ["workflows.json"]  # no temp files left


def test_unknown_workflow_says_so_and_delete(tmp_path):
    w = store(tmp_path)
    with pytest.raises(WorkflowError, match="No saved workflow named nope"):
        w.run("nope")
    w.save("a", json.dumps(["next tab"]))
    assert w.delete("a") is True and w.delete("a") is False and w.list() == []


# ----------------------------------------------------------------- grammar
@pytest.mark.parametrize(
    "text, name, values",
    [
        ("run workflow morning", "morning", ()),
        ("Run the morning report workflow", "morning-report", ()),
        ('run workflow reply with name "Ann"', "reply", (("name", "Ann"),)),
        ('run workflow reply with name "Ann" and note "hi, you"', "reply", (("name", "Ann"), ("note", "hi, you"))),
    ],
)
def test_run_phrases(text, name, values):
    m = instant.match(text)
    assert m.kind == "workflow" and m.text == name and m.values == values


@pytest.mark.parametrize(
    "text",
    [
        "run the tests",
        "run workflow",
        "run workflow in Slack and send it",
        'run workflow reply with name "Ann" then click send',
        'run workflow reply with name "A" and name "B"',
        "run a workflow for my taxes please summarize",
    ],
)
def test_run_phrases_that_look_like_tasks_go_to_the_model(text):
    assert instant.match(text) is None


def test_run_with_one_unquoted_value_or_json():
    m = instant.match("run workflow reply with Ann Lee")
    assert m.values == (("", "Ann Lee"),)
    assert instant.match('run workflow reply with "Ann"').values == (("", "Ann"),)
    assert instant.match('run workflow reply with {"name": "Ann", "note": "hi"}').values == (
        ("name", "Ann"),
        ("note", "hi"),
    )
    for bad in ('run workflow reply with {"n": 3}', "run workflow reply with {oops", "run workflow reply with {}"):
        assert instant.match(bad) is None, bad


def test_single_value_fills_the_single_field_only(tmp_path):
    w = store(tmp_path)
    w.save("one", json.dumps(['type "Hi {{name}} {{name}}"']))
    w.save("two", json.dumps(['type "{{a}} {{b}}"']))
    w.save("none", json.dumps(["next tab"]))
    assert w.run("one", {"": "Ann {{x}}"})[0].intent.text == "Hi Ann {{x}} Ann {{x}}"
    with pytest.raises(WorkflowError, match=r"several fields \(a, b\).*JSON"):
        w.run("two", {"": "x"})
    with pytest.raises(WorkflowError, match="no field to fill"):
        w.run("none", {"": "x"})
    assert w.run("two", {"a": "1", "b": "2"})[0].intent.text == "1 2"


@pytest.mark.parametrize(
    "text, kind, name",
    [
        ('save workflow Hello ["next tab"]', "wf_save", "hello"),
        ("list workflows", "wf_list", ""),
        ("List my workflows.", "wf_list", ""),
        ("delete workflow Morning Report", "wf_delete", "morning-report"),
    ],
)
def test_management_phrases(text, kind, name):
    m = instant.match(text)
    assert m.kind == kind and m.text == name


@pytest.mark.parametrize(
    "text",
    [
        "save workflow x",
        "save this workflow for later",
        "list workflows in Notes",
        "delete workflow x and y please do it",
        "delete the workflow in Slack",
    ],
)
def test_management_phrases_that_look_like_tasks_go_to_the_model(text):
    assert instant.match(text) is None


# ------------------------------------------------------------ session wire
def button(name, x, y, w=40, h=20, **extra):
    return dict(role="AXButton", title=name, x=x, y=y, w=w, h=h, **extra)


class Fake:
    """The client: acknowledges commands (failing some), answers ax.query from `screen`."""

    def __init__(self, ws, screen):
        self.ws, self.screen = ws, screen
        self.commands, self.queries, self.fail = [], 0, {}
        self.errors, self.said = [], []
        self.task = asyncio.create_task(self.loop())

    async def loop(self):
        async for raw in self.ws:
            ev = json.loads(raw)
            d = ev["data"]
            if ev["type"] == "computer.commands":
                results = []
                for c in d["cmds"]:
                    self.commands.append(c)
                    err = self.fail.get(c["line"])
                    results.append(dict(cmd_id=c["cmd_id"], at=1, ok=err is None, **({"error": err} if err else {})))
                await send(self.ws, "computer.command.results", results=results)
            elif ev["type"] == "ax.query":
                self.queries += 1
                els = self.screen() if callable(self.screen) else self.screen
                await send(self.ws, "ax.result", query_id=d["query_id"], app="Fix", elements=els)
            elif ev["type"] == "say":
                self.said.append(d["text"])
            elif ev["type"] == "error":
                self.errors.append(d["message"])
            elif ev["type"] == "task.updated":
                self.last = d

    async def say(self, text):
        self.old = self.s.job
        await send(self.ws, "input.text.append", text=text)

    async def done(self):
        """Wait for the run started by `say`, then for the client to see its last events."""
        async with asyncio.timeout(5):
            while self.s.job is self.old:
                await asyncio.sleep(0.005)
            await self.s.job
            await asyncio.sleep(0.05)
        return self.last

    @property
    def lines(self):
        return [c["line"] for c in self.commands]


@asynccontextmanager
async def client(tmp_path, screen=(), mode="dry-run", capabilities=("ax.query",), flows=None):
    hub = Hub(Config(provider="openai:gpt-6-luna", decider="local", stt="fake:search", data_dir=str(tmp_path)))
    for name, steps in (flows or {}).items():
        Workflows(tmp_path / "workflows.json").save(name, json.dumps(steps))
    with socket_dir() as tmp:
        async with ws_connection(hub.websocket, tmp + "/ws") as ws:
            await send(
                ws,
                "session.create",
                mode=mode,
                modes=["dry-run", "background", "drive"],
                drive_consent=True,
                capabilities=list(capabilities),
                displays=[dict(id=7, width_pt=64, height_pt=48, scale=2, origin=[100, 50])],
            )
            await until(ws, "computer.label.updated", label="Listening")
            await ws.send(frame())
            await send(ws, "media.frame.meta", seq=17, display=7)
            s = next(iter(hub.sessions))
            await s.ring.wait_first()
            fake = Fake(ws, screen)
            fake.s = s
            try:
                yield fake, s
            finally:
                fake.task.cancel()


def test_a_workflow_runs_without_a_model_and_reports_instant(tmp_path, monkeypatch):
    net = NoNetwork(monkeypatch)

    async def run():
        flows = {"hello": ["open Notes", 'type "Hi {{name}}"', "press return"]}
        async with client(tmp_path, flows=flows) as (fake, s):
            await fake.say('run workflow hello with name "Ann"')
            done = await fake.done()
            assert fake.lines == ['open "Notes"', 'type "Hi Ann"', "press return"]
            assert done["usage"]["instant"] is True and not fake.errors

    asyncio.run(run())
    assert net.calls == []


def test_click_by_name_looks_up_again_before_clicking(tmp_path):
    screen = {}

    async def run():
        flows = {"save": ["click Save", "next tab", "click save"]}
        # The button moves once the first click went out: the second click must follow it.
        where = lambda: [button("Save", 50, 60) if screen["fake"].commands else button("Save", 10, 20)]  # noqa: E731
        async with client(tmp_path, screen=where, flows=flows) as (fake, s):
            screen["fake"] = fake
            first = fake.queries
            await fake.say("run workflow save")
            await fake.done()
            assert fake.lines == ["click 30 30", "press control+tab", "click 70 70"]
            assert fake.queries - first == 2  # one lookup per click, nothing cached

    asyncio.run(run())


def test_click_refuses_a_missing_or_ambiguous_name(tmp_path):
    async def run():
        flows = {"c": ["next tab", "click Save"]}
        async with client(tmp_path, screen=[button("Cancel", 1, 1)], flows=flows) as (fake, s):
            await fake.say("run workflow c")
            await fake.done()
            assert fake.lines == ["press control+tab"]
            assert "step 2 (click Save): no control named Save" in fake.errors[0]
            fake.screen = [button("Save", 1, 1), button("Save", 50, 1)]
            await fake.say("run workflow c")
            await fake.done()
            assert "more than one control is named Save" in fake.errors[1]
            assert fake.lines.count("press control+tab") == 2 and not any(l.startswith("click") for l in fake.lines)

    asyncio.run(run())


def test_failed_expect_stops_the_rest_and_keeps_done_steps(tmp_path):
    async def run():
        flows = {"e": ["next tab", "expect Done", "type hello"]}
        async with client(tmp_path, screen=[button("Working", 1, 1)], flows=flows) as (fake, s):
            await fake.say("run workflow e")
            await fake.done()
            assert fake.lines == ["press control+tab"]  # the step before ran; the one after did not
            assert "step 2 (expect Done)" in fake.errors[0]
            assert "press control+tab" in " ".join(n for n in s.tasks.notes())

    asyncio.run(run())


def test_wait_for_polls_until_the_control_appears(tmp_path, monkeypatch):
    monkeypatch.setattr(workflows, "POLL_S", 0.01)
    seen = {"n": 0}

    def screen():
        seen["n"] += 1
        return [button("Done", 1, 1)] if seen["n"] >= 4 else []

    async def run():
        flows = {"w": ["wait for Done", "next tab"]}
        async with client(tmp_path, screen=screen, flows=flows) as (fake, s):
            await fake.say("run workflow w")
            await fake.done()
            assert fake.lines == ["press control+tab"] and fake.queries == 4

    asyncio.run(run())


def test_wait_for_gives_up(tmp_path, monkeypatch):
    monkeypatch.setattr(workflows, "POLL_S", 0.01)
    monkeypatch.setattr(workflows, "WAIT_FOR_S", 0.05)
    monkeypatch.setattr(workflows, "WAIT_S", 0.0)

    async def run():
        flows = {"w": ["wait", "wait for Done", "next tab"]}
        async with client(tmp_path, screen=[], flows=flows) as (fake, s):
            await fake.say("run workflow w")
            await fake.done()
            assert fake.lines == [] and "no control named Done" in fake.errors[0]

    asyncio.run(run())


def test_every_step_passes_the_safety_gate_and_mode(tmp_path):
    async def run():
        flows = {"bad": ["next tab", 'type "sudo rm -rf ~"', "press return"], "ok": ["click Save", "next tab"]}
        async with client(tmp_path, screen=[button("Save", 10, 20)], flows=flows) as (fake, s):
            # The gate denies the second step: it is never sent, the third never runs.
            await fake.say("run workflow bad")
            await fake.done()
            assert fake.lines == ["press control+tab"]
            assert "step 2" in fake.errors[0] and "safety gate" in fake.errors[0]
            # Dry run: every command reaches the client marked dry-run, so nothing is clicked.
            await fake.say("run workflow ok")
            await fake.done()
            assert {c["mode"] for c in fake.commands} == {"dry-run"}
            assert fake.lines[-2:] == ["click 30 30", "press control+tab"]

    asyncio.run(run())


def test_unknown_workflow_and_missing_capability_say_so(tmp_path):
    async def run():
        async with client(tmp_path, capabilities=(), flows={"c": ["click Save"]}) as (fake, s):
            assert instant.match("run workflow nope").kind == "workflow"
            with pytest.raises(WorkflowError, match="No saved workflow named nope."):
                s.workflow_store().run("nope")
            await fake.say("run workflow c")
            await fake.done()
            assert "cannot look up controls by name" in fake.errors[0] and fake.commands == []

    asyncio.run(run())


def test_save_list_delete_by_phrase_run_nothing(tmp_path):
    async def run():
        async with client(tmp_path) as (fake, s):
            await fake.say('save workflow Demo ["next tab", "type \\"hi {{who}}\\""]')
            await fake.done()
            assert any("Saved workflow demo with 2 steps." in t for t in fake.said)
            assert Workflows(tmp_path / "workflows.json").list()[0]["name"] == "demo"
            await fake.say("list workflows")
            await fake.done()
            assert "Saved workflows: demo." in fake.said[-1]
            await fake.say("run workflow demo with Ann")
            await fake.done()
            assert fake.lines == ["press control+tab", 'type "hi Ann"']
            await fake.say("delete workflow demo")
            await fake.done()
            assert "Deleted workflow demo." in fake.said[-1]
            await fake.say("delete workflow demo")
            await fake.done()
            assert "No saved workflow named demo." in fake.said[-1]
            await fake.say("list workflows")
            await fake.done()
            assert "No saved workflows yet." in fake.said[-1] and not fake.errors

    asyncio.run(run())


def test_save_by_phrase_refuses_nine_steps_and_bad_names(tmp_path):
    async def run():
        async with client(tmp_path) as (fake, s):
            await fake.say("save workflow nine " + json.dumps(["next tab"] * 9))
            await fake.done()
            assert "at most 8" in fake.errors[0]
            await fake.say('save workflow Bad_Name ["next tab"]')
            await fake.done()
            assert "name" in fake.errors[1]
            assert Workflows(tmp_path / "workflows.json").list() == [] and fake.commands == []

    asyncio.run(run())


def test_a_run_phrase_for_an_unsaved_name_goes_to_the_model_but_a_saved_name_runs(tmp_path):
    async def run():
        async with client(tmp_path, flows={"ci": ["next tab", 'type "{{what}}"']}) as (fake, s):
            task = "run the deploy workflow with the latest build and email me"
            assert instant.match(task).kind == "workflow"  # the grammar alone cannot tell
            # Not saved: the model gets it (no key here, so it is refused before a task starts),
            # no workflow error, nothing sent.
            await fake.say(task)
            async with asyncio.timeout(5):
                while not fake.errors:
                    await asyncio.sleep(0.005)
            assert fake.commands == [] and fake.errors and "No saved workflow" not in fake.errors[0]
            # Saved: the user named their own workflow, so even a task-like value is literal text.
            await fake.say("run the CI workflow with the latest build and email me")
            await fake.done()
            assert fake.lines == ["press control+tab", 'type "the latest build and email me"']

    asyncio.run(run())


def test_unknown_json_key_refused_and_unwritable_store_answers_plainly(tmp_path):
    w = store(tmp_path)
    w.save("one", json.dumps(['type "{{name}}"']))
    with pytest.raises(WorkflowError, match="no field named nmae.*Its fields: name"):
        w.run("one", {"nmae": "x"})

    def refuse(flows):
        raise OSError(28, "No space left on device")

    blocked = Workflows(tmp_path / "other.json")
    blocked._write = refuse
    with pytest.raises(WorkflowError, match="Could not save"):
        blocked.save("a", json.dumps(["next tab"]))


def test_polite_save_gets_the_long_allowance():
    steps = json.dumps(["type " + "x" * 300] * 8)
    assert len(steps) > 2016
    assert instant.match("please save workflow big " + steps).kind == "wf_save"
    assert instant.match("type " + "x" * 2100) is None


def test_a_bare_wait_waits_400_ms(tmp_path, monkeypatch):
    slept = []

    async def sleep(n):
        slept.append(n)

    monkeypatch.setattr(workflows.asyncio, "sleep", sleep)
    assert workflows.WAIT_S == 0.4

    class B:
        interrupted = asyncio.Event()

    class S:
        capabilities = ()

    assert asyncio.run(workflows.play([workflows.parse_step("wait")], S(), B())) is None
    assert slept == [0.4]
