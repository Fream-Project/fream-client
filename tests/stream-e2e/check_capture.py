#!/usr/bin/env python3
"""Checks a capture run (see capture_scenario.py): decodes every frame again and verifies the picture.

Usage: check_capture.py <out dir>     exit code 0 = all checks passed
"""
import json, os, struct, sys

import gi
gi.require_version("Gst", "1.0")
gi.require_version("GstApp", "1.0")
from gi.repository import Gst, GstApp  # noqa: F401  (GstApp adds try_pull_sample to appsink)

Gst.init(None)
OUT = sys.argv[1]
run = json.load(open(os.path.join(OUT, "run.json")))
raw = open(os.path.join(OUT, "frames.bin"), "rb").read()
frames, pos = [], 0
while pos < len(raw):
    t, fl, n = struct.unpack(">dBI", raw[pos:pos + 13])
    pos += 13
    frames.append((t, fl, raw[pos:pos + n]))
    pos += n
h264 = run["codec"] == "h264"
events = run["events"]
failures = []


def check(ok, msg):
    print(("  PASS " if ok else "  FAIL ") + msg)
    if not ok:
        failures.append(msg)


def to_annexb(fl, data, st):
    if fl & 0x40:
        n = (data[0] << 8) | data[1]
        avcc, data = data[2:2 + n], data[2 + n:]
        p, ps = 6, []
        for _ in range(avcc[5] & 0x1F):
            ln = (avcc[p] << 8) | avcc[p + 1]
            ps.append(avcc[p + 2:p + 2 + ln]); p += 2 + ln
        npps = avcc[p]
        p += 1
        for _ in range(npps):
            ln = (avcc[p] << 8) | avcc[p + 1]
            ps.append(avcc[p + 2:p + 2 + ln]); p += 2 + ln
        st["ps"] = ps
    out = b"".join(b"\x00\x00\x00\x01" + s for s in st.get("ps", [])) if fl & 0x10 else b""
    p = 0
    while p + 4 <= len(data):
        ln = struct.unpack(">I", data[p:p + 4])[0]
        out += b"\x00\x00\x00\x01" + data[p + 4:p + 4 + ln]
        p += 4 + ln
    return out


desc = ("appsrc name=src ! h264parse ! avdec_h264 ! videoconvert ! video/x-raw,format=GRAY8 ! appsink name=sink sync=false"
        if h264 else
        "appsrc name=src ! jpegdec ! videoconvert ! video/x-raw,format=GRAY8 ! appsink name=sink sync=false")
pipe = Gst.parse_launch(desc)
src, sink = pipe.get_by_name("src"), pipe.get_by_name("sink")
src.set_property("caps", Gst.Caps.from_string("video/x-h264,stream-format=byte-stream,alignment=au" if h264 else "image/jpeg"))
src.set_property("format", Gst.Format.TIME)
pipe.set_state(Gst.State.PLAYING)
lumas, st = [None] * len(frames), {}
# All frames in, then all pictures out; matched by timestamp (decoders may hold frames back).
for i, (t, fl, data) in enumerate(frames):
    buf = Gst.Buffer.new_wrapped(to_annexb(fl, data, st) if h264 else data)
    buf.pts = i * 16_666_667
    src.emit("push-buffer", buf)
src.emit("end-of-stream")
while True:
    s = sink.try_pull_sample(5 * Gst.SECOND)
    if s is None:
        break
    b = s.get_buffer()
    i = round(b.pts / 16_666_667)
    ok, m = b.map(Gst.MapFlags.READ)
    px = m.data
    step = max(1, len(px) // 20000)
    sample = px[::step]
    if 0 <= i < len(lumas):
        lumas[i] = sum(sample) / len(sample)
    b.unmap(m)
pipe.set_state(Gst.State.NULL)

print(f"  {len(frames)} frames, codec {run['codec']}, scenario {run['scenario']}")
check(len(frames) > 50, "the helper delivered frames")
first_ok = next((i for i, l in enumerate(lumas) if l is not None), len(lumas))
check(first_ok <= 1 and all(l is not None for l in lumas[first_ok:]), "every frame decodes")
gaps = [b[0] - a[0] for a, b in zip(frames, frames[1:])]
check(max(gaps, default=0) <= 1.3, f"never more than 1.3 s without a frame (longest {max(gaps, default=0):.2f} s)")


def in_phase(t, start, end):
    return start <= t <= end


def ev(name):
    return [t for t, n in events if n.startswith(name)]


scenario = run["scenario"]
if scenario == "alttab":
    black = [l for l in lumas if l is not None and l < 25]
    check(not black, f"no black frame while switching between the game and an app ({len(black)} black)")
    if h264:
        check(not any(fl & 0x20 for _, fl, _ in frames), "no frame is marked as black source")
elif scenario == "black":
    ons, offs = ev("black on"), ev("black off")
    for i, (a, b) in enumerate(zip(ons, offs)):
        idx = [k for k, (t, _, _) in enumerate(frames) if in_phase(t, a + 0.5, b)]
        dark = [k for k in idx if lumas[k] is not None and lumas[k] < 25]
        check(len(idx) > 0 and len(dark) >= 0.9 * len(idx), f"black phase {i}: picture is black ({len(dark)}/{len(idx)})")
        if h264:
            flagged = [k for k in idx if frames[k][1] & 0x20]
            check(len(flagged) >= 0.9 * len(idx), f"black phase {i}: frames carry the black-source flag ({len(flagged)}/{len(idx)})")
    visible_ranges = [(0, ons[0])] + [(offs[i] + 0.5, ons[i + 1] if i + 1 < len(ons) else 1e9) for i in range(len(offs))]
    idx = [k for k, (t, _, _) in enumerate(frames) if any(in_phase(t, a, b) for a, b in visible_ranges)]
    bright = [k for k in idx if lumas[k] is not None and lumas[k] > 60]
    check(len(bright) >= 0.95 * len(idx), f"visible phases are not black ({len(bright)}/{len(idx)})")
    if h264:
        flagged = [k for k in idx if frames[k][1] & 0x20]
        check(len(flagged) <= 0.05 * len(idx), f"visible phases carry no black-source flag ({len(flagged)}/{len(idx)})")
elif scenario == "static":
    for i, t in enumerate(ev("keyframe request")):
        answer = [fr for fr in frames if t <= fr[0] <= t + 0.4 and (not h264 or fr[1] & 0x10)]
        check(bool(answer), f"picture request {i} on a static source answered within 0.4 s" + (" with a keyframe" if h264 else ""))

print("  RESULT:", "PASS" if not failures else f"FAIL ({len(failures)})")
sys.exit(1 if failures else 0)
