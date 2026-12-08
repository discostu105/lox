#!/usr/bin/env python3
"""Assemble the promo video from promo.toml.

A scene is a card, a terminal session (a cast from ../record.py) or a web clip
(from web.py). Each is drawn into the stage of stage.html, which a browser
renders once per caption. The frames go to ffmpeg.

    uv run --with pyte --with pillow --with fonttools --with playwright \\
        scripts/demo-video/promo/compose.py promo.toml <dir with the recordings>
"""

import base64
import io
import json
import subprocess
import sys
import tomllib
from bisect import bisect_right
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent.parent
sys.path.insert(0, str(HERE.parent))
import render  # noqa: E402 — the terminal drawing of the TUI demo video

W, H, FPS = 1920, 1080, 30
WINDOW = (22, 27, 27)  # the window of stage.html
ACCENT = (143, 220, 120)
FADE = 4  # frames from one scene into the next
LIMIT = 60.0  # seconds

render.TERM_BG = WINDOW
render.ANSI["black"] = WINDOW


class Pace:
    """The time of a recording against the time of the video: some of its
    spans, [from, to, seconds], are shown in fewer seconds than they took."""

    def __init__(self, fits, end: float):
        # (recording, video) where the pace changes
        self.at = [(0.0, 0.0)]
        for a, b, limit in sorted(fits):
            s, v = self.at[-1]
            self.at.append((a, v + a - s))
            self.at.append((b, self.at[-1][1] + min(b - a, limit)))
        s, v = self.at[-1]
        self.at.append((end, v + end - s))
        self.duration = self.at[-1][1]

    def video(self, t: float) -> float:
        for (s0, v0), (s1, v1) in zip(self.at, self.at[1:]):
            if t <= s1:
                return v0 + (t - s0) * (v1 - v0) / (s1 - s0) if s1 > s0 else v0
        return self.duration

    def recording(self, t: float) -> tuple[float, float]:
        """The recording's time at a time of the video, and how fast it runs there."""
        for (s0, v0), (s1, v1) in zip(self.at, self.at[1:]):
            if t <= v1 and v1 > v0:
                rate = (s1 - s0) / (v1 - v0)
                return s0 + (t - v0) * rate, rate
        return self.at[-1][0], 1.0


class Cast:
    """A terminal session, from its first caption to its last marker."""

    def __init__(self, path: Path, font: int):
        header, self.events = render.load(path)
        self.term = render.Term(header["width"], header["height"], render.Fonts(font))
        marks = [(t, d) for t, kind, d in self.events if kind == "m"]
        self.start = start = max(0.0, marks[0][0] - 0.3)
        fits = [(t - start, d[0] - start, d[1]) for t, kind, d in self.events if kind == "f"]
        self.pace = Pace(fits, marks[-1][0] - start)
        self.captions = [(self.pace.video(t - start), s) for t, s in marks if s]
        self.keys = [(self.pace.video(t - start), d) for t, kind, d in self.events if kind == "i"]
        self.next = 0

    def frame(self, t: float) -> Image.Image:
        at = self.start + self.pace.recording(t)[0]
        while self.next < len(self.events) and self.events[self.next][0] <= at:
            if self.events[self.next][1] == "o":
                self.term.feed(self.events[self.next][2])
            self.next += 1
        self.term.paint()
        cursor = self.term.screen.cursor
        if cursor.hidden:
            return self.term.img
        img = self.term.img.copy()
        cw, ch = self.term.f.cw, self.term.f.ch
        x, y = cursor.x * cw, cursor.y * ch
        ImageDraw.Draw(img).rectangle([x, y + 3, x + cw - 3, y + ch - 4], fill=ACCENT)
        return img


class Web:
    """A clip of the web UI."""

    def __init__(self, path: Path):
        self.dir = path
        meta = json.loads((path / "clip.json").read_text())
        self.times = [t for t, _ in meta["frames"]]
        self.files = [f for _, f in meta["frames"]]
        self.pace = Pace(meta["fits"], meta["end"])
        self.captions = [(self.pace.video(t), s) for t, s in meta["marks"] if s]
        self.keys = []
        self.shown = (None, None)

    def frame(self, t: float) -> Image.Image:
        i = max(0, bisect_right(self.times, self.pace.recording(t)[0]) - 1)
        if self.shown[0] != i:
            self.shown = (i, Image.open(self.dir / self.files[i]).convert("RGB"))
        return self.shown[1]


class Card:
    def __init__(self, seconds: float):
        self.pace = Pace([], seconds)
        self.captions, self.keys = [], []


