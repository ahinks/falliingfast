#!/usr/bin/env python3
"""Measure the tray app: how fast it is, what it costs while idle, and what
each request uses, typed and spoken. Writes BENCH.md (and BENCH-raw.jsonl,
every run's rows, next to it).

    python clients/tray/scripts/bench.py --report clients/tray/BENCH.md
    python clients/tray/scripts/bench.py --real --report clients/tray/BENCH-real.md
    python clients/tray/scripts/bench.py screenspot --pointer vlm:ollama:qwen3-vl:2b-instruct

Run it with the brain's Python (the repository's .venv): it imports nothing
from the brain but starts it, and the recorder needs `websockets`.

How it drives the app: the built app runs as `freefall-tray --fake --bench`
(core's fake desktop: a fixture frame, no input reaches any app) under a
headless sway (Wayland) or Qt's offscreen platform. Commands go to the app
on stdin and what happens comes back on stdout (src/bench.rs): a tap of
push to talk, a hold and its release, a typed request. Spoken requests go
through the app's own push-to-talk path: the stand-in microphone hears a
tone while push to talk is held, the brain's fake speech to text
(FREEFALL_STT=fake:, its words from FREEFALL_FAKE_STT_FILE) turns it into
the request's words, the transcript's id comes back, and the app sends the
request with that id, so the task counts the speech (modality voice).

Sandbox runs use the brain with stand-in models: the planner is
`fake:demo` (one scripted reply: say, move, click, type, done), the safety
checks are the fake decider and speech to text is fake. Stand-ins count
every call exactly but report no tokens and no cost: those need `--real`.
Images are what the brain really sent (counted at each call site).

`--real` uses the owner's own Settings and keys: the app starts the brain
itself, so keys come from the OS keyring into the brain's environment and
never pass through this script (nothing here reads or prints them). The
brain the app starts is this script's `brain-proxy`, which starts the real
brain behind the stream recorder (FREEFALL_BRAIN_CMD).

Every number says what it measured; medians include failures; a path that
could not run here says why instead of a number.
"""

from __future__ import annotations

import argparse
import asyncio
import contextlib
import io
import json
import math
import os
import platform as host_platform
import queue
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import wave
from dataclasses import dataclass
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
TRAY = ROOT / "clients" / "tray"
APP_PORT = 8765  # where the tray looks for its brain
BRAIN_PORT = 8775  # the brain behind the recorder
CLK_TCK = os.sysconf("SC_CLK_TCK") if hasattr(os, "sysconf") else 100

# ------------------------------------------------------------------ the request set
#
# Each request declares what it must cost: "none" means no model call of any
# kind (instant commands and saved workflows; a spoken one adds exactly one
# speech-to-text call), "model" means the planner runs at least once.
# `spoken` is what a recognizer writes (capital, full stop), fed through the
# fake speech to text. Airglide's comparison (castor639/airglide README,
# commit 6f4d35b, "how it compares") names six of its ten spoken requests;
# the other four are not published, so they are not here.

AIRGLIDE = "airglide"
REQUESTS: list[dict] = [
    {"id": "ag-calc-add", "text": "open calculator and add 2 and 2", "expect": "model", "from": AIRGLIDE},
    {"id": "ag-press-7", "text": "press 7", "expect": "check", "from": AIRGLIDE},
    {"id": "ag-two-apps", "text": "open safari and mail", "expect": "model", "from": AIRGLIDE},
    {"id": "ag-scroll", "text": "scroll down", "expect": "none", "from": AIRGLIDE},
    {"id": "ag-switch", "text": "switch to safari", "expect": "model", "from": AIRGLIDE},
    {
        "id": "ag-reload",
        "text": "reload the page",
        "expect": "model",
        "from": AIRGLIDE,
        "note": "Airglide's decline case (a text editor in front); here the fake app is in front",
    },
    {
        "id": "ff-next-tab",
        "text": "next tab",
        "expect": "model",
        "note": "gated: the fake app is no browser, so the model decides",
    },
    {"id": "ff-zoom", "text": "zoom in", "expect": "model", "note": "gated like next tab"},
    {"id": "ff-times", "text": "what is 84 times 36", "spoken": "What is 84 times 36?", "expect": "none"},
    {"id": "ff-percent", "text": "what is 15 percent of 80", "spoken": "What is 15 percent of 80?", "expect": "none"},
    {"id": "ff-pages", "text": "scroll up 2 pages", "expect": "none"},
    {"id": "ff-again", "text": "again", "expect": "none", "note": "repeats the scroll before it"},
    {"id": "ff-open", "text": "open files", "expect": "check"},
    {"id": "ff-type", "text": "type hello world", "expect": "check"},
    {
        "id": "ff-click",
        "text": "click",
        "expect": "declined",
        "note": "the fake desktop has no pointer over the screen, so the right answer is to say so: no task, no model",
    },
    {
        "id": "ff-workflow",
        "text": "run workflow bench-scroll",
        "expect": "none",
        "note": 'saved before the set with: save workflow bench-scroll ["scroll down", "scroll up"]',
    },
    {"id": "ff-invoice", "text": "find the invoice from last week and open it", "expect": "model"},
    {"id": "ff-summary", "text": "summarize this page", "expect": "model"},
]
SETUP = ['save workflow bench-scroll ["scroll down", "scroll up"]']


def spoken_words(req: dict) -> str:
    """What a recognizer would write for the request."""
    if "spoken" in req:
        return req["spoken"]
    text = req["text"]
    return text[:1].upper() + text[1:] + "."


# ------------------------------------------------------------------ small helpers


def shown(path: Path) -> str:
    """A path for the report: from the repository root when inside it."""
    return str(path.relative_to(ROOT)) if path.is_relative_to(ROOT) else path.name


def now_utc() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M UTC")


def median(xs):
    xs = [x for x in xs if x is not None]
    return statistics.median(xs) if xs else None


def fmt(x, unit="", digits=1):
    if x is None:
        return "n/a"
    if isinstance(x, float):
        x = round(x, digits)
        if digits == 0:
            x = int(x)
    return f"{x}{unit}"


def spread(xs, unit="", digits=1):
    xs = [x for x in xs if x is not None]
    if not xs:
        return "n/a"
    return f"{fmt(median(xs), unit, digits)} ({fmt(min(xs), '', digits)} to {fmt(max(xs), '', digits)}, n={len(xs)})"


def port_open(port: int) -> bool:
    with socket.socket() as s:
        s.settimeout(0.2)
        return s.connect_ex(("127.0.0.1", port)) == 0


def wait_port(port: int, timeout: float, proc=None) -> bool:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if port_open(port):
            return True
        if proc is not None and proc.poll() is not None:
            return False
        time.sleep(0.05)
    return False


def machine() -> dict:
    cpu = ""
    with contextlib.suppress(OSError):
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    mem = ""
    with contextlib.suppress(OSError):
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemTotal"):
                mem = f"{int(line.split()[1]) / 1024 / 1024:.1f} GiB"
    osname = host_platform.platform()
    with contextlib.suppress(OSError):
        for line in Path("/etc/os-release").read_text().splitlines():
            if line.startswith("PRETTY_NAME="):
                osname = line.split("=", 1)[1].strip('"') + f" (kernel {host_platform.release()})"
    qt = ""
    for qmake in ("qmake6", "qmake"):
        with contextlib.suppress(OSError, subprocess.SubprocessError):
            qt = subprocess.run(
                [qmake, "-query", "QT_VERSION"], capture_output=True, text=True, timeout=10
            ).stdout.strip()
            if qt:
                break
    commit = ""
    with contextlib.suppress(OSError, subprocess.SubprocessError):
        commit = subprocess.run(
            ["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"], capture_output=True, text=True, timeout=10
        ).stdout.strip()
        dirty = subprocess.run(
            ["git", "-C", str(ROOT), "status", "--porcelain", "--untracked-files=no"],
            capture_output=True,
            text=True,
            timeout=10,
        ).stdout.strip()
        if dirty:
            commit += " plus uncommitted changes"
    return {
        "cpu": cpu,
        "cores": os.cpu_count(),
        "memory": mem,
        "os": osname,
        "qt": qt,
        "python": host_platform.python_version(),
        "commit": commit,
        "date": now_utc(),
    }


# ------------------------------------------------------------------ /proc


def threads(pid: int) -> dict[str, tuple[str, int]]:
    """Context switches (wakeups) of each thread of `pid`: tid -> (name, count)."""
    out = {}
    with contextlib.suppress(OSError):
        for task in Path(f"/proc/{pid}/task").iterdir():
            try:
                status = (task / "status").read_text()
            except OSError:
                continue
            fields = dict(line.split(":", 1) for line in status.splitlines() if ":" in line)
            n = int(fields.get("voluntary_ctxt_switches", "0")) + int(fields.get("nonvoluntary_ctxt_switches", "0"))
            out[task.name] = (fields.get("Name", "?").strip(), n)
    return out


def cpu_ticks(pid: int) -> int:
    with contextlib.suppress(OSError, IndexError, ValueError):
        stat = Path(f"/proc/{pid}/stat").read_text()
        rest = stat.rsplit(")", 1)[1].split()
        return int(rest[11]) + int(rest[12])  # utime, stime (all threads)
    return 0


def rss_mb(pid: int) -> float | None:
    with contextlib.suppress(OSError):
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1]) / 1024
    return None


@dataclass
class Window:
    """What a process did between two readings."""

    seconds: float
    cpu_pct: float
    wakeups_per_s: float
    by_thread: dict[str, int]


