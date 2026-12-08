#!/usr/bin/env bash
# Record and assemble the promo video. See README.md in this folder.
#   scripts/demo-video/promo/make.sh [cli] [tui] [web] [compose]
# Without arguments it does all four. Output: target/demo-video/promo/loxli-promo.mp4
set -euo pipefail
cd "$(dirname "$0")/../../.."
here=scripts/demo-video/promo
out=target/demo-video/promo
steps=" ${*:-cli tui web compose} "
mkdir -p "$out"
deps=(--with pyte==0.8.2 --with pillow==12.3.0 --with fonttools==4.66.0 --with playwright==1.65.3)

cargo build --release
export PATH="$PWD/target/release:$PATH"

# the two demo houses are ignored tests: run the test binary itself, to have a process to stop
if [[ $steps == *" cli "* || $steps == *" web "* ]]; then
    tests=$(cargo test --bin loxli --no-run --message-format=json |
        python3 -c 'import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])')
    pids=()
    trap 'kill "${pids[@]}" 2>/dev/null || true' EXIT
    LOX_DEMO_HOUR=12.5 LOX_DEMO_LISTEN=127.0.0.1:8491 \
        "$tests" tui::demo::http::serve --exact --ignored --nocapture >"$out/miniserver.log" 2>&1 &
    pids+=($!)
    # the assistant follows a script unless LOX_WEB_AI_URL, _MODEL and _KEY name a real one
    LOX_DEMO_HOUSE=en LOX_DEMO=ai LOX_DEMO_LISTEN=127.0.0.1:8490 \
        "$tests" web::tests::demo --exact --ignored --nocapture >"$out/web.log" 2>&1 &
    pids+=($!)
    for url in http://127.0.0.1:8491/dev/sps/state http://127.0.0.1:8490/; do
        for _ in $(seq 100); do
            curl -sf -o /dev/null "$url" && continue 2
            sleep 0.2
        done
        echo "no answer from $url, see $out/*.log" >&2
        exit 1
    done
fi

if [[ $steps == *" cli "* ]]; then
    python3 scripts/demo-video/record.py "$here/cli.toml" "$out/cli.cast"
fi
if [[ $steps == *" tui "* ]]; then
    python3 scripts/demo-video/record.py "$here/tui.toml" "$out/tui.cast"
fi
if [[ $steps == *" web "* ]]; then
    uv run -q "${deps[@]}" "$here/web.py" http://127.0.0.1:8490 "$out/web"
fi
if [[ $steps == *" compose "* ]]; then
    uv run -q "${deps[@]}" "$here/compose.py" "$here/promo.toml" "$out"
fi
