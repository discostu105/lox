# loxli — Loxone Miniserver CLI

[![CI](https://github.com/discostu105/loxli/actions/workflows/ci.yml/badge.svg)](https://github.com/discostu105/loxli/actions/workflows/ci.yml)
[![Release](https://github.com/discostu105/loxli/actions/workflows/release.yml/badge.svg)](https://github.com/discostu105/loxli/actions/workflows/release.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.91%2B-orange.svg?logo=rust)](https://www.rust-lang.org/)
[![codecov](https://codecov.io/gh/discostu105/loxli/branch/main/graph/badge.svg)](https://codecov.io/gh/discostu105/loxli)

`loxli` controls, monitors and manages a [Loxone](https://www.loxone.com) Miniserver from the terminal.
It talks to the Miniserver directly over your local network, without a cloud service. It is one binary for
Windows, macOS and Linux.

The Loxone app is made for tapping on a phone. `loxli` covers what it can't: scripts, cron jobs, headless
machines, AI agents, and treating the Miniserver config like source code.

```bash
loxli on "Licht Wohnzimmer"                        # switch a light
loxli blind "Beschattung Süd" pos 70               # move a blind
loxli get "Temperatur [Schlafzimmer]"              # read a sensor
loxli if "Temperatur Außen" gt 28 && loxli blind "Beschattung Süd" pos 70
loxli tui                                          # live terminal UI
loxli web serve                                    # web UI for phone and desktop
```

## What it can do

| | |
|---|---|
| **Control** | Lights, moods, dimmers, colors, blinds, gates, thermostats, alarms, door locks, intercoms, wallboxes, virtual inputs, scenes. Controls are found by name, no UUIDs. |
| **Monitor** | Sensors, energy meters and the energy flow (PV, grid, battery), statistics, device health (batteries, signal, offline devices), a real-time state stream, OpenTelemetry export. |
| **Terminal UI** | `loxli tui`: a full-screen live view of the house, with rooms, events, energy flow, system stats and the config wiring behind each control. |
| **AI agents** | JSON output and exit codes on every command, `--dry-run`, a command schema, and an MCP server (`loxli mcp serve`) for Claude, ChatGPT, Cursor and others. |
| **Config versioning** | Download the Miniserver config into git on a schedule, with commit messages that list the logic that changed. Diff, inspect and restore any version. |
| **Config as code** | Write logic in `.loxl` text files, review it in a pull request, compile it into the config and deploy it with a verified upload. |
| **Access** | NFC tags and access codes for users, the door access log, and *why can't this user open the door?* |

## Contents

- [Install](#install) · [Setup](#setup)
- [Controlling the home](#controlling-the-home) · [Terminal UI](#terminal-ui) · [AI agents and MCP](#ai-agents-and-mcp)
- [Config versioning](#config-versioning-gitops) · [Config as code](#config-as-code-lox-logic)
- [Configuration reference](#configuration-reference) · [Requirements](#requirements)
- [Documentation](#documentation) · [Architecture](#architecture) · [Related projects](#related-projects) · [Status](#status) · [License](#license)

---

## Install

**Homebrew (macOS, Linux)**
```bash
brew tap discostu105/loxli https://github.com/discostu105/loxli
brew install discostu105/loxli/loxli
```

**Windows (PowerShell)**
```powershell
irm https://raw.githubusercontent.com/discostu105/loxli/main/install.ps1 | iex
```
This puts the latest release in `%LOCALAPPDATA%\loxli` and adds it to your PATH. To install by hand, download
`loxli-windows-x86_64.exe` from the [latest release](https://github.com/discostu105/loxli/releases/latest), rename it
to `loxli.exe` and put it on your PATH.

**From source** (Rust 1.91+, no OpenSSL needed)
```bash
git clone https://github.com/discostu105/loxli
cd loxli
cargo build --release      # → target/release/loxli
```

## Setup

```bash
loxli setup set --host https://192.168.1.100 --user USER --pass PASS
loxli status                 # check the connection
loxli ls                     # list the controls loxli can see
```

To keep the password out of your shell history and the process list, use `LOX_PASS` instead of `--pass`:
`read -rs LOX_PASS && export LOX_PASS`. More options (several Miniservers, aliases, completions) are under
[Configuration reference](#configuration-reference).

---

## Controlling the home

Names are matched as case-insensitive substrings. When a name matches several controls, add the room with
`--room` or as `"Name [Room]"`.

```bash
loxli ls -t Jalousie -r "EG"                 # filter by type, room, category
loxli get "Temperatur" --room "Schlafzimmer" # read a control's state
loxli on "Licht Wohnzimmer"                  # on / off
loxli light mood "Wohnzimmer" plus           # next light mood
loxli thermostat "Heizung" temp 22.5         # set the temperature
loxli alarm "Alarmanlage" arm                # arm the alarm
loxli sensors --type door-window             # open windows and doors
loxli energy                                 # energy meters
loxli energy flow                            # PV, consumption, grid import/export, battery
loxli energy --top 5                         # the meters drawing the most power
loxli health --problems                      # low batteries, weak signal, offline devices
loxli hw status --problems                   # devices missing, offline, replaced or not in the program
loxli hw search air                          # find Air devices in learn mode (pairs nothing)
loxli run abend                              # run a scene
loxli stream --room "Kitchen" -o json        # state changes as they happen
loxli otel serve --endpoint http://…         # push metrics, logs and traces via OTLP
```

| Control type | Commands |
|------|----------|
| `LightControllerV2` | `on`, `off`, `light mood <name> plus/minus/off/<id>`, `light moods <name>` |
| `Jalousie` / `CentralJalousie` | `blind <name> up/down/stop/shade/pos <0-100>` |
| `Switch` / `Pushbutton` | `on`, `off`, `input pulse` |
| `Dimmer` | `light dim <name> <0-100>` |
| `ColorPickerV2` | `light color <name> "#RRGGBB"` / `"hsv(h,s,v)"` / `"temp(brightness,kelvin)"` |
| `Gate` / `CentralGate` | `gate <name> open/close/stop` |
| `IRoomControllerV2` | `thermostat <name> temp <°C>` / `mode <auto…>` / `override <°C> [min]` |
| `Alarm` | `alarm <name> arm/arm-home/disarm/quit` |
| Door lock, intercom, wallbox | `door … lock/unlock/open`, `intercom … answer/hangup/open`, `charger … start/stop/pause` |
| Analog / virtual inputs | `input set <name> <value>` |
| Sensors, meters | `get`, `sensors`, `energy`, `history` (read-only) |
| Any | `send <name> <raw-command>`, `lock`, `unlock` |

**Scenes** are YAML files in `~/.lox/scenes/`, run with `loxli run <name>`:

```yaml
# ~/.lox/scenes/abend.yaml
name: Abend
steps:
  - control: "Lichtsteuerung Wohnzimmer"
    cmd: on
  - control: "Beschattung Südseite"
    cmd: "pos 70"
  - control: "LED Küche"
    cmd: off
    delay_ms: 500
```

**Users and door access**

```bash
loxli access check alice                 # why alice may (not) open the NFC Code Touch
loxli access log "Code Touch"            # who opened when, denied attempts
loxli access learn "Code Touch" --user alice --name "alice phone"  # read an NFC tag, pair it
loxli user code set alice                # new access code (hidden prompt)
```

Every command and flag is in **[COMMANDS.md](COMMANDS.md)**.

---

## Terminal UI

`loxli tui` is a full-screen, keyboard-driven live view of your installation, like btop for your house.

![loxli tui --demo: rooms, controls, charts, wiring, palette, events, energy flow, system, logs, config history](docs/media/lox-tui-demo.gif)

<sub>Recorded from `loxli tui --demo` with [scripts/demo-video](scripts/demo-video/). No Miniserver needed.</sub>

```bash
loxli tui                 # connect to the current context
loxli tui --demo          # a synthetic demo house
loxli tui --read-only     # wall display: look, don't touch
```

- **Home**: room cards, what needs attention (open windows, low batteries, offline devices), pinned controls, a live feed
- **Rooms**: every control with its live value; `␣` toggles, `+`/`-` dims, `=` sets a value, `m` picks a mood, `a` shows all actions
- **Events**: every state change as it happens, filterable, with what happened just before
- **Energy**: animated PV / home / grid / battery flow, meters, today's curve
- **System**: CPU, heap, devices, CAN bus and LAN, the Miniserver log, and config history with logic diffs
  (`⏎` browses a snapshot, `m` compares two commits, `w` opens a changed block's wiring)
- **Sites**: all your Miniservers at a glance; switch live
- **Wiring** (`w`): the config program around a control with live values on the wires, to answer *why is this
  light on?* `t` traces the path to the sensors or actuators, `H` shows the block's history
- **History** (`c`): a control's statistics over 6 h to a year, with period compare, a cursor and extra series

`:` opens a fuzzy palette for rooms, controls, scenes and any `loxli` command, `?` lists the keys, and `y` copies
the equivalent `loxli` command. Doors, alarms, gates and controls on your `confirm:` list ask before acting;
reboot and update ask you to type the context name. All keys and flags:
[COMMANDS.md](COMMANDS.md#terminal-ui).

---

## Web UI

```bash
loxli web serve           # open http://127.0.0.1:8480
```

Rooms, live values, what switched and why, and the source behind every control, on the phone too. Change the moods of your lights there.
Password and other devices: [web guide](docs/guides/web.md).

---

## AI agents and MCP

Every command exits `0` on success and non-zero on error, and `-o json` gives structured output (errors too,
as JSON envelopes with error codes). An agent with a shell tool can discover the house and act on it without
a custom integration:

```bash
loxli schema -o json                    # discover the commands
loxli ls -o json                        # discover the controls
loxli --dry-run on "Licht" -o json      # preview before executing
loxli --trace-id "run-42" on "Licht"    # execute, correlated in the logs
loxli health --problems -o json         # check device health
```

`--non-interactive` fails instead of prompting (implied by `-o json`).

**MCP server.** Clients that speak the [Model Context Protocol](https://modelcontextprotocol.io) (Claude
Desktop, Claude Code, ChatGPT, Cursor, …) can launch `loxli mcp serve`. It exposes typed tools over stdio:
rooms, controls, live state, switches, blinds, lights, climate, scenes, the config wiring behind a control (with live values on the wires),
door access, learning NFC tags and setting access codes, and read-only config-as-code tools (check, diff, drift,
compile into a scratch directory, a push dry run). Doors, gates, the alarm, every change to users and
any control on your `confirm:` list ask you to confirm in the client before anything is sent. A profile
(`--profile no-access-control`) removes doors, gates, the alarm and user changes from the server altogether.

```bash
loxli mcp config                           # print a ready-to-paste client config
claude mcp add loxone -- loxli mcp serve   # Claude Code
loxli mcp tools                            # the tools a client will see
```

Tool list and safety model: [AI agent guide](docs/guides/ai-agents.md#mcp-server).

---

## Config versioning (GitOps)

Keep the Miniserver configuration in a git repository, with one commit per change:

```bash
loxli config init ~/loxone-config               # one-time setup
loxli config pull                               # download, diff, commit (--quiet for cron)
loxli config log                                # history
loxli config restore abc123 --force && loxli reboot --yes   # back to an old version
```

Each pull downloads the config over FTP, decompresses Loxone's LoxCC format to XML, diffs the logic (blocks,
parameters and wires, per page) against the previous snapshot and writes it into the commit message:

```
[504F94AABBCC] Config backup 2026-03-08 18:22:56 (v42)

= 1 added · 1 parameter · wires +1 −0

# Garage
+ block  Garage light (Switch)
~ param  Garage door · Runtime  20 s → 25 s
+ wire   Motion Garage.Q → Garage light.Tg
```

Every snapshot stays inspectable:

```bash
loxli config diff v271                   # what changed in the logic since version 271
loxli config wiring "Licht" --trace up   # what drives this light, back to the sensors
loxli config show -p Wohnzimmer          # a logic page as Lox Logic source
loxli config find bewegung               # search blocks by name, type, device, room
loxli config lint                        # dead blocks, unwired inputs and motors, duplicate names
loxli config history "Licht"             # how one block changed over time
```

`--at v42` runs `show`, `wiring`, `find` and `lint` on an old snapshot. Each Miniserver gets its own
subdirectory (by serial number). A restore uploads the original backup ZIP from git as `sps_new.zip`, without
recompressing it, and the Miniserver loads it on its next start.

Guide: [Config versioning](docs/guides/config-versioning.md).

---

## Config as code (Lox Logic)

Write Miniserver logic as text, review it in a pull request, and compile it into the real config:

```text
temp_hoch = GreaterEqual("Temp über 28", In1: aussentemp, In2: 28)
extern jal_sued = AutoJalousie(title: "Beschattung Süd", AutoShade: temp_hoch and sonne)
```

- `loxli logic compile` writes the same XML Loxone Config would have written, and pins every UUID it creates in a
  lockfile, so the next compile changes only what you changed.
- Everything the source doesn't manage (hardware, rooms, visualization, other logic) passes through byte for
  byte. `loxli logic diff` shows it.
- `loxli logic drift` tells you when Loxone Config or the app changed the config since.
- `loxli logic coverage` shows how much of the config the source owns.
- `loxli config push --force` deploys a project: drift check, compile against the live config, a check for user
  changes the upload would discard, byte-exact upload, restart, and a download that confirms the Miniserver
  runs the compiled file. It refuses when the rules changed in the app since the last push.
- `loxli config sync` checks that source, lock and the live config agree.
- `loxli config merge` takes over automatic rules edited in the app into the source, so the next push keeps them.
- `loxli logic lsp` is a language server for your editor.
- `loxli logic templates` ships tested templates for common automations, and `loxli logic types --search` says what
  each block type is for.

```bash
loxli config download --extract --save-as base.zip   # the deployed config → base.Loxone
loxli logic adopt base.Loxone --out-dir pages --out-lock logic.lock.json   # take over existing blocks
$EDITOR pages/*.loxl                                # with base, module and lock in lox.toml:
loxli logic compile && loxli config diff base.Loxone out.Loxone
loxli config push --force                             # deploy, verified
```

Walkthrough: [Config as Code guide](docs/guides/config-as-code.md). Reference:
[COMMANDS.md](COMMANDS.md#config-as-code-lox-logic) and the [Lox Logic docs](crates/loxone-config/README.md).

The toolchain is the [`loxone-config`](crates/loxone-config) crate in this repository, a library without network
access (also on [crates.io](https://crates.io/crates/loxone-config)). Its CLI is the `loxl` binary. `loxli` uses it for
`loxli logic`, the logic diffs, the TUI's Wiring view and `loxli config show/wiring/find/lint/history`.

---

## Configuration reference

The config lives in `~/.lox/config.yaml` (Windows: `C:\Users\<YOU>\.lox\config.yaml`). `--serial` in
`loxli setup set` is optional: it names the Miniserver's folder in the config repo and its OpenTelemetry
`device.id`.

**Several Miniservers**: named contexts.

```bash
loxli ctx add home --host https://192.168.1.100 --user admin --pass secret
loxli ctx add office --host https://10.0.0.50 --user admin --pass secret
loxli ctx use home              # switch the active context
loxli --ctx office status       # one command against another context
```

**Aliases**: short names for controls you use often.

```yaml
host: https://192.168.1.100
user: admin
pass: secret
aliases:
  wz: "1d8af56e-036e-e9ad-ffffed57184a04d2"     # Lichtsteuerung Wohnzimmer
  kueche: "20236c09-0055-6e94-ffffed57184a04d2" # Licht Küche Insel
```

Then `loxli on wz`, `loxli off kueche`.

**Shell completions**: Homebrew installs them. Otherwise run `loxli completions --install` (detects your
shell), or print them with `loxli completions bash|zsh|fish|powershell`. For PowerShell, add this to `$PROFILE`:

```powershell
loxli completions powershell | Out-String | Invoke-Expression
```

**Files**

```
~/.lox/
  config.yaml          # host, credentials, aliases, confirm: list, MCP profiles (one Miniserver or named contexts)
  tui.yaml             # loxli tui preferences
  contexts/<name>/     # per context (a single-Miniserver config keeps these directly in ~/.lox/)
    cache/structure.json   # LoxApp3.json (24 h TTL, ~150 KB)
    token.json         # token auth (optional)
    scenes/*.yaml      # your scenes
```

**Caching**: the structure file (`LoxApp3.json`) is cached for 24 h. Run `loxli cache refresh` after you change
the config in Loxone Config.

| Operation | Cold cache | Warm cache |
|-----------|------|------|
| `loxli on "Licht"`, `loxli ls` | ~1.2 s | ~80 ms |
| `loxli ls --values` | ~1.2 s + one request per control | one request per control |
| `loxli status` | ~120 ms | ~120 ms |

---

## Requirements

- Loxone Miniserver Gen 1 or Gen 2, firmware 12.0+
- Network access to the Miniserver (local, or DynDNS)
- An admin user for `loxli log`
- Windows (x86_64, ARM64), macOS (x86_64, Apple Silicon), Linux (x86_64, ARM64)

TLS uses rustls. The Miniserver's self-signed certificate is accepted unless you set `verify_ssl: true`.

## Documentation

- [COMMANDS.md](COMMANDS.md): every command and flag
- [Getting started](docs/getting-started.md)
- Guides: [AI agents](docs/guides/ai-agents.md), [Terminal UI](docs/guides/tui.md), [Web UI](docs/guides/web.md),
  [Config versioning](docs/guides/config-versioning.md), [Config as code](docs/guides/config-as-code.md),
  [Scenes](docs/guides/scenes.md), [OpenTelemetry](docs/guides/opentelemetry.md)
- [Architecture](docs/architecture.md) and [contributing](docs/contributing.md)
- The docs as a website: [discostu105.github.io/loxli](https://discostu105.github.io/loxli)

---

## Architecture

![loxli architecture: five front-ends call a shared core, which uses the loxone-client and loxone-config crates to reach the Miniserver and the Lox Logic project](docs/media/architecture.png)

Every front-end calls the same shared core. The details are in [docs/architecture.md](docs/architecture.md).

---

## Rust libraries

The parts of loxli that other Rust projects can use are published as crates:

- **[loxone-client](crates/loxone-client)** ([crates.io](https://crates.io/crates/loxone-client)): talks to a
  Miniserver: the HTTP API, token auth, the WebSocket state stream, FTP backups, statistics.
- **[loxone-config](crates/loxone-config)** ([crates.io](https://crates.io/crates/loxone-config)): the program file: the lossless `.Loxone`
  model, backup ZIPs, the `.loxl` language, semantic diff. No network access.

---

## Related projects

- **[eisber/lox-cli](https://github.com/eisber/lox-cli)**: a separate project by Markus Cozowicz, based on an
  earlier version of loxli. Its own code is AGPL-3.0 or commercial. It edits a config differently:
  - An AI agent builds the logic one command per step (`lox config add`, `set-param`, `wire-connector`), and
    lox-cli writes each step straight into the `.Loxone` XML.
  - It tests the result in an offline simulator, `lox sim`.
  - loxli instead keeps the logic as `.loxl` source and compiles it with pinned UUIDs. Everything the source
    doesn't own stays byte for byte, and loxli verifies the result on the Miniserver after the upload.

  The projects share no code. `loxl test` runs its scenarios in its own simulator, and `--lox <path>` runs them
  in lox-cli's `lox sim` instead. Homebrew also links loxli as `lox`, the name of lox-cli's binary, so remove that link if you
  install both.

## Status

This project is an experiment. Expect rough edges: not every Miniserver configuration has been tested.
Contributions are welcome.

**Use at your own risk.** Commands that change your Miniserver (`config upload`, `config push`, `reboot`,
`update`, …) affect your live system. Keep a backup.

## License

Licensed under the [Apache License 2.0](LICENSE).
