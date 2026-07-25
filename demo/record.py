#!/usr/bin/env python3
"""Record the welcome GIF: arm, dial, start, run to the alarm.

Recording reuses what Omarchy already binds to ALT+PRINT — `gpu-screen-recorder`
capturing a region — rather than a bespoke capture loop. An earlier version shot
frames with `grim` in a loop; it managed barely one frame a second and left
`grim` processes wedged holding screencopy sessions, which then slowed every
subsequent run. `gpu-screen-recorder` encodes on the GPU at 60 fps and stops
cleanly on SIGINT, exactly as `omarchy-capture-screenrecording` does.

Input is driven the way the interaction tests drive it: `hyprctl dispatch
movecursor` to place the pointer, and *relative* `ydotool mousemove` for drags.
Warping alone delivers no motion events to a client holding a pointer grab, so
it cannot spin the dial; relative motion goes through libinput and does.

Two things are forced for the duration of the recording only: the window floats
at a fixed size, for stable framing, and is made fully opaque. Omarchy tags
every window `default-opacity` and applies `opacity 0.97 0.9`, so without that
the dial's hairlines show the wallpaper through them. Neither is how the app is
normally run — placement and opacity belong to the compositor, and both go away
with the window.

    ./demo/record.py                      # -> demo/kairos.gif
    ./demo/record.py --width 320          # downscale
    ./demo/record.py --keep-video         # keep the intermediate mp4
"""

import argparse
import json
import math
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)

SIZE = (444, 450)          # the 10 cm window this was designed against
FPS = 30                   # of the GIF; the capture itself runs at 60
TIME_SCALE = 20            # so the countdown fits a welcome loop
DIAL_TO_SECONDS = 120

os.environ.setdefault("YDOTOOL_SOCKET", os.path.expanduser("~/.ydotool_socket"))


def sh(*a):
    return subprocess.run(a, capture_output=True, text=True).stdout


def cursor():
    x, y = sh("hyprctl", "cursorpos").strip().split(",")
    return float(x), float(y)


def warp(x, y):
    sh("hyprctl", "dispatch", "movecursor", str(int(x)), str(int(y)))


def glide(tx, ty, tol=3.0, tries=6):
    """Move to (tx,ty) with real relative motion, correcting for acceleration."""
    for _ in range(tries):
        cx, cy = cursor()
        dx, dy = tx - cx, ty - cy
        if abs(dx) < tol and abs(dy) < tol:
            return
        sh("ydotool", "mousemove", "-x", str(int(round(dx))), "-y", str(int(round(dy))))
        time.sleep(0.02)


def window(pid):
    for c in json.loads(sh("hyprctl", "clients", "-j") or "[]"):
        if c.get("pid") == pid:
            return c
    return None


def recorder_running():
    return subprocess.run(["pgrep", "-f", "^gpu-screen-recorder"],
                          capture_output=True).returncode == 0


