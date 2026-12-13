#!/usr/bin/env python3
"""Host side: records the headless mutter's monitor (Mutter ScreenCast, the same PipeWire stream the desktop
portal hands out) through the real capture helper `fream-capture` and stores every encoded frame.

Runs inside `headless.sh`. Windows on the virtual monitor:
* "game": an animated fullscreen X11 window (moving test pattern, 60 fps),
* "app": a static grey window (an application the host switches to),
* "black": a black fullscreen window (a black source, e.g. a loading screen).
Alt-tab is done like Wine does it: activate the other window and iconify the game, later restore it.

Usage: capture_scenario.py <scenario: alttab|black|static> <codec: h264|jpeg> <out dir>
Writes <out>/frames.bin (per frame: f64 time, u8 flags, u32 length, payload) and <out>/run.json (events).
"""
import json, os, struct, subprocess, sys, threading, time

import dbus
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib
from Xlib import X, display as xdisplay
from Xlib.protocol import event as xevent

SCENARIO, CODEC, OUT = sys.argv[1], sys.argv[2], sys.argv[3]
HELPER = os.environ["FREAM_CAPTURE_BIN"]
os.makedirs(OUT, exist_ok=True)
T0 = time.monotonic()
events = []


def now():
    return time.monotonic() - T0


def mark(name):
    events.append((now(), name))
    print(f"  [{now():6.2f}] {name}", flush=True)


# ---------------------------------------------------------------- ScreenCast of the virtual monitor
DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
sc = dbus.Interface(bus.get_object("org.gnome.Mutter.ScreenCast", "/org/gnome/Mutter/ScreenCast"),
                    "org.gnome.Mutter.ScreenCast")
sess_path = sc.CreateSession(dbus.Dictionary({}, signature="sv"))
sess = dbus.Interface(bus.get_object("org.gnome.Mutter.ScreenCast", sess_path),
                      "org.gnome.Mutter.ScreenCast.Session")
# cursor-mode 1 = embedded, like the portal request of fream-capture.
stream_path = sess.RecordMonitor("", dbus.Dictionary({"cursor-mode": dbus.UInt32(1)}, signature="sv"))
node = {}
loop = GLib.MainLoop()


def on_added(node_id):
    node["id"] = int(node_id)
    loop.quit()


bus.add_signal_receiver(on_added, signal_name="PipeWireStreamAdded",
                        dbus_interface="org.gnome.Mutter.ScreenCast.Stream", path=stream_path)
sess.Start()
GLib.timeout_add_seconds(10, loop.quit)
loop.run()
if "id" not in node:
    sys.exit("no PipeWire node from Mutter ScreenCast")
mark(f"screencast node {node['id']}")

# ---------------------------------------------------------------- windows
d = xdisplay.Display()
root = d.screen().root
NET_WM_STATE = d.intern_atom("_NET_WM_STATE")
FULLSCREEN = d.intern_atom("_NET_WM_STATE_FULLSCREEN")
ACTIVE = d.intern_atom("_NET_ACTIVE_WINDOW")
CLIENT_LIST = d.intern_atom("_NET_CLIENT_LIST")
WM_CHANGE_STATE = d.intern_atom("WM_CHANGE_STATE")


def send_root(win, atom, data):
    root.send_event(xevent.ClientMessage(window=win, client_type=atom, data=(32, data)),
                    event_mask=X.SubstructureRedirectMask | X.SubstructureNotifyMask)
    d.flush()


def fullscreen(win):
    send_root(win, NET_WM_STATE, [1, FULLSCREEN, 0, 1, 0])


def activate(win):
    send_root(win, ACTIVE, [2, X.CurrentTime, 0, 0, 0])


def iconify(win):
    send_root(win, WM_CHANGE_STATE, [3, 0, 0, 0, 0])


def restore(win):
    win.map()
    d.flush()
    activate(win)
    fullscreen(win)


def client_list():
    p = root.get_full_property(CLIENT_LIST, X.AnyPropertyType)
    return list(p.value) if p else []


def plain_window(name, pixel):
    w = root.create_window(0, 0, 1920, 1080, 0, d.screen().root_depth, X.InputOutput, X.CopyFromParent,
                           background_pixel=pixel)
    w.set_wm_name(name)
    w.map()
    d.flush()
    time.sleep(0.4)
    fullscreen(w)
    return w


