---
title: Config Versioning
layout: default
parent: Guides
nav_order: 4
---

# Config Versioning (GitOps)
{: .no_toc }

Track Miniserver configuration changes in a git repository with automated backups and semantic diffs.
{: .fs-5 .fw-300 }

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Overview

The `loxli config` commands let you version-control your Miniserver configuration using git. Each pull downloads the config via FTP, decompresses the proprietary LoxCC format to XML, generates a semantic diff, and commits with a meaningful message.

## Setup

Initialize a git repository for config tracking:

```bash
loxli config init ~/loxone-config
```

This creates a git repository where configs will be stored, one subdirectory per Miniserver (its `serial`, or the
host name when no serial is set). `loxli config pull` uses the active context; run it once per context
(`loxli --ctx office config pull`) for several Miniservers.

## Pull workflow

Download the current config, diff against the previous version, and commit:

```bash
loxli config pull
```

The pull workflow:
1. Download config ZIP via FTP
2. Decompress LoxCC format to XML
3. Diff the logic against the previous snapshot: blocks, parameters and wires, page by page
4. Commit with a meaningful message

Example commit message:

```
[504F94AABBCC] Config backup 2026-03-08 18:22:56 (v42)

= 1 added · 1 renamed · 1 parameter · wires +1 −0

# Garage
+ block  Garage light (Switch)
~ rename Licht EG → Licht Erdgeschoss
~ param  Garage door · Runtime  20 s → 25 s
+ wire   Motion Garage.Q → Garage light.Tg
```

Hardware references are folded away (a wire runs from the motion sensor to the light, not to an
input ref), re-placed refs and moved blocks are no change at all, and saves that only touch the
layout say "No logic changes (layout or metadata only)." Long diffs are capped in the message;
`loxli config diff` shows the whole thing.

## View history

```bash
loxli config log                  # show change history
loxli config log -c 5             # last 5 entries
```

## Restore a previous version

```bash
loxli config log                            # find the commit
loxli config diff abc123 HEAD               # what you would undo
loxli config restore abc123 --force         # upload it as sps_new.zip
loxli reboot --yes                          # the Miniserver loads it on start
```

This uploads the original backup ZIP from git history. No recompression: it is the exact file that was downloaded.

{: .warning }
Restoring a config replaces the live program and deletes the Miniserver's custom changes (what the app changed and
Loxone Config has not saved: light moods, timers, autopilot rules). `restore` lists them first.

## Automated backups

For nightly cron-based backups:

```bash
# Crontab entry
0 2 * * * /usr/local/bin/loxli config pull --quiet
```

The `--quiet` flag suppresses output unless there's an error.

### Push to a remote repository

Pair `loxli config pull` with `git push` to keep a remote backup on GitHub:

```bash
0 2 * * * cd ~/loxone-config && /usr/local/bin/loxli config pull --quiet && git push
```

### Kubernetes CronJob

Run config backups as a Kubernetes CronJob that pushes changes to a GitHub repository. This is useful when you already run a k8s cluster (e.g., for `loxli otel serve`).

{: .note }
The `ghcr.io/discostu105/loxli` Docker image is a scratch image (no shell). The CronJob uses `alpine` and downloads the `loxli` binary at runtime.

**Prerequisites:**

1. A GitHub repository for config history
2. A GitHub PAT with **Contents read/write** scope
3. A PersistentVolumeClaim for the git repo (survives between runs)

**Secrets:**

```bash
# Miniserver credentials (reuse from loxli otel if already deployed)
kubectl create secret generic lox-config \
  --from-file=config.yaml=/path/to/your/config.yaml

# GitHub PAT
kubectl create secret generic loxone-config-backup-github \
  --from-literal=token=ghp_your_token_here
```

**Deploy:**

```bash
kubectl apply -f k8s/config-backup-cronjob.yaml
```

The CronJob ([`k8s/config-backup-cronjob.yaml`](https://github.com/discostu105/loxli/blob/main/k8s/config-backup-cronjob.yaml)):
- Runs every 6 hours (configurable via `schedule`)
- Downloads config, diffs the logic, commits (no-op if unchanged)
- Pushes to your GitHub remote
- Works on both `amd64` and `arm64` nodes

**Manual trigger:**

```bash
kubectl create job --from=cronjob/loxone-config-backup loxone-config-backup-manual
```

## Inspecting snapshots

Every snapshot in the repository can be inspected and compared:

```bash
loxli config diff                           # the last change
loxli config diff v271                      # from version 271 to the newest config
loxli config diff 2026-08-25 HEAD           # by save date, commit, version — or two files
loxli config diff a1b2c3d..e4f5a6b          # a range of commits
loxli config show --at v271                 # the logic pages of an old snapshot
loxli config show -p Garage --at v271       # a page as Lox Logic source
loxli config wiring "Garage light" --at v271 --trace up   # its wiring back then
loxli config history "Garage light"         # every snapshot that changed this block
loxli config lint                           # dead blocks, unwired inputs and motors, duplicate names
```

Snapshots are named by commit (`a1b2c3d`, `HEAD~2`, `<hash>^`), Loxone Config version (`v271`) or save date
(`2026-08-25`). Without `--at`, `show`/`wiring`/`find`/`lint` read the repo's working copy (or `loxli tui`'s cached
download); `--download` fetches the live config first (read-only).

```bash
# Why is this light on? Everything upstream, with devices and rooms
loxli config wiring "Licht Gang" --trace up --depth 6
```

In `loxli tui`, *System › Config* lists the snapshots with their diffs: `⏎` browses a snapshot (pages,
blocks, Lox Logic source, `/` search, `⏎` on a block opens its wiring at that snapshot), `m` marks a commit
to compare any two, and `w` on a diff line opens that block's wiring.

## Changing the config from git

`loxli config pull` only records what others changed. To make the change yourself as reviewed text and deploy it
verified, see [Config as Code](config-as-code).

## Config inspection

You can also download and inspect configs without git versioning:

```bash
loxli config download                       # download ZIP
loxli config download --extract             # download + decompress
loxli config ls                             # list configs on Miniserver
loxli config extract config.zip             # decompress to XML
loxli config users file.Loxone              # list user accounts
loxli config devices file.Loxone            # list hardware devices
loxli config diff old.Loxone new.Loxone     # compare two configs (.Loxone or backup ZIP)
loxli config wiring "Licht" --file config.zip   # any of the logic views on a file
```
