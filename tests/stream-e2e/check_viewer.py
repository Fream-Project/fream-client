#!/usr/bin/env python3
"""Checks a viewer_replay.py report. Usage: check_viewer.py <report.json>   exit code 0 = passed"""
import json, sys

r = json.load(open(sys.argv[1]))
scenario = r["scenario"]
states = [(t, s) for t, s in r["states"] if isinstance(s, dict)]
logs = [l["line"] for l in r.get("logs", [])]
invokes = r.get("invokes", [])
failures = []


def check(ok, msg):
    print(("  PASS " if ok else "  FAIL ") + msg)
    if not ok:
        failures.append(msg)


def has_log(part):
    return any(part in l for l in logs)


errors = [s for _, s in states if "__error" in s]
check(not errors and states, f"harness state readable ({len(states)} samples)")
shown = [(t, s) for t, s in states if s.get("hasRemoteFrame")]

if scenario in ("replay", "loss", "black-flagged", "black-unflagged"):
    check(bool(shown) and shown[0][0] - states[0][0] < 2.5, "first picture shown within 2.5 s")

if scenario in ("replay", "loss"):
    dark = [round(t, 1) for t, s in shown if 0 <= s["shownBrightest"] <= 40]
    check(not dark, f"the shown picture is never black (dark samples at {dark[:8]})")
    check(not has_log("recovery step"), "no recovery was needed")
    check(not any(s["h264Failed"] for _, s in states), "H.264 never failed")

if scenario == "loss":
    check(has_log("frame gap"), "lost frames were noticed")
    check(any(i["cmd"] == "send_remote_keyframe_request" for i in invokes), "a keyframe was requested after the loss")

if scenario == "black-flagged":
    check(not has_log("recovery step"), "a black source (flagged by the host) starts no recovery")
    check(not shown[-1][1]["h264Unusable"], "H.264 stays in use")

if scenario == "black-unflagged":
    order = [l.split("recovery step ")[1] for l in logs if "recovery step " in l]
    check(order == ["restart-decoder", "software-decoder", "codec-fallback"], f"recovery ladder in order: {order}")
    check(states[-1][1]["h264Unusable"], "H.264 marked unusable, MJPEG requested")
    check(r.get("software") == "1", "software decoding remembered for the next session")
    first = next((i for i, l in enumerate(logs) if "recovery step" in l), None)
    check(any(i["cmd"] == "send_remote_keyframe_request" for i in invokes), "decoder restarts request a keyframe")

if scenario == "corrupt":
    for l in logs:
        if "h264:" in l or "recovery" in l or "frozen" in l:
            print("    log:", l[:140])
    check(has_log("decoder error"), "the decoder reports the damaged frames")
    check(has_log("switching to the software decoder"), "hardware decoding fails: the software decoder is tried")
    check(states[-1][1]["h264Unusable"], "software decoding fails too: MJPEG is requested")
    before = [s for t, s in states if s.get("hasRemoteFrame")][:5]
    check(all(s["shownBrightest"] > 40 for s in before), "the picture before the damage was shown normally")

if scenario == "inputs":
    marks = {name: (t, n) for t, name, n in r["markers"]}
    rec = r["received"]

    def window(a, b, delay=0.05):
        ta, tb = marks[a][0] + delay, marks[b][0]
        return [d for t, k, d in rec if k == "K" and ta <= t <= tb]

    def pads(a, b):
        return [i["args"].get("targetUserId") for i in invokes[marks[a][1]:marks[b][1]] if i["cmd"] == "native_pads_set_forwarding"]

    w = window("pads only", "all allowed", 0)
    check(w and all(d["keys"] == "" and d["dx"] == 0 for d in w), "host accepts only controllers: no key and no mouse motion reaches it")
    check(pads("pads only", "all allowed") == ["host-device"], "controllers are forwarded")
    w = window("all allowed", "keyboard off", 0)
    check(any("KeyW" in d["keys"] for d in w), "host accepts the keyboard: keys arrive")
    check(any(d["dx"] > 0 for d in w), "host accepts the mouse: motion arrives")
    w = window("keyboard off", "mouse off")
    check(w and not any(d["keys"] for d in w), "Ctrl+Alt+K: no key arrives any more")
    check(any(d["dx"] > 0 for d in w), "the mouse keeps working without the keyboard")
    w = window("mouse off", "controller off")
    check(w is not None and not any(d["dx"] or d["buttons"] for d in w), "Ctrl+Alt+M: no mouse input arrives any more")
    check(pads("controller off", "everything back") == [None], "Ctrl+Alt+C: controllers stop")
    w = window("everything back", "host revokes", 0)
    check(any("KeyW" in d["keys"] for d in w) and any(d["dx"] > 0 for d in w), "switching back on restores keyboard and mouse")
    check(pads("everything back", "host revokes") == ["host-device"], "switching back on restores controllers")
    w = window("host revokes", "stop")
    check(not any(d["keys"] or d["dx"] for d in w), "host revokes everything: nothing arrives")
    check(pads("host revokes", "stop") == [None], "host revokes everything: controllers stop")
    check(any(d["keys"] == "" and d["dx"] == 0 and d["buttons"] == 0 for d in window("host revokes", "stop", 0)), "a neutral state is sent on revocation")

print("  RESULT:", "PASS" if not failures else f"FAIL ({len(failures)})")
sys.exit(1 if failures else 0)
