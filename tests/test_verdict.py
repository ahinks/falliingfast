"""Honest instant commands: verdicts, app gating, spoken arithmetic, loop guard."""

import asyncio

import pytest

from freefall import instant, verdict
from freefall.types import Frame
from test_brain import _clicks, _live
from test_instant import NoNetwork, ack, client, page_moved, send, until


def test_next_tab_goes_to_the_model_in_an_unsupported_app():
    intent = instant.match("next tab")
    assert intent.gate == "tab"
    assert not instant.gate_allows(intent, "Calculator", None, "linux")
    assert not instant.gate_allows(intent, None, None, "linux")
    assert instant.gate_allows(intent, "Firefox", None, "linux")
    assert instant.gate_allows(intent, "Windows Terminal", None, "windows")
    # Ctrl+Tab is VS Code's recent-files picker; Konsole and Kate use other chords: the model decides.
    for app in ("Code", "Visual Studio Code", "Konsole", "Kate"):
        assert not instant.gate_allows(intent, app, None, "linux"), app
    tabs = [{"role": "AXTab", "title": "a"}, {"role": "AXTab", "title": "b"}]
    assert instant.gate_allows(intent, "Some Editor", tabs, "linux")  # exposes tabs through accessibility
    zoom = instant.match("zoom in")
    assert not instant.gate_allows(zoom, "Some Editor", None, "linux")
    assert instant.gate_allows(zoom, "Code", None, "linux")  # zoom keys are standard in VS Code
    assert instant.gate_allows(zoom, "x", [{"role": "AXSlider", "title": "Zoom"}], "linux")
    # the Zoom meeting app's "Zoom" button is no zoom control
    assert not instant.gate_allows(zoom, "Zoom", [{"role": "AXButton", "title": "Zoom"}], "linux")
    assert instant.match("reset zoom", platform="linux").keys == ("control", "0")


def test_the_session_gate_follows_the_front_app(monkeypatch):
    NoNetwork(monkeypatch)

    async def run():
        async with client("dry-run") as (ws, s):
            await send(ws, "client.state", held=[], frontmost_app="Calculator")
            await asyncio.sleep(0.1)
            intent = instant.match("next tab")
            assert not await s.gate_open(intent)
            await send(ws, "client.state", held=[], frontmost_app="Firefox")
            await asyncio.sleep(0.1)
            assert await s.gate_open(intent)

    asyncio.run(run())


def _bars(*pairs):
    return tuple(((name,), value) for name, value in pairs)


def test_scroll_that_does_not_move_says_so():
    still = verdict.scroll_verdict(_bars(("v", 0.2)), _bars(("v", 0.2)), direction=1, screen_changed=None)
    assert still.kind == "did_not_happen" and "did not move" in still.sentence()
    frame_only = verdict.scroll_verdict(None, None, direction=1, screen_changed=True)
    assert frame_only.happened and frame_only.reason == "the screen changed"  # never "the page moved"
    assert verdict.scroll_verdict(None, None, direction=1, screen_changed=False).reason == "the screen did not change"
    assert verdict.zoom_verdict(True).reason == "the screen changed"
    els = [{"role": "AXScrollBar", "value": "25%", "id": "vbar"}, {"role": "AXButton", "value": "3"}]
    assert verdict.scroll_position(els) == ((("vbar",), 25.0),)


def test_a_matched_bar_that_moved_the_scrolled_way_is_happened():
    down = verdict.scroll_verdict(_bars(("v", 0.2)), _bars(("v", 0.4)), direction=1, screen_changed=False)
    assert down.happened and down.reason == "the scroll position moved"
    up = verdict.scroll_verdict(_bars(("v", 0.4)), _bars(("v", 0.2)), direction=-1, screen_changed=None)
    assert up.happened


def test_bars_that_cannot_be_matched_prove_nothing():
    # Another count, or the same count with other identities (the page re-populated).
    more = verdict.scroll_verdict(_bars(("v", 0.2)), _bars(("v", 0.4), ("h", 0.1)), direction=1, screen_changed=True)
    assert more.kind == "cannot_tell"
    other = verdict.scroll_verdict(_bars(("old", 0.2)), _bars(("new", 0.6)), direction=1, screen_changed=True)
    assert other.kind == "cannot_tell"


def test_a_bar_that_moved_the_wrong_way_is_cannot_tell():
    wrong = verdict.scroll_verdict(_bars(("v", 0.4)), _bars(("v", 0.2)), direction=1, screen_changed=True)
    assert wrong.kind == "cannot_tell" and "other way" in wrong.reason


