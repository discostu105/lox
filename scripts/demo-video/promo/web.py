#!/usr/bin/env python3
"""Record the web scenes of the promo video from the demo house.

Each scene becomes a clip: the frames the browser drew, as PNG files, and
clip.json with their times, the captions and the spans to shorten (waiting for
the assistant). A drawn pointer shows where the clicks go.

    uv run --with playwright scripts/demo-video/promo/web.py <url> <out-dir> [clip ...]
"""

import base64
import json
import shutil
import sys
import time
from contextlib import contextmanager
from pathlib import Path

from playwright.sync_api import sync_playwright

LIGHT = "21892800-0000-0065-ffff000000000001"

# The pointer: an arrow that glides to where the mouse goes, or a finger's
# circle on the phone. Runs in the page before the app.
POINTER = """
(() => {
  const touch = __TOUCH__
  const ease = 'transform .26s cubic-bezier(.3,.7,.2,1)'
  const add = () => {
    const p = document.createElement('div')
    const s = p.style
    s.position = 'fixed'
    s.left = s.top = '0'
    s.zIndex = '2147483647'
    s.pointerEvents = 'none'
    if (touch) {
      s.width = s.height = '46px'
      s.margin = '-23px 0 0 -23px'
      s.borderRadius = '50%'
      s.background = '#ffffff38'
      s.border = '2px solid #ffffffa0'
      s.opacity = '0'
      s.transition = ease + ', opacity .18s'
    } else {
      s.margin = '-3px 0 0 -6px'
      s.transition = ease
      p.innerHTML =
        '<svg width="26" height="26" viewBox="0 0 24 24"><path d="M5 2l14 11h-8l-4 8z" fill="#fff" stroke="#111" stroke-width="1.5" stroke-linejoin="round"/></svg>'
    }
    const at = JSON.parse(sessionStorage.getItem('pointer') || 'null') || [innerWidth / 2, innerHeight / 2]
    s.transform = `translate(${at[0]}px,${at[1]}px)`
    document.documentElement.appendChild(p)
    addEventListener('mousemove', (e) => {
      s.transform = `translate(${e.clientX}px,${e.clientY}px)`
      sessionStorage.setItem('pointer', JSON.stringify([e.clientX, e.clientY]))
    }, true)
    addEventListener('mousedown', (e) => {
      if (touch) s.opacity = '1'
      const r = document.createElement('div')
      const t = r.style
      t.position = 'fixed'
      t.left = e.clientX - 18 + 'px'
      t.top = e.clientY - 18 + 'px'
      t.width = t.height = '36px'
      t.borderRadius = '50%'
      t.border = '2px solid #8fdc78'
      t.zIndex = '2147483646'
      t.pointerEvents = 'none'
      document.documentElement.appendChild(r)
      r.animate([{ transform: 'scale(.3)', opacity: 1 }, { transform: 'scale(1.5)', opacity: 0 }], { duration: 380, easing: 'ease-out' })
        .finished.then(() => r.remove())
    }, true)
    addEventListener('mouseup', () => touch && setTimeout(() => (s.opacity = '0'), 220), true)
  }
  if (document.documentElement && document.readyState !== 'loading') add()
  else addEventListener('DOMContentLoaded', add)
})()
"""


class Clip:
    """One browser that records what it draws."""

    def __init__(self, pw, base, out, name, width, height, scale, touch=False):
        self.base = base
        self.dir = out / name
        shutil.rmtree(self.dir, ignore_errors=True)
        self.dir.mkdir(parents=True)
        # the scale factor of the whole browser: the screencast is in real pixels
        self.browser = pw.chromium.launch(args=[f"--force-device-scale-factor={scale}"])
        ctx = self.browser.new_context(viewport={"width": width, "height": height}, color_scheme="dark")
        ctx.add_init_script(POINTER.replace("__TOUCH__", "true" if touch else "false"))
        self.page = ctx.new_page()
        self.cdp = ctx.new_cdp_session(self.page)
        self.cdp.on("Page.screencastFrame", self._frame)
        self.frames, self.marks, self.fits = [], [], []
        self.t0 = None

    def _frame(self, ev):
        name = f"{len(self.frames):05}.png"
        (self.dir / name).write_bytes(base64.b64decode(ev["data"]))
        self.frames.append([round(max(ev["metadata"]["timestamp"] - self.t0, 0.0), 4), name])
        self.cdp.send("Page.screencastFrameAck", {"sessionId": ev["sessionId"]})

    def now(self):
        return round(time.time() - self.t0, 4)

    def open(self, path, caption):
        """Load a page and start recording."""
        self.page.goto(self.base + path)
        self.page.wait_for_timeout(1200)
        self.t0 = time.time()
        self.cdp.send("Page.startScreencast", {"format": "png", "everyNthFrame": 1})
        self.mark(caption)

    def mark(self, caption):
        self.marks.append([self.now(), caption])

    def wait(self, seconds):
        self.page.wait_for_timeout(seconds * 1000)

    def click(self, target, after=0.6):
        target = target.first
        target.scroll_into_view_if_needed()
        box = target.bounding_box()
        x, y = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
        self.page.mouse.move(x, y)
        self.wait(0.3)  # the pointer glides
        self.page.mouse.click(x, y)
        self.wait(after)

    def type(self, text, gap=0.018):
        self.page.keyboard.type(text, delay=gap * 1000)

    def scroll(self, dy, seconds=0.5):
        steps = max(1, int(seconds * 60))
        for _ in range(steps):
            self.page.mouse.wheel(0, dy / steps)
            self.page.wait_for_timeout(1000 / 60)

    @contextmanager
    def fit(self, seconds):
        """What happens inside takes at most this long in the video."""
        a = self.now()
        yield
        self.fits.append([a, self.now(), seconds])

    def link(self, href):
        """A link of the page, not of the sidebar."""
        return self.page.locator(f'main a[href="{href}"]')

    def finish(self):
        end = self.now()
        self.cdp.send("Page.stopScreencast")
        size = self.page.evaluate("[innerWidth, innerHeight]")
        (self.dir / "clip.json").write_text(json.dumps(
            {"viewport": size, "end": end, "frames": self.frames, "marks": self.marks, "fits": self.fits}))
        self.browser.close()
        print(f"{self.dir.name}: {end:.1f} s, {len(self.frames)} frames")


