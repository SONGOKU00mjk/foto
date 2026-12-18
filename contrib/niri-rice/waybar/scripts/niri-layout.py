#!/usr/bin/env python3
"""Stream the Niri layout state to Waybar as a JSON custom module.

Niri has a single scrolling layout, so the useful dynamic state is whether the
overview is open, the focused window is floating, or we are in normal scrolling
tiles. One small Python process listens to the compositor event stream; no
polling and no helper forks per update.
"""
import json
import signal
import subprocess
import sys

windows = {}
focused = None
overview = False


def emit():
    if overview:
        text, cls, tip = "Overview", "overview", "Niri overview"
    else:
        win = windows.get(focused)
        if win and win.get("is_floating"):
            title = win.get("title") or win.get("app_id") or ""
            text, cls, tip = "Floating", "floating", f"Floating window · {title}"
        elif win:
            title = win.get("title") or win.get("app_id") or ""
            text, cls, tip = "Scrolling", "scrolling", f"Niri scrolling layout · {title}"
        else:
            text, cls, tip = "Scrolling", "scrolling", "Niri scrolling layout"
    print(json.dumps({"text": text, "class": cls, "tooltip": tip}), flush=True)


proc = None


def stop(_signum, _frame):
    if proc is not None and proc.poll() is None:
        proc.terminate()
    sys.exit(0)


signal.signal(signal.SIGTERM, stop)
signal.signal(signal.SIGINT, stop)

try:
    proc = subprocess.Popen(
        ["niri", "msg", "--json", "event-stream"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        bufsize=1,
    )
except OSError:
    print(json.dumps({"text": "Scrolling", "class": "scrolling", "tooltip": "Niri scrolling layout"}), flush=True)
    sys.exit(1)

emit()
assert proc.stdout is not None
try:
    for line in proc.stdout:
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        changed = False
        if "WindowsChanged" in event:
            windows = {w["id"]: w for w in event["WindowsChanged"].get("windows", [])}
            focused = next((w["id"] for w in windows.values() if w.get("is_focused")), focused)
            changed = True
        elif "WindowOpenedOrChanged" in event:
            w = event["WindowOpenedOrChanged"].get("window")
            if w and "id" in w:
                windows[w["id"]] = w
                if w.get("is_focused"):
                    focused = w["id"]
                changed = True
        elif "WindowClosed" in event:
            wid = event["WindowClosed"].get("id")
            windows.pop(wid, None)
            if focused == wid:
                focused = None
            changed = True
        elif "WindowFocusChanged" in event:
            focused = event["WindowFocusChanged"].get("id")
            changed = True
        elif "OverviewOpenedOrClosed" in event:
            overview = bool(event["OverviewOpenedOrClosed"].get("is_open"))
            changed = True
        if changed:
            emit()
except (BrokenPipeError, KeyboardInterrupt):
    pass
finally:
    if proc.poll() is None:
        proc.terminate()