def test_cannot_tell_is_never_reported_as_done():
    v = verdict.scroll_verdict(None, None, direction=1, screen_changed=None)
    assert v.kind == "cannot_tell"
    assert v.sentence() == "I could not check that it worked."
    assert "done" not in v.sentence().lower() and "worked" not in v.note()
    assert verdict.tab_verdict(False).kind == "cannot_tell"  # same-looking tabs prove nothing
    assert verdict.Happened("x").sentence() is None
    sent = verdict.Sent()
    assert sent.sentence() is None and sent.wire()["basis"] == "delivered"  # silent for voice
    assert "Sent" in sent.note() and "Not checked" in sent.note()


def test_spoken_arithmetic_needs_no_model():
    assert instant.match("what is 12 times 7").spoken == "12 times 7 is 84."
    assert instant.match("what's 15 percent of 80").spoken == "15 percent of 80 is 12."
    assert instant.match("What is twenty five plus three?").spoken == "25 plus 3 is 28."
    assert instant.match("what is a hundred and five plus one").spoken == "105 plus 1 is 106."
    assert instant.match("what is 1 divided by 0").spoken == "I cannot divide by zero."
    assert instant.match("add 2 and 2").kind == "say"
    assert instant.plan(instant.match("what is 2 plus 2"), 10, 10) == []
    assert instant.match("what is the weather") is None


@pytest.mark.parametrize(
    "text",
    [
        "what is two five plus 1",  # not a number
        "what is twenty twenty plus 1",
        "what is 0.0000001 plus 1",  # would be said as 0
        "what is 999999999999 times 999999999999",  # result too big to say
        "what is 1 divided by 3000000",  # result would be said as 0
        "what is 99999999999999999999 plus 1",
    ],
)
def test_arithmetic_that_cannot_be_said_exactly_goes_to_the_model(text):
    assert instant.match(text) is None
    assert instant.match(text, app="Calculator") is None


def test_calculator_keys_only_when_calculator_is_in_front():
    assert instant.match("press 7, 8, 9") is None
    one = instant.match("press 7", app="Calculator")
    assert instant.plan(one, 100, 100) == ["press 7"] and one.spoken == "Pressed 7."
    keys = instant.match("press 7, 8, 9", app="Calculator")
    assert keys.kind == "calc" and instant.plan(keys, 10, 10) == ['type "789"']
    assert keys.spoken == "Pressed 7, 8, 9."
    add = instant.match("add 2 and 2", app="gnome-calculator")
    assert (
        instant.plan(add, 10, 10) == ["press escape", 'type "2+2="'] and add.spoken == "2 plus 2 is 4."
    )  # cleared first
    assert instant.match("add 2 and 2", app="Firefox").kind == "say"


def test_loop_guard_stops_the_fourth_repeat():
    g = verdict.LoopGuard()
    assert [g.before("click 5 5", 1) for _ in range(4)] == [True, True, True, False]
    assert g.before("press a", 1)  # another command starts over
    assert [g.before("click 5 5", 1) for _ in range(3)] == [True, True, True]
    # the screen changing in between is progress, however often it repeats
    g = verdict.LoopGuard()
    assert all(g.before("scroll 1 1 0 100", n) for n in range(10))


def test_the_brain_stops_a_command_repeated_four_times_and_each_run_starts_over():
    brain, provider, backend, _ = _live("click 5 5\nclick 5 5\nclick 5 5\nclick 5 5\n", max_turns=2)
    first = asyncio.run(brain.run("press the button"))
    assert first.status == "stuck" and "click 5 5" in first.error
    assert _clicks(backend) == 3  # the fourth never ran
    second = asyncio.run(brain.run("press it again"))
    assert second.status == "stuck" and _clicks(backend) == 6  # a new run, a new count


def _unchanged(s, ahead=5.0):
    """A frame captured well after now that did not change."""
    s.ring.push(Frame(b"\xff\xd8same", 128, 96, s.clock.now() + ahead, changed=False))


def test_screen_changed_since_tells_changed_unchanged_and_nothing_to_compare(monkeypatch):
    NoNetwork(monkeypatch)

    async def run():
        async with client("drive") as (ws, s):
            c0, t0 = s.ring.changes, s.clock.now() + 1000  # no frame is that late
            assert await s.screen_changed_since(c0, t0, wait=0.05) is None
            _unchanged(s)
            assert await s.screen_changed_since(c0, s.clock.now(), wait=0.05) is False
            s.ring.push(Frame(b"\xff\xd8new", 128, 96, s.clock.now() + 6, changed=True))
            assert await s.screen_changed_since(c0, s.clock.now(), wait=0.05) is True

    asyncio.run(run())


