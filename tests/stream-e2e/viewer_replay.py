#!/usr/bin/env python3
"""Viewer side: runs the real stream client (src/lib/stream/streamClient.ts, bundled by viewer/build.mjs) in
WebKitGTK 4.1, the engine Tauri uses, and feeds it a recorded capture run over the same local WebSocket protocol
the Fream app uses (20 byte header + sender id + frame). Runs inside `headless.sh`.

Usage: viewer_replay.py <scenario> <capture run dir> <bundle.js> <report.json>
Scenarios:
  replay          picture of a capture run, checks it is shown and never black, no recovery needed
  black-flagged   black source with the host's black flag: no recovery may start
  black-unflagged black picture although the host claims a picture: recovery ladder up to the MJPEG request
  loss            frames lost on the way: the client waits for a keyframe and never shows black
  inputs          screen sharing input permissions, hotkey switches and what reaches the host
  corrupt         damaged frames from the middle on: the decoder fails, the client ends up asking for MJPEG
"""
import asyncio, functools, http.server, json, os, struct, sys, threading, time

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import GLib, Gtk, WebKit2
import websockets

SCENARIO, RUN_DIR, BUNDLE, REPORT = sys.argv[1:5]
HERE = os.path.dirname(os.path.abspath(__file__))
PEER = "host-device"
T0 = time.monotonic()


def now():
    return time.monotonic() - T0


raw = open(os.path.join(RUN_DIR, "frames.bin"), "rb").read()
frames, pos = [], 0
while pos < len(raw):
    t, fl, n = struct.unpack(">dBI", raw[pos:pos + 13])
    pos += 13
    frames.append((t, fl, raw[pos:pos + n]))
    pos += n
run = json.load(open(os.path.join(RUN_DIR, "run.json")))
h264 = run["codec"] == "h264"
drop = set(range(150, 153)) | set(range(300, 301)) if SCENARIO == "loss" else set()
strip_black = SCENARIO == "black-unflagged"
CORRUPT_FROM = 60 if SCENARIO == "corrupt" else None


def corrupt(fl, data):
    """Keeps the avcC prefix (decoder setup) and overwrites the coded slices with garbage."""
    start = 0
    if fl & 0x40:
        start = 2 + ((data[0] << 8) | data[1])
    out = bytearray(data)
    p = start
    while p + 4 <= len(out):
        ln = struct.unpack(">I", out[p:p + 4])[0]
        for k in range(p + 4 + 2, min(p + 4 + ln, len(out))):
            out[k] = (out[k] * 7 + 13) & 0xFF
        p += 4 + ln
    return bytes(out)

received = []      # (time, kind, details) input packets from the client
markers = []       # (time, name) scenario steps
replay_done = threading.Event()


def header(frame_id, flags, payload):
    sender = PEER.encode()
    return (struct.pack(">IIIHHI", frame_id, 4000, 2000, 1, len(sender), flags) + sender + payload)


async def serve(ws):
    async def reader():
        async for msg in ws:
            if not isinstance(msg, bytes) or not msg:
                continue
            kind = chr(msg[0])
            if kind == "K":
                tlen = msg[1]
                dx, dy, wheel = struct.unpack(">hhh", msg[2:8])
                btn, kc = msg[8], msg[9]
                keys = msg[10 + tlen:].decode() if kc else ""
                received.append((now(), "K", {"dx": dx, "dy": dy, "buttons": btn, "keys": keys}))
            elif kind == "I":
                received.append((now(), "I", {"pad": msg[2], "buttons": struct.unpack(">I", msg[3:7])[0]}))
            elif kind == "A":
                received.append((now(), "A", {}))

    rt = asyncio.ensure_future(reader())
    base_wall, base_t = time.monotonic(), frames[0][0]
    for i, (t, fl, data) in enumerate(frames):
        wait = base_wall + (t - base_t) - time.monotonic()
        if wait > 0:
            await asyncio.sleep(wait)
        if i in drop:
            continue
        flags = fl & ~0x20 if strip_black else fl
        if CORRUPT_FROM is not None and i >= CORRUPT_FROM:
            data = corrupt(fl, data)
        try:
            await ws.send(header(i + 1, flags if h264 else 0, data))
        except Exception:
            break
    replay_done.set()
    await asyncio.sleep(2)
    rt.cancel()


ws_port = {}


