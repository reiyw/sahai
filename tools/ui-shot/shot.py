#!/usr/bin/env python3
"""Builds Sahai for Linux, runs it on a headless X server against fake-t3, and saves screenshots as PNG.

    tools/ui-shot/shot.py [--out DIR] [STEP ...]

Steps run in order once the window has drawn. Without any, the steps are
`shot:inbox click:180,180 shot:detail` (the top row selected).

    shot:NAME       save DIR/NAME.png once the window stops showing new frames
    click:X,Y       left click at X,Y in the window's pixels, as in the pictures (top left is 0,0); the pointer
                    then leaves the window, so that the next picture shows no hover
    move:X,Y        move the pointer there and leave it (to see a hover)
    type:TEXT       type ASCII TEXT into the focused element
    paste:TEXT      put TEXT on the clipboard and press ctrl+v: the way to enter Japanese. xdotool types other
                    characters by remapping a key, and GPUI reads some of those presses with the old keymap
    key:KEYS        press keys in xdotool's names, e.g. key:ctrl+a or key:Return
    wait:SECONDS    sleep

Rendering is software Vulkan (Mesa's lavapipe) on Xvfb. README.md, "UI のスクリーンショット", says what it can and
cannot show.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
# Larger than the window (990x690, main.rs), so that the pointer can rest outside it.
SCREEN = (1200, 900)
# The top row of the list with fixture.json's data (below the sync error of /src/offline).
DEFAULT_STEPS = ["shot:inbox", "click:180,180", "shot:detail"]


def log(message):
    print(f"ui-shot: {message}", file=sys.stderr, flush=True)


def build(release, skip):
    """The app's binary, built unless `skip`."""
    if not skip:
        started = time.monotonic()
        subprocess.run(["cargo", "build", "-p", "sahai"] + (["--release"] if release else []), cwd=ROOT, check=True)
        log(f"built in {time.monotonic() - started:.1f}s")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    return target / ("release" if release else "debug") / "sahai"