def test_check_instant_says_sent_for_presses_and_observed_only_for_what_it_read(monkeypatch):
    NoNetwork(monkeypatch)

    async def run():
        async with client("drive") as (ws, s):
            probe = (None, s.ring.changes)
            press = await s.check_instant(instant.match("press control+l"), True, probe)
            assert (press.kind, press.basis) == ("happened", "delivered")
            opened = await s.check_instant(instant.match("open Notes"), True, probe)
            assert (opened.kind, opened.basis) == ("happened", "observed")
            assert (await s.check_instant(instant.match("click"), False, probe)).kind == "did_not_happen"
            _unchanged(s)
            zoom = await s.check_instant(instant.match("zoom in"), True, probe)
            assert zoom.kind == "did_not_happen" and zoom.reason == "the screen did not change"
        async with client("dry-run") as (ws, s):
            dry = await s.check_instant(instant.match("scroll down"), True, (None, 0))
            assert dry.kind == "cannot_tell"

    asyncio.run(run())


def test_the_scroll_wait_ends_as_soon_as_accessibility_shows_the_move(monkeypatch):
    NoNetwork(monkeypatch)

    async def run():
        async with client("drive") as (ws, s):

            async def read_ax():
                return [{"role": "AXScrollBar", "value": "0.4", "id": "v"}]

            s.read_ax = read_ax
            t0 = asyncio.get_running_loop().time()
            v = await s.check_instant(instant.match("scroll down"), True, (_bars(("v", 0.1)), s.ring.changes))
            assert v.happened and v.reason == "the scroll position moved"
            assert asyncio.get_running_loop().time() - t0 < 0.3

    asyncio.run(run())


def test_the_verdict_reaches_task_updated_and_a_failed_step_ends_stopped(monkeypatch):
    NoNetwork(monkeypatch)

    async def run():
        async with client("drive") as (ws, s):
            # A click the client acknowledged: sent, nothing said, state done.
            await send(ws, "input.text.append", text="click", pointer=dict(x=110, y=60))
            c = (await until(ws, "computer.commands"))["cmds"][0]
            await ack(ws, c)
            done = await until(ws, "task.updated", state="done")
            assert done["verdict"] == dict(kind="happened", basis="delivered", reason="the client confirmed it")
            assert any("Sent" in n for n in done["notes"]) and not any("worked" in n for n in done["notes"])
            await asyncio.wait_for(s.job, 1)
            # A scroll whose screen did not change: said plainly, and the task ends stopped.
            await send(ws, "input.text.append", text="scroll down")
            c = (await until(ws, "computer.commands"))["cmds"][0]
            await ack(ws, c)
            await page_moved(ws, s, "white")  # a later frame, the same picture
            assert "nothing on screen moved" in (await until(ws, "error", code="instant"))["message"]
            stopped = await until(ws, "task.updated", state="stopped", title="scroll down")
            assert stopped["verdict"]["kind"] == "did_not_happen" and stopped["verdict"]["basis"] == "observed"
            await asyncio.wait_for(s.job, 1)
            # Nothing to compare: it says it could not check, never that it is done.
            await send(ws, "client.state", held=[], frontmost_app="Firefox")
            await asyncio.sleep(0.05)
            await send(ws, "input.text.append", text="next tab")  # an unchanged screen proves nothing about tabs
            c = (await until(ws, "computer.commands"))["cmds"][0]
            await ack(ws, c)
            assert (await until(ws, "say"))["text"] == "I could not check that it worked."
            # A refused step stores its DidNotHappen verdict too.
            await asyncio.wait_for(s.job, 1)
            await send(ws, "input.text.append", text="open Nonexistent App")
            c = (await until(ws, "computer.commands"))["cmds"][0]
            await ack(ws, c, ok=False, error="open_not_found")
            await until(ws, "error", code="instant")
            refused = await until(ws, "task.updated", state="stopped", title="open Nonexistent App")
            assert refused["verdict"]["kind"] == "did_not_happen"

    asyncio.run(run())


# Takeover counting only input newer than the step's own work lives in clients/core
# (InputArbiter::arm); its tests are input_at_or_before_the_arm_line_is_older_than_the_step
# in core/src/safety.rs and input_older_than_the_step_is_no_takeover in core/tests/session_fake.rs.