class Stage:
    """stage.html in a browser: the picture around a scene, per caption."""

    def __init__(self, pw, chapters):
        font = lambda name: "data:font/woff2;base64," + base64.b64encode(
            (ROOT / "src/web/dist" / name).read_bytes()).decode()
        html = (HERE / "stage.html").read_text()
        html = html.replace("{{sans}}", font("sans.woff2")).replace("{{mono}}", font("mono.woff2"))
        self.browser = pw.chromium.launch()
        self.page = self.browser.new_page(viewport={"width": W, "height": H})
        self.page.set_content(html)
        self.page.evaluate("document.fonts.ready")
        self.chapters = chapters
        self.cache = {}

    def picture(self, **what):
        key = json.dumps(what, sort_keys=True)
        if key not in self.cache:
            rect = self.page.evaluate("s => show(s)", {**what, "chapters": self.chapters})
            img = Image.open(io.BytesIO(self.page.screenshot())).convert("RGB")
            self.cache[key] = (img, rect)
        return self.cache[key]


def place(stage: Image.Image, rect, content: Image.Image) -> Image.Image:
    """The stage with a scene's content in its window."""
    x, y, w, h = (round(rect[k]) for k in "xywh")
    if content.width > w or content.height > h:
        content = content.resize((w, h), Image.LANCZOS)
    inner = Image.new("RGB", (w, h), WINDOW)
    inner.paste(content, ((w - content.width) // 2, (h - content.height) // 2))
    mask = Image.new("L", (w, h), 0)
    top = rect["top"] > 0
    ImageDraw.Draw(mask).rounded_rectangle(
        [0, 0, w - 1, h - 1], radius=rect["bottom"], fill=255, corners=(top, top, True, True))
    frame = stage.copy()
    frame.paste(inner, (x, y), mask)
    return frame


def pills(frame: Image.Image, rect, labels, font):
    """Small labels at the right of the window's title bar."""
    d = ImageDraw.Draw(frame)
    x = round(rect["x"] + rect["w"]) - 10
    y = round(rect["y"]) - 31
    for label in reversed(labels):
        width = d.textlength(label, font=font) + 18
        x -= width + 6
        d.rounded_rectangle([x, y, x + width, y + 26], radius=7, fill=(44, 52, 51))
        d.text((x + 9, y + 1), label, font=font, fill=ACCENT)


def main():
    script, out = Path(sys.argv[1]), Path(sys.argv[2])
    cfg = tomllib.loads(script.read_text())
    target = out / f"{cfg['name']}.mp4"
    key_font = ImageFont.truetype(render.Fonts(20).regular[0][0].path, 19)
    ff = subprocess.Popen(
        ["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24",
         "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-", "-c:v", "libx264", "-preset", "slow",
         "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(target)],
        stdin=subprocess.PIPE,
    )
    total = 0
    last = Image.new("RGB", (W, H), (0, 0, 0))
    with sync_playwright() as pw:
        stage = Stage(pw, cfg["chapters"])
        for scene in cfg["scene"]:
            if "card" in scene:
                src, kind = Card(scene["seconds"]), "card"
            elif "cast" in scene:
                src, kind = Cast(out / f"{scene['cast']}.cast", scene["font"]), "window"
            else:
                src, kind = Web(out / "web" / scene["clip"]), scene.get("frame", "window")
            pace = scene.get("speed", 1.0)
            n = round(src.pace.duration / pace * FPS)
            name = scene.get("cast") or scene.get("clip") or "card"
            print(f"{total / FPS:5.1f} s  {name:10} {n / FPS:4.1f} s")
            for i in range(n):
                t = i / FPS * pace
                if kind == "card":
                    frame = stage.picture(kind="card", **scene["card"])[0]
                else:
                    # the first caption is there from the first frame
                    caption = next((s for a, s in reversed(src.captions) if a <= t), src.captions[0][1])
                    picture, rect = stage.picture(
                        kind=kind, caption=caption, chapter=scene["chapter"], title=scene.get("title", ""))
                    frame = place(picture, rect, src.frame(t))
                    labels = [k for at, k in src.keys if 0 <= t - at < 1.2][-8:] if scene.get("keys") else []
                    fast = src.pace.recording(t)[1] * pace
                    if fast >= 2:
                        labels.append(f"{fast:.0f}× speed")
                    if labels:
                        pills(frame, rect, labels, key_font)
                if i < FADE:
                    frame = Image.blend(last, frame, (i + 1) / (FADE + 1))
                ff.stdin.write(frame.tobytes())
                if i >= n - 1:
                    last = frame
            total += n
        stage.browser.close()
    ff.stdin.close()
    ff.wait()
    print(f"{total / FPS:5.1f} s  → {target}")
    if total / FPS > LIMIT:
        sys.exit(f"longer than {LIMIT:.0f} s")


if __name__ == "__main__":
    main()
