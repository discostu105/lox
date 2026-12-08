---
title: Getting Started
layout: default
nav_order: 2
---

# Getting Started
{: .no_toc }

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Requirements

- Loxone Miniserver Gen 1 or Gen 2, firmware 12.0+
- Network access to the Miniserver (local, VPN, or a DynDNS/port-forward)
- For `loxli log`: Admin user required
- **Platforms:** Windows (x86_64, ARM64), macOS (x86_64, Apple Silicon), Linux (x86_64, ARM64)

## Installation

### Windows (PowerShell)

One-liner — downloads the latest release and adds it to your PATH:

```powershell
irm https://raw.githubusercontent.com/discostu105/loxli/main/install.ps1 | iex
```

Or install manually: download `loxli-windows-x86_64.exe` from the [latest release](https://github.com/discostu105/loxli/releases/latest), rename to `loxli.exe`, and place it somewhere on your PATH (e.g. `C:\Users\<YOU>\AppData\Local\loxli\`).

### Homebrew (macOS / Linux)

```bash
brew tap discostu105/loxli https://github.com/discostu105/loxli
brew install discostu105/loxli/loxli
```

### Build from source (all platforms)

```bash
git clone https://github.com/discostu105/loxli
cd loxli
cargo build --release
```

The binary is at `target/release/loxli` (or `loxli.exe` on Windows). Copy it somewhere on your PATH.

**Build requirements:** Rust 1.91+. No OpenSSL needed.

---

## Setup

Configure your Miniserver connection:

```bash
loxli setup set --host https://192.168.1.100 --user USER --pass PASS
```

{: .tip }
Use a dedicated Miniserver user for `loxli` rather than your admin account; give it admin rights only if you need
`loxli log`, config download/push or firmware updates.

`--serial` (optional) names this Miniserver's folder in a [config repo](/loxli/guides/config-versioning), becomes its
OpenTelemetry `device.id`, and lets `loxli config push` refuse the wrong Miniserver. Certificate checks are off by
default (Miniservers use self-signed certs); `--verify-ssl` turns them on.

Verify the connection:

```bash
loxli status
```

Config is stored at:
- **macOS/Linux:** `~/.lox/config.yaml`
- **Windows:** `C:\Users\<YOU>\.lox\config.yaml`

### Environment variables

All config fields can be overridden via environment variables:

```bash
LOX_HOST=https://192.168.1.100 LOX_USER=admin LOX_PASS=secret loxli status
```

| Variable | Config field |
|:---------|:-------------|
| `LOX_HOST` | `host` |
| `LOX_USER` | `user` |
| `LOX_PASS` | `pass` |
| `LOX_SERIAL` | `serial` |
| `LOX_VISU_PASSWORD` | the visualization password itself, for secured controls (or `visu_password_file`) |
| `LOX_MCP_PROFILE` | `mcp_profile`, the [MCP profile](/loxli/guides/ai-agents#profiles) of `loxli mcp serve` |

---

## First commands

```bash
loxli rooms                              # what's there
loxli ls -r Wohnzimmer                   # controls in a room (-t type, -c category)
loxli get "Licht Wohnzimmer"             # live state of one control
loxli on "Licht Wohnzimmer"              # act on it
loxli --dry-run blind "Süd" pos 50       # see what would be sent, without sending
loxli tui                                # or browse everything live
```

Names are case-insensitive substrings: `loxli on wohnz` works if only one control matches. When several do,
`loxli` lists them; pick one with `-r <room>`, `"Name [Room]"` or the UUID.

Every command takes `-o json` for scripts (`loxli ls -o json | jq '.[].name'`) and exits non-zero on errors.

---

## Multiple Miniservers

Manage multiple Miniserver connections with named contexts (similar to `kubectl config use-context`):

```bash
loxli ctx add home --host https://192.168.1.100 --user admin --pass secret
loxli ctx add office --host https://10.0.0.50 --user admin --pass secret
loxli ctx use home              # switch active context
loxli ctx home                  # shortcut for `loxli ctx use home`
loxli --ctx office status       # one-off command against a different context
```

Existing single-Miniserver configs continue to work. Use `loxli ctx migrate` to convert a flat config to a named context when you're ready.

See the [Context Management](https://github.com/discostu105/loxli/blob/main/COMMANDS.md#context-management) reference for all options.

---

## Aliases

Add short names for frequently-used controls:

```bash
loxli alias add wz "1d8af56e-036e-e9ad-ffffed57184a04d2"
loxli alias add kueche "20236c09-0055-6e94-ffffed57184a04d2"
loxli alias ls
```

Then use them directly:

```bash
loxli on wz
loxli off kueche
```

Aliases are stored in `~/.lox/config.yaml`:

```yaml
host: https://192.168.1.100
user: admin
pass: secret
aliases:
  wz: "1d8af56e-036e-e9ad-ffffed57184a04d2"
  kueche: "20236c09-0055-6e94-ffffed57184a04d2"
```

---

## Shell completions

**Homebrew** installs completions automatically.

**Manual install** (auto-detects your shell):

```bash
loxli completions --install
```

Or generate to stdout for custom setups:

```bash
loxli completions bash
loxli completions zsh
loxli completions fish
loxli completions powershell
```

Manual installation paths:

```bash
# Bash
loxli completions bash > /etc/bash_completion.d/loxli

# Zsh
loxli completions zsh > ~/.zfunc/_loxli

# Fish
loxli completions fish > ~/.config/fish/completions/loxli.fish
```

**PowerShell** — add this to your `$PROFILE`:

```powershell
loxli completions powershell | Out-String | Invoke-Expression
```

---

## Token authentication

Live connections (`loxli stream`, `loxli tui`, `loxli otel`, `loxli light moods`) log in over WebSocket with a token,
which `loxli` requests on first use, saves, and reuses while it is valid (~20 days). To manage it yourself:

```bash
loxli token fetch    # acquire and save token
loxli token info     # check token status
loxli token refresh  # extend validity
```

Plain HTTP commands keep using Basic Auth. See [Token auth](https://github.com/discostu105/loxli/blob/main/COMMANDS.md#token-auth) for all token
commands.

---

## Discover Miniservers

Find Miniservers on your local network:

```bash
loxli discover
loxli discover --timeout 5
```

---

## Next steps

- Browse the [Command Reference](/loxli/commands/) for all available commands
- Explore your house in the [Terminal UI](/loxli/guides/tui)
- Learn about [Scenes](/loxli/guides/scenes) for multi-step automation
- Set up [Config Versioning](/loxli/guides/config-versioning) for GitOps backups
- Manage logic as text with [Config as Code](/loxli/guides/config-as-code)
- Integrate with [AI Agents](/loxli/guides/ai-agents)
- Export data with [OpenTelemetry](/loxli/guides/opentelemetry)
