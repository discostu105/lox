---
title: Web UI
layout: default
parent: Guides
nav_order: 2
---

# Web UI

> **Status: view-only.** Changing the config in the browser is planned.

```bash
lox web serve      # open http://127.0.0.1:8480
```

The web UI works on phone and desktop:

- **Home**: the rooms, which lights are on, and what needs attention (smoke, stale air, devices with problems).
- **A room**: its lights, blinds and sensors, live.
- **A control**: what it does now, what switched it last, and what else can switch it. *Source* shows its Lox Logic.
- **Activity**: everything that switched, and what caused it.
- **Devices**: which ones work and which do not.

It only reads. It cannot switch anything or change the config.

## Opening it from your phone

Other devices need a password:

```bash
LOX_WEB_PASSWORD=… lox web serve --listen 0.0.0.0:8480
```

lox speaks plain HTTP. For anything beyond a trusted home network, put a reverse proxy with HTTPS in front of it,
and do not open it to the internet. Restarting lox logs everyone out.

## Source

In a directory with a `lox.toml`, or with `--project DIR`, the source is your project's files. Otherwise lox
downloads the program from the Miniserver and decompiles it.

## Activity

The Miniserver remembers about 20 events per control, and forgets them when its program restarts. `lox web serve`
records them while it runs and keeps 30 days in `web/activity.jsonl` in the data directory. Only you can read
the file. Door access events are left out.