def watch(pid: int, seconds: float) -> Window:
    t0, c0, th0 = time.monotonic(), cpu_ticks(pid), threads(pid)
    time.sleep(seconds)
    t1, c1, th1 = time.monotonic(), cpu_ticks(pid), threads(pid)
    return window(t0, c0, th0, t1, c1, th1)


def window(t0, c0, th0, t1, c1, th1) -> Window:
    dt = t1 - t0
    by: dict[str, int] = {}
    for tid, (name, n) in th1.items():
        woke = n - th0.get(tid, (name, 0))[1]
        if woke > 0:
            by[name] = by.get(name, 0) + woke
    total = sum(by.values())
    return Window(dt, (c1 - c0) / CLK_TCK / dt * 100, total / dt, dict(sorted(by.items(), key=lambda kv: -kv[1])))


# ------------------------------------------------------------------ the compositor


class Compositor:
    """A headless sway (Wayland, layer shell) or Qt's offscreen platform.
    `sway-no-gl` is sway with Qt drawing without OpenGL: it tells what of the
    app's memory is the software graphics driver's."""

    def __init__(self, kind: str, scratch: Path):
        self.kind, self.proc, self.env = kind, None, {}
        if kind == "offscreen":
            self.env = {"QT_QPA_PLATFORM": "offscreen"}
            return
        if kind == "desktop":  # the person's own session (--real)
            return
        runtime = scratch / f"xdg-{kind}"
        shutil.rmtree(runtime, ignore_errors=True)
        runtime.mkdir(mode=0o700, parents=True)
        conf = scratch / "sway.conf"
        conf.write_text("")
        env = dict(
            os.environ,
            XDG_RUNTIME_DIR=str(runtime),
            WLR_BACKENDS="headless",
            WLR_LIBINPUT_NO_DEVICES="1",
            WLR_RENDERER="pixman",
        )
        self.proc = subprocess.Popen(
            ["sway", "-c", str(conf)], env=env, stdout=subprocess.DEVNULL, stderr=(scratch / "sway.log").open("w")
        )
        end = time.monotonic() + 10
        sock = None
        while time.monotonic() < end and sock is None:
            sock = next(
                (p.name for p in runtime.iterdir() if p.name.startswith("wayland-") and not p.name.endswith(".lock")),
                None,
            )
            time.sleep(0.05)
        if sock is None:
            raise SystemExit("sway did not start (see sway.log)")
        self.env = {"QT_QPA_PLATFORM": "wayland", "WAYLAND_DISPLAY": sock, "XDG_RUNTIME_DIR": str(runtime)}
        if kind == "sway-no-gl":
            self.env["QT_QUICK_BACKEND"] = "software"

    def close(self):
        if self.proc:
            self.proc.terminate()
            with contextlib.suppress(subprocess.TimeoutExpired):
                self.proc.wait(5)


# ------------------------------------------------------------------ the brain


class Brain:
    """`freefall serve` with stand-in models (sandbox)."""

    def __init__(self, python: str, port: int, home: Path, provider="fake:demo", extra_env=None):
        self.home = home
        self.stt_file = home / "next-words.txt"
        self.stt_file.write_text("")
        env = dict(os.environ, HOME=str(home), FREEFALL_FAKE_STT_FILE=str(self.stt_file), PYTHONUNBUFFERED="1")
        env.pop("FREEFALL_EXIT_WITH_APP", None)
        env.update(extra_env or {})
        cmd = [
            python,
            "-m",
            "freefall.cli",
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            str(port),
            "--provider",
            provider,
            "--decider",
            "fake",
            "--stt",
            "fake:",
        ]
        self.log = (home / "brain.log").open("w")
        self.proc = subprocess.Popen(
            cmd, cwd=home, env=env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=subprocess.STDOUT
        )
        if not wait_port(port, 30, self.proc):
            self.close()
            raise SystemExit(f"the brain did not start: see {home / 'brain.log'}")
        self.pid = self.proc.pid

    def hear(self, words: str):
        self.stt_file.write_text(words + "\n", encoding="utf-8")

    def close(self):
        self.proc.terminate()
        with contextlib.suppress(subprocess.TimeoutExpired):
            self.proc.wait(5)
        if self.proc.poll() is None:
            self.proc.kill()
        self.log.close()


# ------------------------------------------------------------------ the recorder and the stub brain


class Recorder:
    """A WebSocket relay between the app (APP_PORT) and a brain: it records
    every text message both ways (binary frames by size only), so a run's
    brain streams can be replayed (`Stub`). Runs on its own event loop."""

    def __init__(self, listen: int, upstream: int | None = None, stub: "Stub | None" = None):
        self.listen, self.upstream, self.stub = listen, upstream, stub
        self.rows: list[dict] = []
        self.loop = asyncio.new_event_loop()
        self.ready = threading.Event()
        self.thread = threading.Thread(target=self._run, name="recorder", daemon=True)
        self.thread.start()
        if not self.ready.wait(10):
            raise SystemExit("the recorder did not start")

    def _run(self):
        asyncio.set_event_loop(self.loop)
        self.loop.run_until_complete(self._serve())

    async def _serve(self):
        import logging

        from websockets.asyncio.server import serve

        # wait_port and the app probe the port without a handshake.
        logging.getLogger("websockets.server").setLevel(logging.CRITICAL)
        self.stop = asyncio.Event()
        n = 0

        async def handle(ws):
            nonlocal n
            n += 1
            if self.stub is not None:
                await self.stub.session(ws, n)
            else:
                await self._relay(ws, n)

        async with serve(handle, "127.0.0.1", self.listen, ping_interval=None, max_size=None):
            self.ready.set()
            await self.stop.wait()

    async def _relay(self, app, n):
        from websockets.asyncio.client import connect
        from websockets.exceptions import ConnectionClosed

        try:
            async with connect(
                f"ws://127.0.0.1:{self.upstream}/v1/session", ping_interval=None, max_size=None
            ) as brain:

                async def pump(src, dst, way):
                    with contextlib.suppress(ConnectionClosed):
                        async for msg in src:
                            self.note(n, way, msg)
                            await dst.send(msg)

                tasks = [asyncio.create_task(pump(app, brain, "app")), asyncio.create_task(pump(brain, app, "brain"))]
                _, pending = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
                for t in pending:
                    t.cancel()
        except Exception:  # noqa: BLE001 - either side going away ends the relay
            pass

    def note(self, n, way, msg):
        row = {"conn": n, "from": way, "t": time.monotonic()}
        if isinstance(msg, bytes):
            row["bytes"] = len(msg)
        else:
            with contextlib.suppress(ValueError):
                row["msg"] = json.loads(msg)
                for data in (row["msg"], row["msg"].get("data")) if isinstance(row["msg"], dict) else ():
                    if isinstance(data, dict):  # the owner handshake is nobody's data
                        data.pop("owner_nonce", None)
                        data.pop("owner_proof", None)
        self.rows.append(row)

    def close(self):
        self.loop.call_soon_threadsafe(self.stop.set)
        self.thread.join(5)


class Stub:
    """Replays recorded brain streams: each typed request gets the brain's
    messages recorded after the same words; each push-to-talk end gets the
    messages recorded after the speech that `expect` names. Nothing runs a
    model; the numbers are the recorded ones, so a replay is exact."""

    def __init__(self, rows: list[dict]):
        self.created: dict | None = None
        self.by_text: dict[str, list[list[dict]]] = {}
        self.by_speech: dict[str, list[list[dict]]] = {}
        self.expect = ""
        self.used: dict[tuple, int] = {}
        current: dict[int, list] = {}  # per connection: the group brain messages go to
        speech: list[list] = []
        for row in rows:
            msg, conn = row.get("msg"), row["conn"]
            if not msg:
                continue
            if row["from"] == "app":
                if msg.get("type") == "input.text.append":
                    current[conn] = []
                    self.by_text.setdefault(msg["data"].get("text", ""), []).append(current[conn])
                elif msg.get("type") == "input.audio.end":
                    current[conn] = []
                    speech.append(current[conn])
            elif msg.get("type") == "session.created":
                self.created = self.created or msg
            elif conn in current:
                current[conn].append({"dt": row["t"], "msg": msg})
        # A push to talk's messages are found by the words its transcript carries.
        for group in speech:
            said = [m["msg"]["data"].get("text", "") for m in group if m["msg"].get("type") == "live.transcript"]
            self.by_speech.setdefault(said[0] if said else "", []).append(group)

    def pick(self, table, key):
        groups = table.get(key) or []
        if not groups:
            return []
        i = self.used.get((id(table), key), 0)
        self.used[(id(table), key)] = i + 1
        return groups[min(i, len(groups) - 1)]

    async def session(self, ws, n):
        try:
            async for raw in ws:
                if isinstance(raw, bytes):
                    continue
                msg = json.loads(raw)
                kind = msg.get("type")
                if kind == "session.create" and self.created:
                    await ws.send(json.dumps(self.created))
                elif kind == "input.text.append":
                    await self.play(ws, self.pick(self.by_text, msg["data"].get("text", "")))
                elif kind == "input.audio.end":
                    await self.play(ws, self.pick(self.by_speech, self.expect))
        except Exception:  # noqa: BLE001 - the app went away
            pass

    async def play(self, ws, group):
        last = None
        for item in group:
            if last is not None:
                await asyncio.sleep(min(max(item["dt"] - last, 0), 1.0))
            last = item["dt"]
            await ws.send(json.dumps(item["msg"]))


# ------------------------------------------------------------------ a stub model server