def stop_recorder():
    """SIGINT is what makes gpu-screen-recorder finalise the file."""
    subprocess.run(["pkill", "-SIGINT", "-f", "^gpu-screen-recorder"],
                   capture_output=True)
    for _ in range(50):
        if not recorder_running():
            return True
        time.sleep(0.1)
    subprocess.run(["pkill", "-9", "-f", "^gpu-screen-recorder"], capture_output=True)
    return False


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=os.path.join(HERE, "kairos.gif"))
    ap.add_argument("--width", type=int, default=0,
                    help="downscale the GIF to this width; 0 keeps the raw size")
    ap.add_argument("--colors", type=int, default=256)
    ap.add_argument("--keep-video", action="store_true")
    args = ap.parse_args()

    for tool in ("gpu-screen-recorder", "ffmpeg", "hyprctl", "ydotool"):
        if not shutil.which(tool):
            sys.exit(f"missing {tool}")
    if recorder_running():
        sys.exit("a screen recording is already running; stop that first")

    binary = os.path.join(ROOT, "target", "release", "kairos")
    if not os.path.exists(binary):
        sys.exit("build first: make")

    video = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "kairos-demo.mp4")
    state = os.path.expanduser("~/.local/state/kairos/state.json")
    for stale in (video, state):
        if os.path.exists(stale):
            os.remove(stale)

    app = subprocess.Popen(
        [binary, "--hold", "5s", "--page", "dial", "--time-scale", str(TIME_SCALE)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    w = None
    for _ in range(80):
        w = window(app.pid)
        if w:
            break
        time.sleep(0.1)
    if not w:
        app.kill()
        sys.exit("window never appeared")
    addr = w["address"]

    try:
        # Recording-only overrides. They live and die with this window.
        sh("hyprctl", "dispatch", "setfloating", f"address:{addr}")
        sh("hyprctl", "dispatch", "resizewindowpixel",
           f"exact {SIZE[0]} {SIZE[1]},address:{addr}")
        for prop, value in (("alphaoverride", "1"), ("alpha", "1"),
                            ("alphainactiveoverride", "1"), ("alphainactive", "1")):
            sh("hyprctl", "setprop", f"address:{addr}", prop, value)
        time.sleep(1.2)

        w = window(app.pid)
        x, y = w["at"]
        ww, hh = w["size"]
        cx, cy = x + ww / 2, y + hh / 2
        u = min(ww, hh)

        # The same invocation omarchy-capture-screenrecording uses for a region.
        rec = subprocess.Popen(
            ["gpu-screen-recorder", "-w", f"{ww}x{hh}+{x}+{y}",
             "-k", "auto", "-f", "60", "-fm", "cfr",
             "-fallback-cpu-encoding", "yes", "-o", video],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        for _ in range(60):
            if os.path.exists(video) or rec.poll() is not None:
                break
            time.sleep(0.1)
        if rec.poll() is not None:
            raise RuntimeError("gpu-screen-recorder exited immediately")

        def ring(deg, frac=0.36):
            a = math.radians(deg - 90)
            return cx + u * frac * math.cos(a), cy + u * frac * math.sin(a)

        time.sleep(1.4)                       # hold on the armed dial

        # Degrees-per-second is not fixed — the card coarsens as the reading
        # grows — so drive the drag by the reading, not by a precomputed angle.
        warp(*ring(0))
        time.sleep(0.5)
        sh("ydotool", "click", "0x40")        # press
        time.sleep(0.2)
        deg = 0
        while deg < 360:
            deg += 3
            glide(*ring(deg))
            time.sleep(0.04)
            try:
                if json.load(open(state))["remaining"] >= DIAL_TO_SECONDS:
                    break
            except Exception:
                pass
        sh("ydotool", "click", "0x80")        # release
        time.sleep(0.9)

        warp(cx, cy)                          # tap the centre to start
        time.sleep(0.5)
        sh("ydotool", "click", "0xC0")
        time.sleep(0.4)

        deadline = time.time() + DIAL_TO_SECONDS / TIME_SCALE + 8.0
        while time.time() < deadline:
            try:
                if json.load(open(state))["phase"] == "Finished":
                    time.sleep(2.6)           # let the flash breathe
                    break
            except Exception:
                pass
            time.sleep(0.15)
    finally:
        stop_recorder()
        app.terminate()
        try:
            app.wait(timeout=4)
        except Exception:
            app.kill()

    if not os.path.exists(video):
        sys.exit("no video produced")

    pre = f"fps={FPS}"
    if args.width:
        pre += f",scale={args.width}:-1:flags=lanczos"
    palette = os.path.join(os.path.dirname(video), "kairos-palette.png")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", video,
                    "-vf", f"{pre},palettegen=max_colors={args.colors}:stats_mode=diff",
                    palette], check=True)
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", video, "-i", palette,
                    "-lavfi", f"{pre}[v];[v][1:v]paletteuse=dither=bayer:bayer_scale=5",
                    "-loop", "0", args.out], check=True)
    os.remove(palette)
    if not args.keep_video:
        os.remove(video)

    print(f"wrote {args.out} ({os.path.getsize(args.out) / 1024:.0f} KiB)")


if __name__ == "__main__":
    main()