def start_xvfb():
    """An X server on a display number it picks itself, so that several runs at once do not collide."""
    read, write = os.pipe()
    xvfb = subprocess.Popen(
        # Without Composite the server offers no 32-bit visual, and GPUI's window is opaque.
        ["Xvfb", "-displayfd", str(write), "-screen", "0", f"{SCREEN[0]}x{SCREEN[1]}x24", "-nolisten", "tcp"]
        + ["-extension", "COMPOSITE"],
        pass_fds=[write],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    os.close(write)
    with os.fdopen(read) as f:
        number = f.readline().strip()
    if not number:
        sys.exit("ui-shot: Xvfb did not start")
    return xvfb, f":{number}"


def seed_store(home, fixture):
    """Marks the fixture's `reviewed` threads reviewed, as Sahai's "確認済みにする" would (sahai-core's store.rs)."""
    db = sqlite3.connect(home / "inbox.sqlite3")
    db.execute(
        "CREATE TABLE IF NOT EXISTS reviewed (project TEXT, thread TEXT, run TEXT, "
        "status TEXT, PRIMARY KEY(project, thread, run, status))"
    )
    for project, thread_id in fixture.get("reviewed", []):
        thread = next(t for t in fixture["projects"][project] if t["threadId"] == thread_id)
        db.execute(
            "INSERT OR IGNORE INTO reviewed VALUES (?, ?, ?, ?)",
            (project, thread_id, thread.get("latestRunId") or "", thread["status"]),
        )
    db.commit()
    db.close()


class Session:
    def __init__(self, env):
        self.env = env
        self.window = None
        self.kicks = 0

    def x(self, *command, **kwargs):
        return subprocess.run(command, env=self.env, check=True, **kwargs)

    def find_window(self):
        """Sahai's window: the largest child of the root (GPUI names none, and nothing else maps one)."""
        tree = self.x("xwininfo", "-root", "-children", capture_output=True, text=True).stdout
        best = None
        for line in tree.splitlines():
            match = re.match(r"\s+(0x[0-9a-f]+) .*\s(\d+)x(\d+)\+-?\d+\+-?\d+\s", line)
            if match:
                area = int(match[2]) * int(match[3])
                if area > 1 and (best is None or area > best[0]):
                    best = (area, match[1])
        self.window = best and best[1]
        return self.window

    def capture(self):
        """The window's pixels (xwd's dump: cheap, and enough to tell frames apart)."""
        return self.x("xwd", "-id", self.window, "-silent", capture_output=True).stdout

    def kick(self):
        """Moves the pointer across the empty corner of the screen. GPUI 0.2.2's X11 client can leave the events of
        its window's mapping unread and wait for the next one; on Xvfb no next one comes, and nothing is drawn."""
        self.kicks += 1
        self.x("xdotool", "mousemove", str(SCREEN[0] - 1 - self.kicks % 2), str(SCREEN[1] - 1))

    def settle(self, timeout=10.0, quiet=1.0):
        """Waits until no frame unseen in this wait has shown for `quiet` seconds: the async loads from fake-t3 have
        landed. A blinking text cursor only repeats two frames, so it does not hold the wait."""
        started = time.monotonic()
        seen, since = set(), started
        while time.monotonic() - started < timeout:
            digest = hashlib.sha256(self.capture()).digest()
            if digest not in seen:
                seen.add(digest)
                since = time.monotonic()
            elif time.monotonic() - since >= quiet:
                return
            time.sleep(0.1)
        log(f"the window kept changing for {timeout:.0f}s; taking it as it is")

    def shot(self, path):
        self.settle()
        self.x("import", "-window", self.window, str(path))
        log(f"saved {path}")

    def move(self, x, y):
        self.x("xdotool", "mousemove", "--window", self.window, "--sync", str(x), str(y))

    def park(self):
        """Moves the pointer off the window, so that pictures show no hover."""
        self.x("xdotool", "mousemove", "--sync", str(SCREEN[0] - 1), str(SCREEN[1] - 1))


def run_step(session, step, out):
    kind, _, arg = step.partition(":")
    match kind:
        case "shot":
            session.shot(out / f"{arg}.png")
        case "click" | "move":
            x, y = arg.split(",")
            session.move(int(x), int(y))
            if kind == "click":
                session.x("xdotool", "click", "1")
                session.park()
        case "type":
            if not arg.isascii():
                sys.exit(f"ui-shot: type: takes ASCII only; use paste: for {arg!r}")
            session.x("xdotool", "type", "--delay", "20", arg)
        case "paste":
            # xclip stays in the background to hold the clipboard, until Xvfb goes.
            session.x("xclip", "-selection", "clipboard", input=arg.encode(), stderr=subprocess.DEVNULL)
            session.x("xdotool", "key", "ctrl+v")
        case "key":
            session.x("xdotool", "key", arg)
        case "wait":
            time.sleep(float(arg))
        case _:
            sys.exit(f"ui-shot: unknown step {step!r}")


def wait_for_window(session, app, timeout):
    """Until the app has mapped its window and drawn into it."""
    started = time.monotonic()
    while time.monotonic() - started < timeout:
        if app.poll() is not None:
            sys.exit(f"ui-shot: sahai exited with {app.returncode} before drawing (see its output above)")
        if session.find_window():
            colours = session.x(
                "import", "-window", session.window, "-format", "%k", "info:", capture_output=True, text=True
            ).stdout
            if colours.strip() not in ("", "1"):
                log(f"window drawn {time.monotonic() - started:.1f}s after start")
                # No window manager gives it the keyboard; without this, keys go wherever the pointer is.
                session.x("xdotool", "windowfocus", "--sync", session.window)
                return
        session.kick()
        time.sleep(0.2)
    sys.exit(f"ui-shot: no window drawn within {timeout:.0f}s")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("steps", nargs="*", help="see above")
    parser.add_argument("--out", type=Path, default=ROOT / "target" / "ui-shot", help="default: target/ui-shot")
    parser.add_argument("--fixture", type=Path, default=HERE / "fixture.json")
    parser.add_argument("--no-build", action="store_true", help="use the binary built last")
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--timeout", type=float, default=60, help="seconds to wait for the window")
    args = parser.parse_args()
    for tool in ("Xvfb", "xdotool", "xclip", "xwd", "import"):
        if not shutil.which(tool):
            sys.exit(f"ui-shot: {tool} is missing; README.md, \"UI のスクリーンショット\", lists the packages")

    started = time.monotonic()
    binary = build(args.release, args.no_build)
    fixture = json.loads(args.fixture.read_text(encoding="utf-8"))
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "sent.jsonl").unlink(missing_ok=True)

    with tempfile.TemporaryDirectory(prefix="sahai-ui-shot-") as tmp:
        tmp = Path(tmp)
        home = tmp / "inbox"
        home.mkdir()
        seed_store(home, fixture)
        xvfb, display = start_xvfb()
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XDG_SESSION_TYPE")}
        env |= {
            "DISPLAY": display,
            "T3_BIN": str(HERE / "fake-t3"),
            "T3_INBOX_HOME": str(home),
            "SAHAI_FAKE_T3_FIXTURE": str(args.fixture.resolve()),
            "SAHAI_FAKE_T3_LOG": str(args.out / "sent.jsonl"),
            # Mesa's software Vulkan: the VM has no GPU, and this keeps pictures the same where one exists.
            "VK_DRIVER_FILES": "/usr/share/vulkan/icd.d/lvp_icd.json",
            "VK_ICD_FILENAMES": "/usr/share/vulkan/icd.d/lvp_icd.json",
            # So that GPUI does not pick a scale from the host's settings.
            "GPUI_X11_SCALE_FACTOR": "1",
        }
        app = None
        try:
            session = Session(env)
            projects = list(fixture["projects"])
            app = subprocess.Popen([str(binary), *projects], env=env, cwd=tmp)
            wait_for_window(session, app, args.timeout)
            for step in args.steps or DEFAULT_STEPS:
                run_step(session, step, args.out)
                if app.poll() is not None:
                    sys.exit(f"ui-shot: sahai exited with {app.returncode} during {step!r}")
        finally:
            if app and app.poll() is None:
                app.send_signal(signal.SIGTERM)
                try:
                    app.wait(5)
                except subprocess.TimeoutExpired:
                    app.kill()
            xvfb.terminate()
            xvfb.wait()
    log(f"done in {time.monotonic() - started:.1f}s; pictures in {args.out}")


if __name__ == "__main__":
    main()