app = plain_window("static-app", 0x808080)
black = plain_window("black-screen", 0x000000) if SCENARIO == "black" else None
if black:
    iconify(black)

before = set(client_list())
game_proc = subprocess.Popen(
    ["gst-launch-1.0", "-q", "videotestsrc", "pattern=smpte", "horizontal-speed=6", "is-live=true", "!",
     "video/x-raw,width=1920,height=1080,framerate=60/1", "!", "ximagesink"],
    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
game = None
for _ in range(100):
    time.sleep(0.05)
    new = set(client_list()) - before
    if new:
        game = d.create_resource_object("window", new.pop())
        break
if game is None:
    sys.exit("game window did not appear")
time.sleep(0.3)
restore(game)
mark("game fullscreen + active")

# ---------------------------------------------------------------- capture helper (node mode)
env = dict(os.environ, FREAM_PIPEWIRE_NODE=str(node["id"]), FREAM_CODEC=CODEC, FREAM_TARGET_W="1920",
           FREAM_TARGET_H="1080", FREAM_INIT_KBPS="8000", FREAM_MAX_FPS="60")
helper = subprocess.Popen([HELPER], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=open(os.path.join(OUT, "helper.log"), "w"))
mark("helper: " + helper.stdout.readline().decode().strip())
frames = []
lock = threading.Lock()


def read_frames():
    f = helper.stdout
    if CODEC == "h264":
        while True:
            hdr = f.read(9)
            if len(hdr) < 9 or hdr[:4] != b"FRM1":
                return
            n, flags = struct.unpack(">I", hdr[4:8])[0], hdr[8]
            data = f.read(n)
            with lock:
                frames.append((now(), flags, data))
    else:
        buf = b""
        while True:
            chunk = f.read1(262144)
            if not chunk:
                return
            buf += chunk
            while True:
                s = buf.find(b"\xff\xd8")
                e = buf.find(b"\xff\xd9", s + 2) if s >= 0 else -1
                if s < 0 or e < 0:
                    break
                with lock:
                    frames.append((now(), 0, buf[s:e + 2]))
                buf = buf[e + 2:]


threading.Thread(target=read_frames, daemon=True).start()


def control(line):
    helper.stdin.write((line + "\n").encode())
    helper.stdin.flush()


# ---------------------------------------------------------------- scenarios
time.sleep(3)
if SCENARIO == "alttab":
    for i in range(4):
        mark(f"alt-tab out #{i}")
        activate(app)
        iconify(game)
        time.sleep(3)
        mark(f"alt-tab back #{i}")
        restore(game)
        time.sleep(3)
elif SCENARIO == "black":
    # A viewer that restarts its decoder asks for a keyframe; the replay cannot ask the helper, so this
    # recording gets one every 0.5 s, like a host answering those requests.
    stop_kf = threading.Event()

    def keyframes():
        while not stop_kf.wait(0.5):
            control("KEYFRAME")

    threading.Thread(target=keyframes, daemon=True).start()
    for i in range(3):
        mark(f"black on #{i}")
        restore(black)
        iconify(game)
        time.sleep(4)
        mark(f"black off #{i}")
        iconify(black)
        restore(game)
        time.sleep(3)
    stop_kf.set()
elif SCENARIO == "static":
    mark("static app")
    activate(app)
    iconify(game)
    time.sleep(2.5)
    for i in range(5):
        # Right after one of the once-per-second repeats (20..100 ms later): the hardest moment to answer.
        with lock:
            n = len(frames)
        while True:
            time.sleep(0.005)
            with lock:
                if len(frames) > n:
                    break
        time.sleep(0.02 * (i + 1))
        mark(f"keyframe request #{i}")
        control("KEYFRAME")
        time.sleep(0.5)
mark("end")
control("STOP")
time.sleep(1)
helper.kill()
game_proc.kill()
sess.Stop()
with lock:
    snapshot = list(frames)
json.dump({"scenario": SCENARIO, "codec": CODEC, "events": events}, open(os.path.join(OUT, "run.json"), "w"))
with open(os.path.join(OUT, "frames.bin"), "wb") as fh:
    for t, fl, b in snapshot:
        fh.write(struct.pack(">dBI", t, fl, len(b)) + b)
print(f"  frames: {len(snapshot)}", flush=True)
