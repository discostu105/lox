# Promo video

One minute that shows the CLI, the TUI, the web UI, Lox Logic source and the assistant, for social posts.

```bash
scripts/demo-video/promo/make.sh
# → target/demo-video/promo/loxli-promo.mp4   1920×1080, 30 fps, under 60 s, no sound
```

Nothing in it comes from a real house. The CLI talks to the TUI's demo house, served as a Miniserver over HTTP
(`cargo test tui::demo::http::serve -- --ignored`). The web UI shows the web demo's house in English
(`LOX_DEMO_HOUSE=en cargo test web::tests::demo -- --ignored`). `make.sh` starts and stops both.

## The assistant

Without settings the assistant follows a script (`scripted` in `src/web/tests/ai.rs`). For a take with a real
model, set the same variables as `loxli web serve`:

```bash
export LOX_WEB_AI_URL=… LOX_WEB_AI_MODEL=… LOX_WEB_AI_KEY=…   # and LOX_WEB_AI_AUTH=bearer unless it is Bifrost
scripts/demo-video/promo/make.sh web compose
```

A real model takes its time and words its answer itself. The video shows the wait in two seconds, with a
`4× speed` label. Watch the take before you post it.

## Files

| File | Purpose |
|------|---------|
| `promo.toml` | The scenes in order: a card, a terminal session or a web clip, with its chapter |
| `cli.toml`, `tui.toml` | Storyboards of the terminal scenes, recorded by `../record.py` |
| `web.py` | Drives the web UI with Playwright and records what the browser draws, with a drawn pointer |
| `stage.html` | What is around a scene: caption, chapters, window or phone, and the two cards. It uses the web UI's colours and fonts |
| `compose.py` | Puts each scene into the stage, frame by frame, and pipes the frames to ffmpeg |
| `make.sh` | Runs it all. `make.sh web compose` repeats only those steps |

## Changing it

- **Captions and timing of a terminal scene**: its `.toml`. A step with `fit = 0.9` shows its wait in 0.9 s: use
  it where a command waits, as `loxli blind … pos 70` does until the blind is there.
- **A web scene**: its function in `web.py`. `c.click()` moves the pointer and clicks, `c.mark()` sets the
  caption, `with c.fit(2.0):` shortens a wait.
- **Order, cards, chapters**: `promo.toml`.
- `compose.py` fails if the video is longer than 60 s, and prints where each scene starts.

A terminal window is 1600×900 pixels. `cols`, `rows` and the scene's `font` must fit into it: 97×24 at size 26,
112×28 at size 23.

Needs: Python ≥ 3.11, [uv](https://docs.astral.sh/uv/), ffmpeg, fontconfig, JetBrains Mono, `jq`, and Chromium
for Playwright (`uv run --with playwright==1.65.3 playwright install chromium`).
