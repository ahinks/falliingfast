"""One app's assistants on one brain: who may act, what Stop reaches, and
whose model calls count where (review of the upstream merge)."""

import asyncio
import json

import freefall.server.session as session
import pytest
from freefall.config import Config, load_config
from freefall.providers.fake import FakeProvider
from freefall.safety.acting import AgentActing, acting
from freefall.server import Hub
from test_routines import BUTTON, FakeDecider
from test_routines import app as routines_app
from test_server import ack, frame, send, until
from test_task_ids_across_sessions import control
from ws_test_server import APP_OWNER_TOKEN, owner_fields, socket_dir, ws_connection


async def assistant(ws, *capabilities):
    await send(
        ws,
        "session.create",
        mode="background",
        modes=["dry-run", "background"],
        capabilities=["acting.shared", *capabilities],
        **owner_fields(),
    )
    await until(ws, "session.created")
    await until(ws, "computer.label.updated", label="Listening")
    await ws.send(frame())
    await send(ws, "media.frame.meta", seq=17, display=7)


def hub(stt="fake:x"):
    return Hub(Config(provider="fake", decider="fake", stt=stt), owner_token=APP_OWNER_TOKEN)


async def command(ws):
    async with asyncio.timeout(2):
        while True:
            event = json.loads(await ws.recv())
            if event["type"] == "computer.commands":
                return event["data"]["cmds"][0]


def test_mcp_does_not_act_while_another_assistant_does():
    """The app's lease never covers work the app did not start."""

    async def run():
        h = hub()
        with socket_dir() as tmp:
            async with ws_connection(h.websocket, tmp + "/a") as a, ws_connection(h.websocket, tmp + "/b") as b:
                await assistant(a)
                await assistant(b)
                first, second = h.sessions
                await first.ring.wait_first()
                await second.ring.wait_first()
                with second.brain(from_app=True).acting():  # the second assistant is mid task
                    answer = await asyncio.wait_for(control(h, op="act", lines=["click 5 5"]), 5)
                    assert "Another Freefall agent is acting" in json.dumps(answer)
                    with first.brain(from_app=True).acting():  # the app's own work still shares
                        pass
                act = asyncio.create_task(control(h, op="act", lines=["click 5 5"]))  # nobody acts now
                await ack(a, await command(a))
                assert "(ok)" in json.dumps(await asyncio.wait_for(act, 5))

    asyncio.run(run())


def test_a_request_that_waited_for_the_app_does_not_replace_one_that_started_meanwhile():
    async def run():
        h = hub("fake:next tab")
        with socket_dir() as tmp:
            async with ws_connection(h.websocket, tmp + "/a") as ws:
                await assistant(ws, "ax.query")
                (s,) = h.sessions
                await s.ring.wait_first()
                await send(ws, "client.state", held=[], frontmost_app="Unlisted", pointer={"x": 1, "y": 1})
                s.scripted_ok = lambda mode: True
                spoken = asyncio.create_task(s.start("next tab", user=True))
                await asyncio.sleep(0.05)  # it asks the app whether it has tabs
                act = asyncio.create_task(control(h, op="act", lines=["click 5 5"]))
                await command(ws)
                running = s.job
                with pytest.raises(ValueError, match="busy"):
                    await spoken
                assert s.job is running and not running.done()
                await s.stop()  # reaches the one that runs
                assert running.done()
                await asyncio.gather(act, return_exceptions=True)

    asyncio.run(run())


def test_a_routine_that_hands_off_keeps_counting(tmp_path, monkeypatch):
    async def run():
        async with routines_app(tmp_path, monkeypatch) as c:
            planner = FakeProvider(script=['press #5\ndone "found"\n'])
            monkeypatch.setattr(session, "get_provider", lambda *_: planner)
            await c.register()
            c.after = lambda a: a.frame(dict(BUTTON, n=5, title="Find"))
            done = await c.ask()
            assert len(planner.calls) >= 1
            assert done["usage"]["by_kind"]["planner"]["calls"] == len(planner.calls)

    asyncio.run(run())


def test_an_instant_command_counts_its_safety_check(tmp_path, monkeypatch):
    async def run():
        async with routines_app(tmp_path, monkeypatch, mode="background") as c:
            sinks = []

            class Seen(FakeDecider):
                async def decide(self, questions, *, usage=None, **kwargs):
                    sinks.append(usage)
                    return await super().decide(questions, **kwargs)

            monkeypatch.setattr(session, "get_decider", lambda *_: Seen({"risk": 0, "step_done": 1.0}))
            await c.ask("type hello")
            (task,) = c.session.runs.values()
            assert sinks and all(sink is task.usage for sink in sinks)

    asyncio.run(run())


def test_a_loop_the_guard_stops_ends_stuck_and_closes_the_pending_checks(tmp_path, monkeypatch):
    async def run():
        async with routines_app(tmp_path, monkeypatch, mode="background") as c:
            planner = FakeProvider(script=["scroll 60 40 0 5\n" * 5])
            monkeypatch.setattr(session, "get_provider", lambda *_: planner)
            await c.ask("scroll a lot")
            answers = [
                (d.get("outcome"), d.get("reason")) for d in c.data("computer.safety.finished") if "outcome" in d
            ]
            assert answers == [("allow", "")] * 3 + [("block", "repeated action")] * 2
            assert "kept repeating" in c.data("error")[-1]["message"]

    asyncio.run(run())


def test_a_workflow_holds_the_acting_lock_through_its_waits(tmp_path, monkeypatch):
    held = []

    async def play(steps, s, b):
        with b.acting():  # a step
            pass
        try:  # between two steps
            with acting():
                held.append(False)
        except AgentActing:
            held.append(True)

    async def run():
        async with routines_app(tmp_path, monkeypatch, mode="background") as c:
            c.session.workflow_store().save("two-steps", '["scroll down", "scroll up"]')
            monkeypatch.setattr(session.workflows, "play", play)
            await c.ask("run workflow two-steps")
            assert held == [True]
            with acting():  # and lets go at the end
                pass

    asyncio.run(run())


def test_other_ais_still_ask_when_the_app_turned_its_prompts_off(monkeypatch):
    """The tray's switch covers what the person asks for in the app, not what
    another AI asks for through it."""
    monkeypatch.setenv("FREEFALL_CONFIRMATIONS", "false")
    monkeypatch.setenv("FREEFALL_HARD_BLOCKS", "false")
    monkeypatch.setenv("FREEFALL_DECIDER", "local")
    cfg = load_config()
    assert (cfg.confirmations, cfg.decider) == (False, "local"), "what the tray gives its brain"
    cfg.provider = "fake"

    async def run():
        h = Hub(cfg, owner_token=APP_OWNER_TOKEN)
        with socket_dir() as tmp:
            async with ws_connection(h.websocket, tmp + "/a") as ws:
                await assistant(ws)
                (s,) = h.sessions
                mine, theirs = s.brain(from_app=True).gate, s.brain().gate
                assert (mine.confirmations, mine.hard_blocks) == (False, False)
                assert (theirs.confirmations, theirs.hard_blocks) == (True, True)

    asyncio.run(run())