class StubModel:
    """An OpenAI-compatible endpoint on loopback that is no model: a planner
    request (streamed) gets a scripted reply, a pointer request one fixed
    coordinate. It reports no tokens, but it sees what the brain really
    sends: the prompt's characters and the screenshots' bytes, per call."""

    def __init__(self, script: str):
        self.calls: list[dict] = []
        calls = self.calls

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                chars = images = image_bytes = 0
                for m in body["messages"]:
                    content = m["content"]
                    parts = [{"type": "text", "text": content}] if isinstance(content, str) else content
                    for part in parts:
                        if part["type"] == "text":
                            chars += len(part["text"])
                        else:
                            images += 1
                            image_bytes += len(part["image_url"]["url"].split(",", 1)[1]) * 3 // 4
                stream = bool(body.get("stream"))
                calls.append(
                    {
                        "kind": "planner" if stream else "pointer",
                        "prompt_chars": chars,
                        "images": images,
                        "image_bytes": image_bytes,
                    }
                )
                self.send_response(200)
                self.send_header("content-type", "text/event-stream" if stream else "application/json")
                self.end_headers()
                if stream:
                    chunk = {"choices": [{"delta": {"content": script}}]}
                    self.wfile.write(f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode())
                else:
                    reply = {"choices": [{"message": {"content": '{"x": 640, "y": 360}'}}]}
                    self.wfile.write(json.dumps(reply).encode())

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}/v1"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


# ------------------------------------------------------------------ the app


class App:
    """The built app in bench mode."""

    def __init__(self, exe: Path, home: Path, compositor: Compositor, extra_env=None, settings: str | None = None):
        cfg = home / ".config" / "freefall"
        cfg.mkdir(parents=True, exist_ok=True)
        if settings is not None:
            (cfg / "tray.toml").write_text(settings)
        env = dict(
            os.environ,
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / ".config"),
            XDG_STATE_HOME=str(home / ".state"),
            QT_FORCE_STDERR_LOGGING="1",
        )
        env.update(compositor.env)
        env.update(extra_env or {})
        self.events: queue.Queue = queue.Queue()
        self.seen: list[dict] = []
        self.last_task = 0  # the newest task id a request of the set started
        self.err = (home / "app.log").open("a")
        self.log = (home / "events.jsonl").open("a", buffering=1)
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen(
            [str(exe), "--fake", "--bench"],
            cwd=home,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.err,
            text=True,
            bufsize=1,
        )
        self.pid = self.proc.pid
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            self.log.write(line)
            with contextlib.suppress(ValueError):
                ev = json.loads(line)
                ev["_at"] = time.monotonic()
                self.events.put(ev)

    def send(self, line: str):
        # An app that went away answers nothing: the waits time out and say so.
        with contextlib.suppress(OSError, ValueError):
            self.proc.stdin.write(line + "\n")
            self.proc.stdin.flush()

    def wait(self, ok, timeout=30.0):
        """The first event (new since the last wait) for which `ok` holds."""
        end = time.monotonic() + timeout
        while True:
            left = end - time.monotonic()
            if left <= 0:
                return None
            try:
                ev = self.events.get(timeout=left)
            except queue.Empty:
                return None
            self.seen.append(ev)
            if ok(ev):
                return ev

    def drain(self):
        while True:
            try:
                self.seen.append(self.events.get_nowait())
            except queue.Empty:
                return

    def counters(self) -> dict:
        self.send("counters")
        return self.wait(lambda e: e["ev"] == "counters", 10) or {}

    def close(self):
        with contextlib.suppress(OSError, ValueError):
            self.send("quit")
        with contextlib.suppress(subprocess.TimeoutExpired):
            self.proc.wait(10)
        if self.proc.poll() is None:
            self.proc.kill()
        self.err.close()
        self.log.close()


def ev_is(kind, **fields):
    return lambda e: e.get("ev") == kind and all(e.get(k) == v for k, v in fields.items())


# ------------------------------------------------------------------ system measurements

DEMO_SETTINGS = 'provider = "Demo"\n'


SETTLE_S = 12
# What the plan allows, checked against the medians (tests/idle.rs keeps the idle ones).
BUDGETS = [
    ("idle CPU", "app_cpu_pct", 1, "%"),
    ("memory with three assistants busy", "app_rss_busy_mb", 200, "MB"),
    ("first tap after a start", "tap_after_start_ms", 150, "ms"),
    ("first tap ever", "tap_first_ever_ms", 150, "ms"),
]


def memory(pid: int) -> dict:
    """Resident memory (MB) split by what is mapped: the graphics driver's
    libraries and shared buffers, other files, and the process's own."""
    out = {"graphics": 0.0, "other_files": 0.0, "private": 0.0}
    kind = "private"
    with contextlib.suppress(OSError):
        for line in Path(f"/proc/{pid}/smaps").read_text().splitlines():
            head = line.split()
            if head and "-" in head[0] and not head[0].endswith(":"):
                name = " ".join(head[5:]).lower()
                if any(k in name for k in ("llvm", "gallium", "mesa", "dri", "libvulkan", "memfd", "/dev/shm", "zink")):
                    kind = "graphics"
                else:
                    kind = "other_files" if name.startswith("/") else "private"
            elif line.startswith("Rss:"):
                out[kind] += int(head[1]) / 1024
    return {k: round(v, 1) for k, v in out.items()}


def tap(app: App) -> float | None:
    """Push to talk tapped: ms until the popover's first frame; closed again."""
    app.drain()
    app.send("tap")
    up = app.wait(ev_is("tap-up"), 5)
    frame = app.wait(ev_is("popover-frame"), 5)
    time.sleep(0.4)
    app.send("tap")
    app.wait(ev_is("popover-hidden"), 5)
    time.sleep(0.4)
    return frame["t_ms"] - up["t_ms"] if frame and up else None


def system_run(args, run: int, kind: str, scratch: Path) -> dict:
    """One app start: ready time, idle cost, taps, frames, memory."""
    home = Path(tempfile.mkdtemp(prefix=f"sys-{kind}-{run}-", dir=scratch))
    comp = Compositor(kind, home)
    try:
        # The demo task streams slowly here, so busy tasks last a few seconds.
        brain = Brain(args.python, APP_PORT, home, extra_env={"FREEFALL_FAKE_CHUNK_MS": "250"})
    except BaseException:
        comp.close()
        raise
    out: dict = {"kind": "system", "platform": kind, "run": run, "at": now_utc(), "load_before": os.getloadavg()[0]}
    app = None
    try:
        # The first start of a new home: its first tap also compiles the
        # shaders, which the drivers' and Qt's caches keep for later starts.
        app = App(args.app, home, comp, settings=DEMO_SETTINGS)
        if app.wait(ev_is("connected", aid=0), 30):
            time.sleep(2)
            out["tap_first_ever_ms"] = tap(app)
        app.close()
        app = App(args.app, home, comp, settings=DEMO_SETTINGS)
        loaded = app.wait(ev_is("ui-loaded"), 30)
        ready = app.wait(ev_is("connected", aid=0), 30)
        out["ui_loaded_ms"] = loaded and (loaded["_at"] - app.t0) * 1000
        out["ready_ms"] = ready and (ready["_at"] - app.t0) * 1000
        if not ready:
            out["error"] = "the first assistant never connected"
            return out
        # Three connected assistants with no task, the popover closed: two
        # extras ran an instant request and stay open (a pointer resting on
        # their cards pauses their automatic close).
        for words in ("meanwhile what is 2 plus 2", "meanwhile what is 3 plus 3"):
            app.send(f"say {words}")
        for aid in (1, 2):
            app.wait(ev_is("finished", aid=aid), 30)
            app.send(f"hover {aid} 1")
        # What the last task said and its drop fade within 9 s (SayBubble,
        # Drop): that is the end of a task, not idling.
        time.sleep(SETTLE_S)
        c0 = app.counters()
        a0, b0 = (cpu_ticks(app.pid), threads(app.pid)), (cpu_ticks(brain.pid), threads(brain.pid))
        t0 = time.monotonic()
        time.sleep(args.idle_s)
        t1 = time.monotonic()
        a1, b1 = (cpu_ticks(app.pid), threads(app.pid)), (cpu_ticks(brain.pid), threads(brain.pid))
        c1 = app.counters()
        wa, wb = window(t0, a0[0], a0[1], t1, a1[0], a1[1]), window(t0, b0[0], b0[1], t1, b1[0], b1[1])
        out.update(
            idle_s=round(wa.seconds, 1),
            app_cpu_pct=wa.cpu_pct,
            app_wakeups_per_s=wa.wakeups_per_s,
            app_wakeups_by_thread=wa.by_thread,
            brain_cpu_pct=wb.cpu_pct,
            brain_wakeups_per_s=wb.wakeups_per_s,
            brain_wakeups_by_thread=wb.by_thread,
            idle_grabs=c1.get("grabs", 0) - c0.get("grabs", 0),
            idle_capture_opens=c1.get("capture_opens", 0) - c0.get("capture_opens", 0),
            app_rss_idle_mb=rss_mb(app.pid),
            app_memory_idle=memory(app.pid),
            brain_rss_idle_mb=rss_mb(brain.pid),
        )
        # Push to talk tapped: the popover's first frame on screen.
        taps = [tap(app) for _ in range(args.taps)]
        out["tap_after_start_ms"], out["tap_to_frame_ms"] = taps[0], taps[1:]
        # One task running: the frames captured for it.
        app.drain()
        before = app.counters()
        app.send("say show me a dry run")
        start = app.wait(lambda e: e["ev"] == "task" and e["task"]["state"] == "active", 20)
        done = start and app.wait(ev_is("finished", aid=start["aid"]), 60)
        after = app.counters()
        if start and done:
            secs = (done["t_ms"] - start["t_ms"]) / 1000
            out["one_task_s"] = secs
            out["one_task_frames"] = after.get("grabs", 0) - before.get("grabs", 0)
            out["one_task_fps"] = out["one_task_frames"] / secs if secs > 0 else None
        # Three assistants busy at once: the most memory used. The extras
        # close first (an extra under the pointer is not reused).
        for aid in (1, 2):
            app.send(f"hover {aid} 0")
        time.sleep(7)
        app.drain()
        for words in ("show me a dry run", "meanwhile show me a dry run two", "meanwhile show me a dry run three"):
            app.send(f"say {words}")
        peak_app, peak_brain, ended = 0.0, 0.0, set()
        end = time.monotonic() + 60
        while len(ended) < 3 and time.monotonic() < end:
            now = rss_mb(app.pid) or 0
            if now > peak_app:
                peak_app, out["app_memory_busy"] = now, memory(app.pid)
            peak_brain = max(peak_brain, rss_mb(brain.pid) or 0)
            ev = app.wait(lambda e: e["ev"] == "finished", 0.2)
            if ev:
                ended.add(ev["aid"])
        out.update(app_rss_busy_mb=peak_app, brain_rss_busy_mb=peak_brain, busy_finished=len(ended))
        out["app_threads"] = len(threads(app.pid))
        return out
    finally:
        if app:
            app.close()
        brain.close()
        comp.close()


