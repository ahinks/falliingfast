"""MCP control routing across several open app sessions.

Control requests go to the oldest open session; when it closes, the next
oldest takes over; with none open the answer is "offline".
"""

from __future__ import annotations

import asyncio
import json

from freefall import server
from freefall.config import Config


class FakeSession:
    def __init__(self, name):
        self.name = name

    async def call(self, **req):
        return {"from": self.name, "req": req}


async def ask(hub, payload):
    async def handler(reader, writer):
        await hub.control(reader, writer)

    listener = await asyncio.start_server(handler, "127.0.0.1", 0)
    port = listener.sockets[0].getsockname()[1]
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    try:
        writer.write((json.dumps(payload) + "\n").encode())
        await writer.drain()
        return json.loads(await reader.readline())
    finally:
        writer.close()
        listener.close()
        await listener.wait_closed()


def test_control_goes_to_the_oldest_session():
    async def run():
        hub = server.Hub(Config())
        first, second = FakeSession("first"), FakeSession("second")
        hub.sessions[first] = None
        hub.sessions[second] = None
        result = await ask(hub, {"op": "tasks"})
        assert result == {"value": {"from": "first", "req": {"op": "tasks"}}}

    asyncio.run(run())


def test_control_moves_on_when_the_oldest_closes():
    async def run():
        hub = server.Hub(Config())
        first, second = FakeSession("first"), FakeSession("second")
        hub.sessions[first] = None
        hub.sessions[second] = None
        hub.sessions.pop(first)
        result = await ask(hub, {"op": "tasks"})
        assert result == {"value": {"from": "second", "req": {"op": "tasks"}}}

    asyncio.run(run())


def test_no_session_is_still_offline():
    async def run():
        hub = server.Hub(Config())
        assert await ask(hub, {"op": "tasks"}) == {"offline": True}

    asyncio.run(run())