def ws_thread():
    async def main():
        async with websockets.serve(serve, "127.0.0.1", 0, max_size=None) as server:
            ws_port["port"] = server.sockets[0].getsockname()[1]
            await asyncio.Future()
    asyncio.run(main())


threading.Thread(target=ws_thread, daemon=True).start()
while "port" not in ws_port:
    time.sleep(0.02)


class H(http.server.SimpleHTTPRequestHandler):
    def translate_path(self, path):
        return BUNDLE if path.startswith("/bundle.js") else os.path.join(HERE, "viewer", "page.html")

    def log_message(self, *a):
        pass


httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
threading.Thread(target=httpd.serve_forever, daemon=True).start()

ctx = WebKit2.WebContext.new_ephemeral()
view = WebKit2.WebView(web_context=ctx)
win = Gtk.Window()
win.set_default_size(960, 540)
win.add(view)
win.show_all()
states = []
report = {"scenario": SCENARIO, "states": states, "markers": markers}


def js(script, cb=None):
    def done(v, res):
        try:
            val = v.evaluate_javascript_finish(res)
            out = json.loads(val.to_json(0)) if val is not None and not val.is_undefined() else None
        except Exception as e:  # noqa: BLE001
            out = {"__error": str(e)}
        if cb:
            cb(out)
    view.evaluate_javascript(script, -1, None, None, None, done)


def step(name, script):
    # Marker: time and how many commands the client had sent before this step (to split them by step).
    t = now()
    js(f"(() => {{ const n = window.__invokes.length; {script}; return n; }})()",
       lambda n: markers.append((t, name, n)))


def sample():
    js("JSON.stringify(window.harness.state())", lambda v: states.append((now(), json.loads(v) if isinstance(v, str) else v)))
    return True


def finish():
    def got(v):
        report.update(json.loads(v) if isinstance(v, str) else {})
        report["received"] = received
        json.dump(report, open(REPORT, "w"))
        Gtk.main_quit()
    js("JSON.stringify({invokes: window.__invokes, logs: window.__logs, software: localStorage.getItem('fream_stream_h264_software_v1')})", got)
    return False


def started(_v=None):
    GLib.timeout_add(400, sample)
    if SCENARIO == "inputs":
        plan = [
            (1.0, "pads only", "harness.shareInputs(); harness.setPermissions({controller:true,keyboard:false,mouse:false}); harness.press('KeyW'); harness.move(40)"),
            (1.3, "pads only move", "harness.move(40)"),
            (2.0, "all allowed", "harness.setPermissions({controller:true,keyboard:true,mouse:true}); harness.press('KeyW'); harness.move(40)"),
            (2.3, "all allowed move", "harness.move(40)"),
            (3.0, "keyboard off", "harness.toggleLocal('keyboard'); harness.press('KeyD'); harness.move(40)"),
            (3.3, "keyboard off move", "harness.move(40)"),
            (4.0, "mouse off", "harness.toggleLocal('mouse'); harness.move(40)"),
            (4.3, "mouse off move", "harness.move(40)"),
            (5.0, "controller off", "harness.toggleLocal('controller')"),
            (5.5, "everything back", "harness.toggleLocal('keyboard'); harness.toggleLocal('mouse'); harness.toggleLocal('controller'); harness.press('KeyW'); harness.move(40)"),
            (6.0, "host revokes", "harness.setPermissions({controller:false,keyboard:false,mouse:false}); harness.press('KeyS'); harness.move(40)"),
            (6.3, "host revokes move", "harness.move(40)"),
            (7.0, "stop", "harness.stop()"),
        ]
        for at, name, script in plan:
            GLib.timeout_add(int(at * 1000), functools.partial(lambda n, s: (step(n, s), False)[1], name, script))
        GLib.timeout_add(8000, finish)
    else:
        def wait_end():
            if replay_done.is_set():
                GLib.timeout_add(1500, finish)
                return False
            return True
        GLib.timeout_add(200, wait_end)


def on_load(_v, ev):
    if ev == WebKit2.LoadEvent.FINISHED:
        remote_play = "false" if SCENARIO == "inputs" else "true"
        js(f"window.harness.start({ws_port['port']}, '{PEER}', {remote_play}); true", started)


view.connect("load-changed", on_load)
view.load_uri(f"http://127.0.0.1:{httpd.server_address[1]}/page.html")
GLib.timeout_add_seconds(150, Gtk.main_quit)
Gtk.main()