def phone(c):
    c.open("/", "A web app for the phone …")
    c.wait(0.5)
    c.click(c.link("/room/r1"), after=0.8)
    c.scroll(330, 0.5)
    c.wait(0.3)
    c.scroll(-330, 0.3)
    c.click(c.link(f"/control/{LIGHT}"), after=0.9)


def rooms(c):
    c.open("/", "… and the desktop")
    c.wait(0.4)
    c.click(c.link("/room/r1"), after=0.8)
    c.mark("Moods, wall switches, automations")
    c.click(c.link(f"/control/{LIGHT}"), after=0.9)
    nav = c.page.get_by_role("navigation", name="Main")
    c.click(nav.get_by_role("link", name="Wall switches"), after=0.8)
    c.click(nav.get_by_role("link", name="Automations"), after=0.8)


def source(c):
    # the page of the blinds, as blocks
    c.page.goto(c.base + "/room/r1/logic")
    page = c.page.locator("main a", has_text="Blinds").get_attribute("href")
    c.open(page, "The logic behind every room …")
    c.wait(1.0)
    c.mark("… is source code: Lox Logic")
    c.click(c.page.get_by_role("link", name="Source", exact=True).last, after=1.2)
    c.click(c.page.get_by_role("treeitem", name="lighting.loxl"), after=0.6)
    c.mark("Edit it in the browser")
    line = c.page.locator(".cm-line", has_text='"Movie"')
    box = line.bounding_box()
    x, y = box["x"] + 330, box["y"] + box["height"] / 2
    c.page.mouse.move(x, y)
    c.wait(0.3)
    c.page.mouse.click(x, y)
    c.page.keyboard.press("End")
    c.page.keyboard.press("Enter")
    c.type('"Dinner": AQ1 on, AQ2 rgb(100, 70, 30)', gap=0.025)
    c.wait(0.6)
    c.mark("Review, save: the Miniserver runs it")
    c.click(c.page.locator("a.draft"), after=1.1)
    c.click(c.page.get_by_role("button", name="Save"), after=0.0)
    with c.fit(1.6):
        c.page.get_by_text("The Miniserver runs your changes.").wait_for()
    c.wait(0.8)


def assistant(c):
    c.open("/room/r1", "Or just ask")
    c.wait(0.3)
    c.click(c.page.get_by_role("button", name="Assistant", exact=True), after=0.4)
    c.page.get_by_label("Message").click()
    c.type("Add a cosy mood for late evenings: warm and dim", gap=0.025)
    c.wait(0.2)
    c.click(c.page.get_by_role("button", name="Send"), after=0.1)
    chat = c.page.get_by_role("complementary", name="Assistant")
    apply = chat.get_by_role("button", name="Apply", exact=True)
    # a real model thinks for a while
    with c.fit(2.0):
        apply.wait_for(timeout=180_000)
    c.mark("It writes the change. You apply it.")
    c.wait(1.2)
    c.click(apply, after=0.0)
    with c.fit(1.5):
        # the whole text: a model's answer may say "applied" too
        chat.get_by_text("Applied", exact=True).wait_for(timeout=120_000)
    c.wait(1.0)


# name: (scene, width, height, scale, touch). Width × scale is the size in the video.
CLIPS = {
    "phone": (phone, 390, 844, 900 / 844, True),
    "rooms": (rooms, 1280, 720, 1.25, False),
    "source": (source, 1280, 720, 1.25, False),
    "assistant": (assistant, 1280, 720, 1.25, False),
}


def main():
    base, out, *names = sys.argv[1:]
    with sync_playwright() as pw:
        for name in names or CLIPS:
            scene, width, height, scale, touch = CLIPS[name]
            clip = Clip(pw, base, Path(out), name, width, height, scale, touch)
            scene(clip)
            clip.finish()


if __name__ == "__main__":
    main()
