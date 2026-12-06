---
title: Web UI
layout: default
parent: Guides
nav_order: 2
---

# Web UI

> **Status: in progress.** You can change the moods of lights, wall switches, blinds and automations.

```bash
lox web serve      # open http://127.0.0.1:8480
```

The web UI works on phone and desktop:

- **Home**: the rooms, which lights are on, and what needs attention (smoke, stale air, devices with problems).
- **A room**: its lights, blinds and sensors, live.
- **A control**: what it does now, what switched it last, and what else can switch it. *Source* shows its Lox Logic.
- **Activity**: everything that switched, and what caused it.
- **Wall switches**: what each key does.
- **Automations**: what the house does by itself.
- **Devices**: which ones work and which do not.
- **Changes**: what you changed and have not saved, and the last saves.

## Changing moods

Open a light to change its moods. This needs a Lox Logic project in a git repository (see [Source](#source)).

1. Tap a mood and set its name, brightness and colors. Nothing happens in the house yet.
2. Tap **Review** to see all your changes, in words and as source.
3. Tap **Save**. lox uploads the project, as `lox config push` does, and restarts the program of the Miniserver.
   Then it commits the change, and pushes it if the branch has a remote.

**Undo** takes a save back, and is a save itself. It works until something else changes the same file.

Unsaved changes are in `web/draft.json` in the data directory. They survive a restart of lox.

A change that may be about doors, alarms, users or heating needs an extra yes.

Save refuses when the project has uncommitted changes. If the upload fails, the source stays as it was and you keep your changes.

## Changing wall switches

**Wall switches** lists the keys of the house and what they do, and so does each room. Tap a key to give it something
else to do: pick a light, blind or switch, and what happens to it. A key can do several things at once.

Some keys stay as they are:

- A connection drawn in Loxone Config is not in the source. Add it there first (`lox logic adopt`).
- What goes through logic (and, or, timers) changes in the source. lox shows where.
- The tiles of a Touch Pure Flex change in the source (`tiles`).

lox compiles every change and refuses it when anything else would change too.

## Changing blinds and lights

The page of a blind has its sun automatic and its run times. The page of a light has how long it stays on after motion,
and below which brightness motion counts. Tap one to change it.

Blinds often come from the same template. Then lox asks whether to change all of them or only this one. For only
this one, it adds a parameter to the template and leaves the others as they are.

A value that comes from logic changes in the source.

## Changing automations

**Automations** lists:

- The rules of the project (`rule`). Switch one on or off, change when it runs and what it does, delete it, or make a
  new one. A condition lox has no words for stays as it is.
- Rules made in the Loxone app. They change there.
- The times of schedules (`schedule`) and of daily pulses.

A rule can control lights, blinds and switches that the app shows. The first rule of a house must come from the app.

## Changes from outside

Somebody can also change the house in Loxone Config, in the app, or on another computer. lox looks for that when you
open **Changes**, when you tap **Check**, and before every save. Until you settle it, you cannot save.

| Changed | What lox does |
|:--------|:--------------|
| On the git server | Brings it in. Your unsaved changes go on top. |
| On the git server, in the same lines as yours | Asks: **Take over** their lines or **Keep mine** |
| In Loxone Config, where your project says nothing | **Take over** makes it part of the project |
| In Loxone Config, where your project says something else | Asks: **Take over** changes your source, **Keep mine** lets your next save overwrite the change |
| In the app, such as moods and automatic rules | Lists it. Load the project in Loxone Config, save it there, and check again |

**Take over** is only there when lox can write the change as source: moods, and titles and values of blocks outside
templates. lox asks once more before it overwrites something, and when a change may be about doors, alarms, users or
heating.

Two cases need git by hand:

- Both this computer and the git server have commits that the other lacks. lox forces nothing. Bring them together
  with `git pull --rebase` and `git push`.
- The project builds on a program file (`base` in `lox.toml`) that this computer lacks. lox gets it from the
  Miniserver if that still runs it. Otherwise, copy the file from the computer that saved last.

Users and access codes are not part of this. A save refuses when it would delete such a change.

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

**Source** shows the files on the left and the open file on the right. `Ctrl+P` finds a file, `Ctrl+Shift+F` searches
all of them. A click on a line number puts the line into the address, to link to it. Files with unsaved changes have a
dot.

## Activity

The Miniserver remembers about 20 events per control, and forgets them when its program restarts. `lox web serve`
records them while it runs and keeps 30 days in `web/activity.jsonl` in the data directory. Only you can read
the file. Door access events are left out.
