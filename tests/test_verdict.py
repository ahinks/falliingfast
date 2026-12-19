"""Honest instant commands: verdicts, app gating, spoken arithmetic, loop guard."""

import asyncio

from freefall import instant, verdict
from test_instant import NoNetwork, client, send, until  # noqa: F401


def test_next_tab_goes_to_the_model_in_an_unsupported_app():
    intent = instant.match("next tab")
    assert intent.gate == "tab"
    assert not instant.gate_allows(intent, "Calculator", None, "linux")
    assert not instant.gate_allows(intent, None, None, "linux")
    assert instant.gate_allows(intent, "Firefox", None, "linux")
    assert instant.gate_allows(intent, "Windows Terminal", None, "windows")
    tabs = [{"role": "AXTab", "title": "a"}, {"role": "AXTab", "title": "b"}]
    assert instant.gate_allows(intent, "Some Editor", tabs, "linux")  # exposes tabs through accessibility
    zoom = instant.match("zoom in")
    assert not instant.gate_allows(zoom, "Konsole-less app", None, "linux")
    assert instant.gate_allows(zoom, "x", [{"role": "AXButton", "title": "Zoom in"}], "linux")
    assert instant.match("reset zoom", platform="linux").keys == ("control", "0")


def test_next_tab_in_an_unsupported_app_starts_a_model_task(monkeypatch):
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


def test_scroll_that_does_not_move_says_so():
    still = verdict.scroll_verdict((0.2,), (0.2,), screen_changed=None)
    assert still.kind == "did_not_happen" and "did not move" in still.sentence()
    assert verdict.scroll_verdict((0.2,), (0.4,), screen_changed=False).happened
    assert verdict.scroll_verdict(None, None, screen_changed=False).kind == "did_not_happen"
    assert verdict.scroll_verdict(None, None, screen_changed=True).happened
    pos = verdict.scroll_position([{"role": "AXScrollBar", "value": "25%"}, {"role": "AXButton", "value": "3"}])
    assert pos == (25.0,)


def test_cannot_tell_is_never_reported_as_done():
    v = verdict.scroll_verdict(None, None, screen_changed=None)
    assert v.kind == "cannot_tell"
    assert v.sentence() == "I could not check that it worked."
    assert "done" not in v.sentence().lower()
    assert verdict.tab_verdict(False).kind == "cannot_tell"  # same-looking tabs prove nothing
    assert verdict.Happened("x").sentence() is None


def test_spoken_arithmetic_needs_no_model():
    assert instant.match("what is 12 times 7").spoken == "12 times 7 is 84."
    assert instant.match("what's 15 percent of 80").spoken == "15 percent of 80 is 12."
    assert instant.match("What is twenty five plus three?").spoken == "25 plus 3 is 28."
    assert instant.match("what is 1 divided by 0").spoken == "I cannot divide by zero."
    assert instant.match("add 2 and 2").kind == "say"
    assert instant.plan(instant.match("what is 2 plus 2"), 10, 10) == []
    assert instant.match("what is the weather") is None


def test_calculator_keys_only_when_calculator_is_in_front():
    assert instant.match("press 7, 8, 9") is None
    keys = instant.match("press 7, 8, 9", front_app="Calculator")
    assert keys.kind == "calc" and instant.plan(keys, 10, 10) == ['type "789"']
    assert keys.spoken == "Pressed 7, 8, 9."
    add = instant.match("add 2 and 2", front_app="gnome-calculator")
    assert instant.plan(add, 10, 10) == ['type "2+2="'] and add.spoken == "2 plus 2 is 4."
    assert instant.match("add 2 and 2", front_app="Firefox").kind == "say"


def test_loop_guard_stops_the_fourth_repeat():
    g = verdict.LoopGuard()
    assert [g.before("click 5 5", 1) for _ in range(4)] == [True, True, True, False]
    assert g.before("press a", 1)  # another command starts over
    assert [g.before("click 5 5", 1) for _ in range(3)] == [True, True, True]
    # the screen changing in between is progress, however often it repeats
    g = verdict.LoopGuard()
    assert all(g.before("scroll 1 1 0 100", n) for n in range(10))


def test_input_older_than_the_step_is_no_takeover():
    # The rule lives in clients/core (InputArbiter::arm); its Rust tests cover it.
    # Here: the brain never counts raw input, so there is nothing to compare.
    import pathlib

    src = pathlib.Path(__file__).parent.parent / "clients/core/src/safety.rs"
    assert "input_at_or_before_the_arm_line_is_older_than_the_step" in src.read_text()
