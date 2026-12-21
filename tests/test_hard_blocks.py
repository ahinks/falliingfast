"""The switch for the hard blocks: on, dangerous shell text is refused; off, it
is a risky step like any other. Only the person can turn it off."""

import asyncio

import pytest
from brain_host import as_brain_host
from freefall.commands import parse_line
from freefall.config import CWD_CONFIG_UNTRUSTED, Config, load_config
from freefall.decide.local import LocalDecider
from freefall.safety.gate import SafetyGate

WIPE = 'type "sudo rm -rf / --no-preserve-root"'
SECOND_AGENT = 'type "freefall run --live --yes-live --text hi"'


@pytest.fixture(autouse=True)
def linux(monkeypatch):
    as_brain_host(monkeypatch, "linux")


def action(line, **kw):
    gate = SafetyGate(LocalDecider(), platform="linux", **kw)

    async def run():
        cmd = parse_line(line)
        return gate.ordered_verdict(cmd, await gate.assess(cmd)).action

    return asyncio.run(run())


@pytest.mark.parametrize("line", [WIPE, SECOND_AGENT])
def test_blocked_by_default_asked_with_blocks_off_and_run_only_with_both_off(line):
    assert action(line) == "deny"
    assert action(line, confirmations=False) == "deny", "the prompts switch alone never lifts a block"
    assert action(line, hard_blocks=False) == "confirm"
    assert action(line, hard_blocks=False, confirmations=False) == "allow"


def test_a_line_typed_in_pieces_follows_the_same_switch():
    for off, want in ((False, "deny"), (True, "confirm")):
        gate = SafetyGate(LocalDecider(), platform="linux", hard_blocks=not off)
        gate.line.text = "sudo rm -rf / --no-preserve-root"
        assert gate.line_check(parse_line("press return")).action == want


def test_on_by_default_and_a_project_folder_cannot_turn_it_off(monkeypatch):
    assert Config().hard_blocks
    assert "hard_blocks" in CWD_CONFIG_UNTRUSTED
    monkeypatch.setenv("FREEFALL_HARD_BLOCKS", "false")
    assert not load_config().hard_blocks