# ------------------------------------------------------------------ the request set, typed and spoken


def run_request(app: App, brain_hear, req: dict, modality: str, aid=0, hold=None) -> dict:
    """One request through the app; its task's last report."""
    app.drain()
    row = {"id": req["id"], "text": req["text"], "modality": modality, "expect": req["expect"]}
    if modality == "voice":
        words = spoken_words(req)
        row["heard"] = words
        brain_hear(words)
        hold = hold or max(0.6, len(words.split()) / 3 + 0.5)  # the fake recognizer: three words a second
        app.send("hold")
        app.wait(ev_is("hold-down"), 5)
        time.sleep(hold)
        app.send("release")
        began = app.wait(ev_is("hold-up"), 5)
        row["hold_s"] = round(hold, 2)
    else:
        app.send(f"say {req['text']}")
        began = app.wait(ev_is("say"), 5)
    tasks, transcript, refusal, finished = [], None, None, None
    end = time.monotonic() + 45
    while time.monotonic() < end and finished is None:
        ev = app.wait(lambda e: e["ev"] in ("task", "transcript", "refusal", "finished"), end - time.monotonic())
        if ev is None:
            break
        if ev["ev"] == "task" and ev["aid"] == aid:
            # The brain repeats earlier tasks' reports: only a new task is this request's.
            if ev["task"]["task_id"] > app.last_task:
                tasks.append(ev)
        elif ev["ev"] == "transcript":
            transcript = ev
        elif ev["ev"] == "refusal":
            refusal = ev
            if not tasks:
                break
        elif ev["ev"] == "finished" and ev["aid"] == aid:
            finished = ev
    app.last_task = max([app.last_task, *(t["task"]["task_id"] for t in tasks)])
    last = next((t["task"] for t in reversed(tasks) if t["task"].get("usage")), tasks[-1]["task"] if tasks else None)
    usage = (last or {}).get("usage") or {}
    row.update(
        state=(last or {}).get("state"),
        title=(last or {}).get("title"),
        verdict=(last or {}).get("verdict"),
        usage=usage,
        transcript_usage=(transcript or {}).get("usage"),
        refusal=(refusal or {}).get("text"),
        failed=None if finished is None else finished.get("failed"),
        wall_ms=(finished["t_ms"] - began["t_ms"]) if finished and began else None,
    )
    declined = req["expect"] == "declined" and finished is not None and not usage
    row["route"] = (
        "declined" if declined else instant_route(usage) if usage.get("instant") else "model" if usage else "none"
    )
    row["meets_expectation"] = meets(row)
    ended_well = bool(finished) and (not row["failed"] or row["expect"] == "declined")
    row["success"] = ended_well and row["meets_expectation"]
    return row


def instant_route(usage: dict) -> str:
    """An instant command makes no planner call, but its press, typing or
    `open` still goes through the safety check, which is a model call."""
    return "check only" if any(n for k, n in calls_by_kind(usage).items() if k != "stt") else "no model"


def calls_by_kind(usage: dict) -> dict:
    return {k: v.get("calls", 0) for k, v in (usage.get("by_kind") or {}).items()}


def meets(row: dict) -> bool:
    """The calls a request made match what it declares."""
    usage = row["usage"]
    if row["expect"] == "declined":
        heard = (row.get("transcript_usage") or {}).get("calls", 0)
        return not usage and row["failed"] is True and heard == (1 if row["modality"] == "voice" else 0)
    if not usage:
        return False
    calls = calls_by_kind(usage)
    if row["modality"] == "voice" and (calls.get("stt") != 1 or usage.get("modality") != "voice"):
        return False
    if row["modality"] == "text" and (calls.get("stt") or usage.get("modality") == "voice"):
        return False
    model = {k: n for k, n in calls.items() if k != "stt"}
    if row["expect"] == "none":
        return bool(usage.get("instant")) and sum(model.values()) == 0
    if row["expect"] == "check":  # none with the offline check, else the one safety call
        return bool(usage.get("instant")) and set(k for k, n in model.items() if n) <= {"decider"}
    return model.get("planner", 0) >= 1


def request_runs(args, scratch: Path, path: dict, runs: int, record: bool, stub_rows=None) -> tuple[list, list]:
    """The set, typed then spoken, `runs` times, each on a fresh app and brain."""
    rows, streams = [], []
    for run in range(1, runs + 1):
        home = Path(tempfile.mkdtemp(prefix=f"req-{path['id']}-{run}-", dir=scratch))
        comp = Compositor(args.platform, home)
        stub = Stub(stub_rows) if stub_rows is not None else None
        brain = model = rec = app = None
        try:
            if stub is None:
                env = dict(path.get("env") or {})
                if path.get("script"):
                    model = StubModel(path["script"])
                    env["FREEFALL_OPENAI_COMPATIBLE_BASE_URL"] = model.url
                brain = Brain(args.python, BRAIN_PORT, home, provider=path["provider"], extra_env=env)
            rec = Recorder(APP_PORT, upstream=BRAIN_PORT, stub=stub)
            app = App(args.app, home, comp, settings=DEMO_SETTINGS)
            if not app.wait(ev_is("connected", aid=0), 30):
                rows.append({"path": path["id"], "run": run, "error": "never connected"})
                continue

            def hear(words, brain=brain, stub=stub):
                if brain:
                    brain.hear(words)
                if stub:
                    stub.expect = words

            if path.get("private"):
                app.send("private 1")
                time.sleep(1)  # the assistant reopens, bound to the fake app
            for setup in SETUP:
                run_request(app, hear, {"id": "setup", "text": setup, "expect": "none"}, "text")
            for modality in ("text", "voice"):
                for req in REQUESTS:
                    seen = len(model.calls) if model else 0
                    row = run_request(app, hear, req, modality)
                    if model:
                        row["sent"] = model.calls[seen:]
                    row.update(path=path["id"], run=run, replay=stub is not None)
                    rows.append(row)
        finally:
            if app:
                app.close()
            if rec:
                rec.close()
            if brain:
                brain.close()
            if model:
                model.close()
            comp.close()
        if record:
            streams.extend(dict(r, run=run) for r in rec.rows)
    return rows, streams


# ------------------------------------------------------------------ ScreenSpot-v2

SCREENSPOT_REPO = "OS-Copilot/ScreenSpot-v2"
SCREENSPOT_REV = "5efbb1f1b5463a575f2eb7bc30fe29e49c15f93c"
SCREENSPOT_ZIP_BYTES = 1331012233


class RangeFile(io.RawIOBase):
    """A remote file read with HTTP range requests (zipfile seeks and reads
    only the central directory and the members it is asked for)."""

    def __init__(self, url: str, size: int):
        import httpx

        self.client = httpx.Client(follow_redirects=True, timeout=60)
        self.url, self.size, self.pos = url, size, 0

    def readable(self):
        return True

    def seekable(self):
        return True

    def tell(self):
        return self.pos

    def seek(self, offset, whence=0):
        self.pos = {0: offset, 1: self.pos + offset, 2: self.size + offset}[whence]
        return self.pos

    def readinto(self, b):
        if self.pos >= self.size:
            return 0
        end = min(self.pos + len(b), self.size) - 1
        r = self.client.get(self.url, headers={"Range": f"bytes={self.pos}-{end}"})
        r.raise_for_status()
        data = r.content
        b[: len(data)] = data
        self.pos += len(data)
        return len(data)


def screenspot_subset(n: int, split: str) -> list[dict]:
    """A documented subset: every k-th item of the split's file in its own
    order (k = items // n), the first n of those."""
    import httpx

    base = f"https://huggingface.co/datasets/{SCREENSPOT_REPO}/resolve/{SCREENSPOT_REV}"
    items = httpx.get(f"{base}/screenspot_{split}_v2.json", follow_redirects=True, timeout=60).json()
    step = max(1, len(items) // n)
    return items[::step][:n], len(items), step


def screenspot(args) -> int:
    """Click accuracy of a pointer lane on a ScreenSpot-v2 subset: a hit is a
    click inside the target's box. Frames go to the pointer as the brain
    sends them: JPEG, long edge at most 1280 px (boxes scaled to match)."""
    import zipfile

    from PIL import Image

    sys.path.insert(0, str(ROOT / "src"))
    from freefall.config import load_config
    from freefall.point import get_pointer
    from freefall.types import Frame

    items, total, step = screenspot_subset(args.n, args.split)
    base = f"https://huggingface.co/datasets/{SCREENSPOT_REPO}/resolve/{SCREENSPOT_REV}"
    archive = zipfile.ZipFile(RangeFile(f"{base}/screenspotv2_image.zip", SCREENSPOT_ZIP_BYTES))
    names = {Path(n).name: n for n in archive.namelist()}
    cfg = load_config(None, {})
    pointer = None if args.pointer == "centre" else get_pointer(args.pointer, cfg)
    rows = []
    for item in items:
        png = archive.read(names[item["img_filename"]])
        img = Image.open(io.BytesIO(png)).convert("RGB")
        scale = min(1.0, 1280 / max(img.size))
        if scale < 1:
            img = img.resize((round(img.width * scale), round(img.height * scale)))
        buf = io.BytesIO()
        img.save(buf, "JPEG", quality=80)
        x, y, w, h = (v * scale for v in item["bbox"])
        row = {
            "img": item["img_filename"],
            "instruction": item["instruction"],
            "type": item["data_type"],
            "source": item["data_source"],
            "box": [x, y, w, h],
            "frame": [img.width, img.height],
        }
        t0 = time.perf_counter()
        if pointer is None:
            px, py, status = img.width // 2, img.height // 2, "done"
        else:
            frame = Frame(buf.getvalue(), img.width, img.height, 0.0, 1)

            class Ring:
                def __init__(self, frame):
                    self.frame = frame

                def newest(self):
                    return self.frame

            lines: list[str] = []

            async def dispatch(line, lines=lines):
                lines.append(line)
                return True

            result = asyncio.run(
                pointer.point(
                    "Click " + item["instruction"], frames=Ring(frame), dispatch=dispatch, stop_after_press=True
                )
            )
            status = result.status
            px = py = None
            for line in lines:
                parts = line.split()
                if len(parts) >= 3 and parts[0] in ("click", "move"):
                    px, py = float(parts[1]), float(parts[2])
        row["ms"] = (time.perf_counter() - t0) * 1000
        row["status"] = status
        row["point"] = None if px is None else [px, py]
        row["hit"] = px is not None and x <= px <= x + w and y <= py <= y + h
        if px is not None:
            dx = max(x - px, 0, px - (x + w))
            dy = max(y - py, 0, py - (y + h))
            row["miss_px"] = round(math.hypot(dx, dy), 1)
        rows.append(row)
        print(json.dumps(row), flush=True)
    hits = sum(r["hit"] for r in rows)
    ms = sorted(r["ms"] for r in rows)
    summary = {
        "pointer": args.pointer,
        "split": args.split,
        "items": len(rows),
        "of": total,
        "every": step,
        "hits": hits,
        "hit_rate": hits / len(rows) if rows else None,
        "p50_ms": ms[len(ms) // 2] if ms else None,
        "p95_ms": ms[min(len(ms) - 1, int(len(ms) * 0.95))] if ms else None,
        "dataset": f"{SCREENSPOT_REPO}@{SCREENSPOT_REV[:7]} (Apache-2.0)",
        "commit": machine()["commit"],
        "date": now_utc(),
    }
    print(json.dumps({"summary": summary}), flush=True)
    if args.out:
        Path(args.out).write_text("\n".join(json.dumps(r) for r in rows + [{"summary": summary}]) + "\n")
    return 0


# ------------------------------------------------------------------ the report


def kinds_text(rows) -> str:
    calls: dict[str, list[int]] = {}
    for r in rows:
        by = calls_by_kind(r.get("usage") or {})
        for k in set(by) | set(calls):
            calls.setdefault(k, []).append(by.get(k, 0))
    if not calls:
        return "none"
    return ", ".join(f"{k} {fmt(median(v), '', 1)}" for k, v in sorted(calls.items()))


def coverage(rows, has) -> tuple[int, str]:
    """How many requests reported a number, and what the average must say: a
    request that reported nothing is unknown, not zero, and one with an
    uncounted call (`partial`) makes the average a lower bound."""
    got = [u for r in rows if has(u := r.get("usage") or {})]
    notes = []
    if len(got) < len(rows):
        notes.append(f"{len(got)} of {len(rows)} requests reported it")
    if short := sum(bool(u.get("partial")) for u in got):
        notes.append(f"at least: {short} had a call that reported no usage")
    return len(got), f" ({'; '.join(notes)})" if notes else ""


def tokens_text(rows) -> str:
    sums: dict[str, int] = {}
    reported = False
    for r in rows:
        for k, v in ((r.get("usage") or {}).get("by_kind") or {}).items():
            for f in ("input_tokens", "output_tokens"):
                if v.get(f) is not None:
                    reported = True
                    sums[f"{k} {f.split('_')[0]}"] = sums.get(f"{k} {f.split('_')[0]}", 0) + v[f]
    if not reported:
        return "not reported"
    n, note = coverage(
        rows, lambda u: any(v.get("input_tokens") is not None for v in (u.get("by_kind") or {}).values())
    )
    return ", ".join(f"{k} {v / n:.0f}" for k, v in sorted(sums.items())) + note


def images_text(rows) -> str:
    imgs = [(r.get("usage") or {}).get("images", 0) or 0 for r in rows]
    px = [(r.get("usage") or {}).get("image_px") for r in rows]
    known = [p for p in px if p]
    text = f"{median(imgs):g} per request"
    if known:
        text += f" ({median(known) / 1e6:.2f} MP)"
    return text


def cost_text(rows) -> str:
    costs = [(r.get("usage") or {}).get("cost_usd") for r in rows]
    costs = [c for c in costs if c is not None]
    if not costs:
        return "not reported"
    n, note = coverage(rows, lambda u: u.get("cost_usd") is not None)
    return f"${sum(costs) / n:.4f} per request{note}"


def audio_text(rows) -> str:
    secs = [((r.get("usage") or {}).get("by_kind") or {}).get("stt", {}).get("audio_s") for r in rows]
    secs = [s for s in secs if s is not None]
    return f"{median(secs):.1f} s" if secs else "-"


def misses(w, rows) -> None:
    """Every request that did not succeed, with what the brain said."""
    found: dict[tuple, int] = {}
    for r in rows:
        if not r["success"]:
            why = (r.get("verdict") or {}).get("reason") or r.get("refusal") or f"ended {r.get('state') or 'nowhere'}"
            if not r["meets_expectation"]:
                why += "; its calls were not the declared ones"
            key = (r["path"], r["text"], "spoken" if r["modality"] == "voice" else "typed", why)
            found[key] = found.get(key, 0) + 1
    if not found:
        w("Every request succeeded.")
    else:
        w("Requests that did not succeed:")
        w("")
        for (path, text, how, why), n in found.items():
            w(f"- {path} runs, `{text}` {how}, {n} times: {why}.")
        if any(p == "pointer" for p, *_ in found):
            w("")
            w(
                "The pointer runs are in Private mode (the pointer lane needs a chosen app), where opening another app is "
                "refused on purpose; it still counts as a miss here."
            )
    w("")


def savings(w, rows) -> None:
    """What not calling a model saves, from the rows (first path only)."""
    first = [r for r in rows if r["path"] == PATHS[0]["id"]]
    w("### What the no-model route saves")
    w("")
    for modality, name in (("text", "Typed"), ("voice", "Spoken")):
        sel = [r for r in first if r["modality"] == modality]
        free = [r for r in sel if r["route"] == "no model"]
        checked = [r for r in sel if r["route"] == "check only"]
        paid = [r for r in sel if r["route"] == "model"]
        if not free or not paid:
            continue
        calls = median([sum(n for k, n in calls_by_kind(r["usage"]).items() if k != "stt") for r in paid])
        shots = median([r["usage"].get("images") or 0 for r in paid])
        w(
            f"- {name}: {len(free)} of {len(sel)} requests ran with no planner, safety or pointer call and sent no "
            f"screenshot, and {len(checked)} more (a press, typing, opening an app) with the safety check alone, one call "
            f"with one screenshot; the requests that went to the planner made {calls:g} calls with {shots:g} screenshots "
            "(median)."
            + (" Each spoken request costs one speech-to-text call either way." if modality == "voice" else "")
        )
    w("")
    w(
        "The planner's number of calls comes from scripted stand-ins: the paths run different scripts, so do not compare "
        "3 calls on one path with 4 on another, and stand-ins answer at once, so their wall time is the app's and the "
        "brain's own, not a model's."
    )
    w("")
    w("The share depends on the set, which was chosen to cover both routes; it is not a forecast of anyone's day.")
    w("")


def prompts(w, rows) -> None:
    """What the brain sent the stub server, per call."""
    calls: dict[tuple, list[dict]] = {}
    for r in rows:
        for c in r.get("sent") or []:
            calls.setdefault((r["path"], r["modality"], c["kind"]), []).append(c)
    if not calls:
        return
    w("### What one model call carries")
    w("")
    w(
        "Counted by the stub server from the requests the brain really sent. Characters are not tokens (the ratio is "
        "the model's), and the screenshot is the fixture frame, so its bytes are not a real screen's."
    )
    w("")
    w("| Path | Modality | Call | Calls | Prompt characters | Screenshots | Screenshot size |")
    w("|---|---|---|---:|---|---:|---|")
    for (path, modality, kind), cs in calls.items():
        w(
            f"| {path} | {'spoken' if modality == 'voice' else 'typed'} | {kind} | {len(cs)} | "
            f"{spread([c['prompt_chars'] for c in cs], '', 0)} | {median([c['images'] for c in cs]):g} | "
            f"{median([c['image_bytes'] for c in cs]) / 1000:.0f} kB |"
        )
    w("")


def memory_note(w, system) -> None:
    for p in sorted({s["platform"] for s in system}):
        split = [s["app_memory_busy"] for s in system if s["platform"] == p and s.get("app_memory_busy")]
        if split:
            parts = {k: median([m[k] for m in split]) for k in split[0]}
            w(
                f"- App memory at its peak ({p}): {parts['private']:.0f} MB its own, {parts['graphics']:.0f} MB graphics "
                f"driver and window buffers, {parts['other_files']:.0f} MB other mapped files (Qt, fonts)."
            )


def replay_key(row: dict) -> tuple:
    """What a replay must report the same as the recording."""
    usage = row.get("usage") or {}
    return (
        calls_by_kind(usage),
        usage.get("images"),
        usage.get("instant"),
        usage.get("modality"),
        (row.get("verdict") or {}).get("kind"),
        row.get("state"),
    )


def report(args, info, system, req_rows, replay_rows, notes) -> str:
    stand_in = not args.real
    L = []
    w = L.append
    title = "BENCH-real" if args.real else "BENCH"
    w(f"# {title}: the tray app measured")
    w("")
    w(
        f"Measured {info['date']} on {info['cpu']} ({info['cores']} cores, {info['memory']}), {info['os']}, "
        f"Qt {info['qt'] or 'unknown'}, Python {info['python']}, commit {info['commit']}. "
        f"App binary: `{shown(args.app)}` ({args.build} build). Generated by `clients/tray/scripts/bench.py`; "
        f"every run's rows are in `{Path(args.raw).name}` next to this file."
    )
    w("")
    if stand_in:
        w(
            "**Stand-in models.** These numbers come from the sandbox with the brain's stand-in models: the "
            "planner is `fake:demo` (one scripted reply), safety checks are the fake decider and speech to text "
            "is fake (its words come from a file). Model calls and screenshots are counted exactly by the brain; "
            "tokens and cost are **not reported** by stand-ins, so this report states none. Real providers: "
            "`bench.py --real` on the owner's machine (BENCH-real.md). The desktop is core's fake one (a fixture "
            "frame, no input reaches any app), in Dry run."
        )
    else:
        w(
            "**Real providers**, from the owner's Settings and keys (keys never passed through the benchmark). "
            "The desktop is core's fake one (a fixture frame, no input reaches any app), in Dry run."
        )
    w("")
    for n in notes:
        w(f"- {n}")
    if notes:
        w("")
    if system:
        w("## Efficiency budgets")
        w("")
        w(
            "Median of the runs (min to max, n samples); every sample is in the raw rows. A run whose step timed out has no sample for it."
        )
        w("")
        w("| Measure | Budget | " + " | ".join(sorted({s["platform"] for s in system})) + " |")
        plats = sorted({s["platform"] for s in system})
        w("|---|---|" + "---|" * len(plats))

        def line(label, budget, key, unit="", digits=1, flat=False):
            cells = []
            for p in plats:
                vals = []
                for s in system:
                    if s["platform"] != p:
                        continue
                    v = s.get(key)
                    vals.extend(v if flat and isinstance(v, list) else [v])
                cells.append(spread(vals, unit, digits))
            w(f"| {label} | {budget} | " + " | ".join(cells) + " |")

        line("Start to first assistant connected", "-", "ready_ms", " ms", 0)
        line("Start to UI loaded", "-", "ui_loaded_ms", " ms", 0)
        line("Idle CPU, app (popover closed, 3 idle assistants)", "under 1%", "app_cpu_pct", " %", 2)
        line("Idle wakeups per second, app", "-", "app_wakeups_per_s", "", 2)
        line("Idle CPU, brain", "-", "brain_cpu_pct", " %", 2)
        line("Idle wakeups per second, brain", "-", "brain_wakeups_per_s", "", 2)
        line("Screen grabs while idle", "0", "idle_grabs", "", 0)
        line("Capture (portal) opens while idle", "0", "idle_capture_opens", "", 0)
        line("Resident memory idle, app", "-", "app_rss_idle_mb", " MB", 0)
        line("Resident memory idle, brain", "-", "brain_rss_idle_mb", " MB", 0)
        line("Resident memory, 3 assistants busy, app", "under 200 MB", "app_rss_busy_mb", " MB", 0)
        line("Resident memory, 3 assistants busy, brain", "-", "brain_rss_busy_mb", " MB", 0)
        line("Push to talk tap to popover's first frame", "under 150 ms", "tap_to_frame_ms", " ms", 1, flat=True)
        line("The same, first tap after a start", "under 150 ms", "tap_after_start_ms", " ms", 1)
        line("The same, first tap ever (no shader cache yet)", "under 150 ms", "tap_first_ever_ms", " ms", 1)
        line("Frames captured per second, one task running", "-", "one_task_fps", "", 2)
        w("")
        for p in plats:
            woke = {}
            for s in system:
                if s["platform"] == p:
                    for name, n in (s.get("app_wakeups_by_thread") or {}).items():
                        woke[name] = woke.get(name, 0) + n
            idle = sum(s.get("idle_s") or 0 for s in system if s["platform"] == p)
            if idle:
                top = ", ".join(f"{k} {v / idle:.2f}/s" for k, v in sorted(woke.items(), key=lambda kv: -kv[1])[:6])
                w(f"- Idle wakeups of the app by thread ({p}, all runs): {top or 'none'}.")
        if any("blocking-1" in (s.get("app_wakeups_by_thread") or {}) for s in system):
            w(
                "- `blocking-1` is not the app's own timer: it is the worker thread of the `blocking` crate under the "
                "D-Bus library, which wakes every 500 ms while it waits for work."
            )
        memory_note(w, system)
        over = [
            f"{label} ({p}: {median(vals):.0f} {unit}, budget {limit})"
            for label, key, limit, unit in BUDGETS
            for p in plats
            for vals in [[s[key] for s in system if s["platform"] == p and s.get(key) is not None]]
            if vals and median(vals) >= limit
        ]
        w(f"- **Over budget here:** {'; '.join(over) or 'nothing'}." + (" Why is below." if over else ""))
        load = [s["load_before"] for s in system]
        w(
            f"- Load average (1 min) before each run: median {median(load):.1f}, {min(load):.1f} to {max(load):.1f} on "
            f"{info['cores']} cores. It includes the runs before it and anything else on the machine; high load makes "
            "the times longer, not the memory or the counts."
        )
        w(
            f"- Idle is measured from {SETTLE_S} s after the last task: the spoken text's bubble and the drop fade first. "
            "The tap is timed inside the app, from the key's release reaching it to the frame handed to the compositor; "
            "the desktop's own key delivery is not in it. Frames per second are the captures made for the task."
        )
        if any(s["platform"] == "sway" for s in system):
            w(
                "- sway runs here have no graphics card: Mesa draws in software (llvmpipe), so the driver's compiler and "
                "its buffers count as the app's memory. `sway-no-gl` is the same app and compositor with Qt drawing "
                "without OpenGL, so the difference between the two columns is the driver plus Qt's own GPU drawing (its shaders "
                "and textures), not the driver alone. A desktop with a graphics card uses another driver, and only a run "
                "there can tell its share. The first tap ever also "
                "compiles every shader on the processor here; Qt and Mesa keep the result on disk, so later starts "
                "do not repeat it."
            )
        w("")
    if req_rows:
        rows = [r for r in req_rows if "error" not in r and not r.get("replay")]
        w("## Token savings and usage, typed and spoken")
        w("")
        w(
            f"{len(REQUESTS)} requests, run once typed and once spoken per run ({args.runs} runs). "
            "Each request declares what it may cost (no model, the safety check alone, or the planner); spoken requests go through the "
            "app's push to talk ("
            + (
                "stand-in microphone and speech to text"
                if stand_in
                else "recorded or synthetic speech, your speech to text"
            )
            + "), carry their transcript, and must count "
            "exactly one speech-to-text call. Per request: median model calls by kind, tokens by kind, "
            "screenshots, cost, wall time (typed: request sent to task over; spoken: key let go to task over), "
            "and success (the task ended without failing and its calls matched what it declares). Six requests are "
            "from Airglide's comparison of ten spoken ones; the other four are not published, so the results cannot be "
            "set against its totals."
        )
        w("")
        w(
            "| Path | Modality | Requests | Model calls by kind | Tokens by kind | Screenshots | Cost | Audio | Wall time | Success |"
        )
        w("|---|---|---:|---|---|---|---|---|---|---|")
        for path in PATHS:
            prow = [r for r in rows if r["path"] == path["id"]]
            if not prow:
                continue
            for route in ("no model", "check only", "model"):
                for modality in ("text", "voice"):
                    sel = [r for r in prow if r["modality"] == modality and r["route"] == route]
                    if not sel:
                        continue
                    ok = sum(r["success"] for r in sel)
                    label = {
                        "no model": f"instant or workflow, no model ({path['id']} runs)",
                        "check only": f"instant, safety check only ({path['id']} runs)",
                    }.get(route, path["label"])
                    w(
                        f"| {label} | {'spoken' if modality == 'voice' else 'typed'} | {len(sel)} | {kinds_text(sel)} | "
                        f"{tokens_text(sel)} | {images_text(sel)} | {cost_text(sel)} | {audio_text(sel)} | "
                        f"{spread([r['wall_ms'] for r in sel], ' ms', 0)} | {ok} of {len(sel)} |"
                    )
            declined = [r for r in prow if r["route"] == "declined"]
            if declined:
                ok = sum(r["success"] for r in declined)
                w(
                    f"| declined, no task started ({path['id']} runs) | typed and spoken | {len(declined)} | no model "
                    f"(spoken: stt 1) | not reported | 0 per request | not reported | | "
                    f"{spread([r['wall_ms'] for r in declined], ' ms', 0)} | {ok} of {len(declined)} |"
                )
            unrouted = [r for r in prow if r["route"] == "none"]
            if unrouted:
                w(f"| {path['label']}: no task | | {len(unrouted)} | | | | | | | 0 of {len(unrouted)} |")
        for path in NOT_RUN:
            w(f"| {path['label']} | typed and spoken | not run | {path['why']} | | | | | | |")
        w("")
        misses(w, rows)
        savings(w, rows)
        prompts(w, rows)
        w(f"### Per request ({PATHS[0]['label']}, all runs)")
        w("")
        w(
            "| Request | Declared | Typed: route, calls, verdict | Spoken (as heard): route, calls, verdict | Typed ms | Spoken ms | Met (typed, spoken) |"
        )
        w("|---|---|---|---|---:|---:|---|")
        for req in REQUESTS:
            own = [r for r in rows if r["id"] == req["id"] and r["path"] == PATHS[0]["id"]]
            t = [r for r in own if r["modality"] == "text"]
            v = [r for r in own if r["modality"] == "voice"]

            def cell(rs):
                if not rs:
                    return "n/a"
                r = rs[0]
                verdict = r.get("verdict") or {}
                vt = f"{verdict.get('kind', '')}/{verdict.get('basis', '')}" if verdict else "no verdict"
                calls = calls_by_kind(r.get("usage") or {})
                ct = ", ".join(f"{k} {n}" for k, n in sorted(calls.items())) or "0 calls"
                return f"{r['route']}; {ct}; {vt}"

            heard = f' ("{v[0]["heard"]}")' if v and v[0].get("heard") else ""
            src = " [Airglide]" if req.get("from") == AIRGLIDE else ""
            w(
                f"| `{req['text']}`{src} | {req['expect']} | {cell(t)} | {cell(v)}{heard} | "
                f"{fmt(median([r['wall_ms'] for r in t]), '', 0)} | {fmt(median([r['wall_ms'] for r in v]), '', 0)} | "
                f"{sum(r['meets_expectation'] for r in t)}/{len(t)}, {sum(r['meets_expectation'] for r in v)}/{len(v)} |"
            )
        w("")
        notes_req = [r for r in REQUESTS if r.get("note")]
        for req in notes_req:
            w(f"- `{req['text']}`: {req['note']}.")
        w("")
    if replay_rows:
        w("## Replay of recorded brain streams")
        w("")
        rec = {
            (r["id"], r["modality"]): r
            for r in req_rows
            if r["path"] == PATHS[0]["id"] and r.get("run") == 1 and not r.get("replay") and "error" not in r
        }
        same = 0
        diffs = []
        for r in replay_rows:
            o = rec.get((r["id"], r["modality"]))
            if not o:
                continue
            if replay_key(o) == replay_key(r):
                same += 1
            else:
                diffs.append(f"{r['id']} {r['modality']}")
        w(
            f"The streams the brain sent in run 1 were recorded, then played back by a stub brain (no model, no "
            f"brain code) to a fresh app with the same requests: {same} of {len(replay_rows)} requests reported the same "
            f"calls by kind, screenshots, route, modality, verdict and end state."
            + (f" Different: {', '.join(diffs)}." if diffs else "")
        )
        w("")
    screenspot_section(w, getattr(args, "screenspot_rows", None))
    w("## How to rerun")
    w("")
    w(
        "With stand-in models, from the repository root, on an otherwise idle machine. One command makes the release "
        "build, measures it and rewrites this file and its raw rows (`FREEFALL_PYTHON` names the brain's Python when "
        "it is not `.venv/bin/python`; `BENCH_ARGS` adds options):"
    )
    w("")
    w("```")
    w("make bench-tray")
    w("```")
    w("")
    w(
        "It needs `sway` for the headless Wayland runs (`--platforms offscreen` skips it), takes about 35 minutes "
        "with the defaults (`--runs 5 --idle-s 60`), and leaves nothing behind but the report and its raw rows. "
        "`--skip system,requests,replay` leaves parts out; `--app` names another build."
    )
    w("")
    w("### On your machine, with your providers (`--real`)")
    w("")
    w("1. Quit Falling Fast (the benchmark needs port 8765 for its own app and brain).")
    w(
        "2. Pick the path to measure in Settings (provider, and the pointer: Off, a Dexter server, or the local "
        "pointer), and save the provider's key there as usual. The benchmark reads your Settings as they are."
    )
    w("3. From the repository root: `.venv/bin/python clients/tray/scripts/bench.py --real --runs 3`.")
    w("")
    w(
        "The app starts the brain itself, with the keys from the OS keyring in the brain's environment only: the "
        "benchmark never reads, receives or prints a key. It runs the request set typed, then spoken "
        "with real audio through your speech-to-text provider (your own recordings with `--speech FOLDER`, one "
        "16-bit `<request id>.wav` each, else `espeak-ng` when installed; without either the spoken half is left "
        "out), on the fake desktop in Dry run (nothing reaches "
        "your apps), offscreen (no window on your screen), and writes `BENCH-real.md` and `BENCH-real-raw.jsonl`. "
        "The raw rows hold the brain streams of each run (window titles and control labels of the fake desktop "
        "only, and the planner's replies); no request headers, no keys. Change the pointer in Settings and run it "
        "again to measure the next path. Real calls cost money: one run is at least "
        f"{2 * sum(r['expect'] == 'model' for r in REQUESTS)} planner requests, their safety checks and "
        f"{len(REQUESTS)} transcriptions. Success there still means the task ended and its calls matched, not that "
        "the right thing happened on a real desktop: that is the owner's checklist."
    )
    w("")
    w(
        "Pointer click accuracy, for a pointer you have: "
        "`.venv/bin/python clients/tray/scripts/bench.py screenspot --pointer vlm:ollama:qwen3-vl:2b-instruct "
        "--out screenspot.jsonl` (or `--pointer dexter:ws://127.0.0.1:8770/ws`), then pass `--screenspot "
        "screenspot.jsonl` to a report run."
    )
    w("")
    return "\n".join(L) + "\n"


def screenspot_section(w, rows) -> None:
    w("## Pointer click accuracy (ScreenSpot-v2)")
    w("")
    summaries = [r["summary"] for r in rows or [] if "summary" in r]
    if not summaries:
        w(
            "Not run here: this sandbox has no pointer model (no Dexter server, no local vision model). The harness "
            "is `bench.py screenspot` (see How to rerun)."
        )
        w("")
        return
    w(
        "A hit is a click inside the target's box. Subset: every k-th item of the split in file order, the first "
        "n; frames sent as the brain sends them (JPEG q80, long edge at most 1280 px). Latency is one pointer call."
    )
    w("")
    w("| Pointer | Split | Items | Hits | Hit rate | p50 ms | p95 ms | Dataset | Date | Commit |")
    w("|---|---|---:|---:|---:|---:|---:|---|---|---|")
    for s in summaries:
        rate = f"{s['hit_rate'] * 100:.0f}%" if s.get("hit_rate") is not None else "n/a"
        label = s["pointer"]
        if label == "centre":
            label = "screen centre (harness check, not a pointer)"
        w(
            f"| {label} | {s['split']} (every {s['every']} of {s['of']}) | {s['items']} | {s['hits']} | {rate} | "
            f"{fmt(s.get('p50_ms'), '', 0)} | {fmt(s.get('p95_ms'), '', 0)} | {s['dataset']} | {s['date']} | {s.get('commit', 'not recorded')} |"
        )
    w("")
    w("Dexter-1 and the local one-shot pointer: not run here (no server and no vision model in this sandbox).")
    w("")


PATHS = [
    {"id": "planner", "label": "planner alone (stand-in `fake:demo`)", "provider": "fake:demo"},
    {
        "id": "local",
        "label": "local planner's adapter (stub server, no model)",
        "provider": "openai-compatible:stub",
        "script": 'say "Clicking OK."\nclick 640 360\ndone "clicked OK"\n',
    },
    {
        "id": "pointer",
        "label": "planner plus one-shot pointer (stub server, no model)",
        "provider": "openai-compatible:stub",
        "script": 'say "Clicking OK."\npoint "Click the OK button"\ndone "clicked OK"\n',
        "env": {"FREEFALL_POINTER": "vlm:openai-compatible:stub"},
        "private": True,
    },
]
NOT_RUN = [
    {"label": "planner plus Dexter", "why": "not run here: no Dexter server is reachable from this sandbox"},
    {
        "label": "local planner and local pointer with real models",
        "why": "not run here: no local model server (Ollama, LM Studio) in this sandbox; the stub rows above count "
        "calls and prompt sizes only",
    },
]


# ------------------------------------------------------------------ --real


def brain_proxy(argv: list[str]) -> int:
    """What the app runs as its brain with --real (FREEFALL_BRAIN_CMD): the
    real brain on BRAIN_PORT behind the recorder on the port the app asked
    for. The brain gets this process's environment (the keys the app put
    there) and its stdin (it ends with the app)."""
    rec_path, python, serve = argv[0], argv[1], argv[2:]
    port = APP_PORT
    if "--port" in serve:
        i = serve.index("--port")
        port = int(serve[i + 1])
        serve[i + 1] = str(BRAIN_PORT)
    brain = subprocess.Popen([python, "-I", "-B", "-u", "-m", "freefall.cli", *serve])
    if not wait_port(BRAIN_PORT, 30, brain):
        return brain.wait()
    rec = Recorder(port, upstream=BRAIN_PORT)

    def save(*_):
        Path(rec_path).write_text("\n".join(json.dumps(r) for r in rec.rows) + "\n")

    signal.signal(signal.SIGTERM, lambda *_: (save(), brain.terminate()))
    code = brain.wait()
    save()
    rec.close()
    return code


def speech(req: dict, folder: Path, own: str | None) -> tuple[int, Path] | None:
    """Real audio for a spoken request: `<id>.wav` from the owner's folder
    (--speech), else espeak-ng's voice. The rate and a raw PCM16 mono file."""
    wav = Path(own) / f"{req['id']}.wav" if own else folder / f"{req['id']}.wav"
    if not own and shutil.which("espeak-ng"):
        subprocess.run(["espeak-ng", "-w", str(wav), req["text"]], check=False, timeout=30)
    if not wav.exists():
        return None
    with wave.open(str(wav)) as w:
        if w.getsampwidth() != 2:
            raise SystemExit(f"{wav}: save it as 16-bit PCM")
        rate, channels, data = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())
    if channels > 1:
        data = b"".join(data[i : i + 2] for i in range(0, len(data), 2 * channels))
    raw = folder / f"{req['id']}.pcm"
    raw.write_bytes(data)
    return rate, raw


def pointer_named(settings: str) -> bool:
    """Whether the owner's Settings name something that finds the clicks."""
    import tomllib

    s = tomllib.loads(settings)
    if str(s.get("pointer", "Auto")).lower() == "off":
        return False
    return bool(s.get("dexter_servers") or s.get("local_pointer"))


def real_runs(args, scratch: Path, notes: list) -> tuple[list, list]:
    if port_open(APP_PORT):
        raise SystemExit(f"Port {APP_PORT} is in use: quit Falling Fast (and any brain) first.")
    rows, streams = [], []
    settings = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "freefall" / "tray.toml"
    text = settings.read_text() if settings.exists() else ""
    pointer = pointer_named(text)
    for run in range(1, args.runs + 1):
        home = Path(tempfile.mkdtemp(prefix=f"real-{run}-", dir=scratch))
        rec_file = home / "streams.jsonl"
        here = Path(__file__).resolve()
        cmd = f"{args.python} {here} brain-proxy {rec_file} {args.python}"
        if any(c.isspace() for c in str(here) + str(rec_file) + args.python):
            raise SystemExit("--real needs paths without spaces (FREEFALL_BRAIN_CMD is split on spaces)")
        comp = Compositor(args.platform, home)
        # The owner's Settings; the keyring is the session's own (HOME stays theirs).
        app = App(args.app, home, comp, settings=text, extra_env={"FREEFALL_BRAIN_CMD": cmd, "HOME": str(Path.home())})
        saved = False
        try:
            if not app.wait(ev_is("connected", aid=0), 60):
                why = (home / "app.log").read_text().strip().splitlines()[-1:]
                raise SystemExit("the app never connected to its brain: " + (why[0] if why else "it said nothing"))
            if pointer:  # the pointer lane needs a chosen app
                app.send("private 1")
                time.sleep(1)
            for setup in SETUP:
                run_request(app, lambda _w: None, {"id": "setup", "text": setup, "expect": "none"}, "text")
            saved = True
            for req in REQUESTS:
                row = run_request(app, lambda _w: None, req, "text")
                row.update(path="real", run=run)
                rows.append(row)
            for req in REQUESTS:
                audio = speech(req, home, args.speech)
                if audio is None:
                    print(f"no recording for {req['id']}: not spoken", file=sys.stderr)
                    continue
                app.send(f"mic {audio[0]} {audio[1]}")
                row = run_request(app, lambda _w: None, req, "voice", hold=0.6)
                row.update(path="real", run=run, heard=(row.get("title") or ""))
                rows.append(row)
        finally:
            if saved:  # HOME is the owner's: leave their workflows as they were
                run_request(
                    app,
                    lambda _w: None,
                    {"id": "cleanup", "text": "delete workflow bench-scroll", "expect": "none"},
                    "text",
                )
            app.close()
            comp.close()
        with contextlib.suppress(OSError):
            streams.extend(json.loads(line) for line in rec_file.read_text().splitlines() if line.strip())
    if pointer and not any(calls_by_kind(r["usage"]).get("pointer") for r in rows):
        why = (
            "Your Settings name a pointer, but no request called it: these numbers are the planner alone. Check that its "
            "server answers, then run again."
        )
        notes.append(why)
        print(why, file=sys.stderr)
        args.incomplete = True
    return rows, streams


# ------------------------------------------------------------------ main


def main(argv=None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if argv[:1] == ["brain-proxy"]:
        return brain_proxy(argv[1:])
    if argv[:1] == ["screenspot"]:
        p = argparse.ArgumentParser(prog="bench.py screenspot")
        p.add_argument("--pointer", required=True, help="vlm:<vendor>:<model>, dexter:<url>, or centre (harness check)")
        p.add_argument("--n", type=int, default=50)
        p.add_argument("--split", default="desktop", choices=["desktop", "web", "mobile"])
        p.add_argument("--out")
        return screenspot(p.parse_args(argv[1:]))
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--report", default=str(TRAY / "BENCH.md"))
    p.add_argument("--raw", help="every row as JSON lines (default: BENCH-raw.jsonl next to the report)")
    p.add_argument("--app", type=Path, default=TRAY / "target" / "release" / "freefall-tray")
    p.add_argument("--python", default=os.environ.get("FREEFALL_PYTHON") or sys.executable)
    p.add_argument("--runs", type=int, default=5)
    p.add_argument("--idle-s", type=float, default=60.0)
    p.add_argument("--taps", type=int, default=5)
    p.add_argument("--platforms", default="sway,sway-no-gl,offscreen", help="for the efficiency runs")
    p.add_argument("--platform", default="sway", help="compositor for the request set")
    p.add_argument("--skip", default="", help="comma list of: system, requests, replay")
    p.add_argument("--real", action="store_true", help="the owner's own providers and keys (BENCH-real.md)")
    p.add_argument("--speech", help="--real: a folder with <request id>.wav recordings (else espeak-ng speaks)")
    p.add_argument("--screenspot", help="a screenspot rows file to summarize in the report")
    p.add_argument("--keep", action="store_true", help="keep the app's and the brain's logs")
    args = p.parse_args(argv)
    if args.real and args.report == str(TRAY / "BENCH.md"):
        args.report = str(TRAY / "BENCH-real.md")
    args.raw = args.raw or str(Path(args.report).with_name(Path(args.report).stem + "-raw.jsonl"))
    args.app = args.app.resolve()
    args.build = "release" if "release" in args.app.parts else "debug"
    if not args.app.exists():
        raise SystemExit(f"no app at {args.app}: build it first (make build-tray)")
    skip = set(filter(None, args.skip.split(",")))
    scratch = Path(tempfile.mkdtemp(prefix="freefall-bench-"))
    info = machine()
    raw: list[dict] = [{"kind": "machine", **info}]
    system, req_rows, replay_rows, notes = [], [], [], []
    size = args.app.stat().st_size
    notes.append(
        f"Binary size: {size / 1e6:.1f} MB ({args.build} build, `{args.app.name}`). Installed size: not measured here."
    )
    raw.append({"kind": "binary", "path": shown(args.app), "bytes": size, "build": args.build})
    if args.real:
        args.platform = "offscreen" if args.platform == "sway" else args.platform
        req_rows, streams = real_runs(args, scratch, notes)
        raw += [dict(r, kind="request") for r in req_rows] + [dict(s, kind="stream") for s in streams]
        global PATHS
        PATHS = [{"id": "real", "label": "your Settings (provider and pointer)"}]
        NOT_RUN.clear()
    else:
        if "system" not in skip:
            for kind in filter(None, args.platforms.split(",")):
                for run in range(1, args.runs + 1):
                    print(f"efficiency: {kind} run {run}", file=sys.stderr, flush=True)
                    row = system_run(args, run, kind, scratch)
                    system.append(row)
                    raw.append(row)
        if "requests" not in skip:
            for path in PATHS:
                print(f"requests: {path['id']}", file=sys.stderr, flush=True)
                rows, streams = request_runs(args, scratch, path, args.runs, record=path is PATHS[0])
                req_rows += rows
                raw += [dict(r, kind="request") for r in rows]
                first = [s for s in streams if s.get("run") == 1]
                raw += [dict(s, kind="stream") for s in first]
                if "replay" not in skip and first and path is PATHS[0]:
                    print("replay", file=sys.stderr, flush=True)
                    replay_rows, _ = request_runs(args, scratch, path, 1, record=False, stub_rows=first)
                    raw += [dict(r, kind="request") for r in replay_rows]
    if args.screenspot:
        rows = [json.loads(line) for line in Path(args.screenspot).read_text().splitlines() if line.strip()]
        raw += [dict(r, kind="screenspot") for r in rows]
        args.screenspot_rows = rows
    for r in raw:  # each number carries the commit it was measured on
        r.setdefault("commit", "not recorded" if r.get("kind") == "screenspot" else info["commit"])
    Path(args.raw).write_text("\n".join(json.dumps(r, default=str) for r in raw) + "\n")
    Path(args.report).write_text(report(args, info, system, req_rows, replay_rows, notes))
    print(f"wrote {args.report} and {args.raw}", file=sys.stderr)
    if args.keep:
        print(f"logs kept in {scratch}", file=sys.stderr)
    else:
        shutil.rmtree(scratch, ignore_errors=True)
    return 1 if getattr(args, "incomplete", False) else 0


if __name__ == "__main__":
    sys.exit(main())
