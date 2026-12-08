---
title: Web UI
layout: default
parent: Guides
nav_order: 2
---

# Web UI

> **Status: in progress.** You can change the moods of lights, wall switches, blinds and automations, edit the source,
> and ask the assistant for anything else.

```bash
loxli web serve      # open http://127.0.0.1:8480
```

The web UI works on phone and desktop:

- **Home**: the rooms, which lights are on, and what needs attention (smoke, stale air, devices with problems).
- **A room**: its lights, blinds and sensors, live, and its devices.
- **A control**: what it does now, what switched it last, and what else can switch it. From there you get to the key,
  automation or settings, to change them.
- **Activity**: everything that switched, and what caused it.
- **Wall switches**: what each key does.
- **Automations**: what the house does by itself.
- **Devices**: which ones work and which do not. A device shows what it switches and what uses its sensors. *Make it
  flash* helps to find it. That needs a user with the rights Device management and Expert mode.
- **Logic**: the pages of Loxone Config, to look at. Tap a block to see its wires and settings. A wire lights up
  when its value is on, as far as the app shows that value. Your unsaved changes are marked.
- **Changes**: what you changed and have not saved, and the last saves. *Source* compares all changed files with what
  they were. F7 goes to the next change.

At the top, *Control*, *Logic* and *Source* show the same thing in another way: as you use it, on its page of Loxone
Config, or as Lox Logic. Select another block, or put the cursor somewhere else in the source, and they follow. For a
room, they show its controls, its pages and its files.

The search at the bottom finds rooms, controls, devices, blocks, pages and lines of source. What you changed and have not saved
has a dot. **Changes** links to its block and its lines.

## Changing moods

Open a light to change its moods. This needs a Lox Logic project in a git repository (see [Source](#source)).

1. Tap a mood and set its name, brightness and colors. Nothing happens in the house yet, unless you turn on
   **Try it on the lamps**.
2. Tap **Review** to see all your changes, in words and as source.
3. Tap **Save**. loxli uploads the project, as `loxli config push` does, and restarts the program of the Miniserver.
   Then it commits the change, and pushes it if the branch has a remote.

With **Try it on the lamps**, the real lamps follow what you set. They go back when you close the mood, or when loxli
has not heard from your phone for 45 seconds. If somebody switches the light meanwhile, it stays as they want it.

**Undo** takes a save back, and is a save itself. It works until something else changes the same file.

Unsaved changes are in `web/draft.json` in the data directory. They survive a restart of loxli.

When a change may be about doors, alarms, users or heating, **Save** asks once more.

Save refuses when the project has uncommitted changes. If the upload fails, the source stays as it was and you keep your changes.

## Changing wall switches

**Wall switches** lists the keys of the house and what they do, and so does each room. Tap a key to give it something
else to do: pick a light, blind or switch, and what happens to it. A key can do several things at once.

Some keys stay as they are:

- A connection drawn in Loxone Config is not in the source. Add it there first (`loxli logic adopt`).
- What goes through logic (and, or, timers) changes in the source. loxli shows where.
- The tiles of a Touch Pure Flex change in the source (`tiles`).

loxli compiles every change and refuses it when anything else would change too.

## Changing blinds and lights

The page of a blind has its sun automatic and its run times. The page of a light has how long it stays on after motion,
and below which brightness motion counts. Tap one to change it.

Blinds often come from the same template. Then loxli asks whether to change all of them or only this one. For only
this one, it adds a parameter to the template and leaves the others as they are.

A value that comes from logic changes in the source.

## Changing automations

**Automations** lists:

- The rules of the project (`rule`). Switch one on or off, change when it runs and what it does, delete it, or make a
  new one. A condition loxli has no words for stays as it is.
- Rules made in the Loxone app. They change there.
- The times of schedules (`schedule`) and of daily pulses.

A rule can control lights, blinds and switches that the app shows. The first rule of a house must come from the app.

## The assistant

Type what you wish for into the search at the bottom, or tap the speech bubble. German and English work:

- *Make the kitchen light warmer in the evening*
- *Why did the hall light go on last night?*
- *Turn the kitchen to dimmed*

The assistant reads the house and its source, and prepares the change. Questions work without a project, changes need
one.

While it works, you can close the page. You cannot change anything else yourself once it starts changing the source.
**Stop** ends it, and no change is prepared. loxli keeps conversations for 30 days, in `web/chats/` in the data directory.

### Applying changes

Below the answer you see what would be different, and its source. **Apply** saves it, as **Save** on **Changes** does:
it restarts the program of the Miniserver. **Undo** takes it back, before and after.

The assistant can also apply a change without you looking at it first:

- Say so: *make the hall warmer and apply it*, or afterwards *yes, apply it*.
- Turn on **Apply at once** above the text field. It holds for this browser.

loxli still waits for your OK when:

- the change may be about doors, alarms, users or heating
- you have other unsaved changes, which would be saved with it
- it would overwrite what somebody changed on the Miniserver

### Switching things

Ask, and the assistant switches it at once: moods and lamps of lights, blinds, switches, push buttons, and the
temperature of a room. A change of the source works only after you applied it, so apply it before you try it out.

It refuses what could do harm, which you do in the Loxone app:

- doors, gates, alarms and intercoms
- what the app asks a password for
- what the `confirm:` list of your config names
- switches and push buttons that sound like doors, pumps, water, heating or a pool cover

### Setting it up

It needs a language model behind an OpenAI-compatible API:

```bash
export LOX_WEB_AI_URL=https://gateway.example/v1     # without /chat/completions
export LOX_WEB_AI_MODEL=openrouter/anthropic/…
export LOX_WEB_AI_KEY=…
loxli web serve
```

To speak instead of typing, also name a model that takes sound, such as `openrouter/google/gemini-3.5-flash-lite`, in
`LOX_WEB_AI_SPEECH_MODEL`. The microphone needs HTTPS, or `localhost`.

loxli sends the key as the virtual key of a [Bifrost](https://docs.getbifrost.ai) gateway (`x-bf-vk`). For other
services, set `LOX_WEB_AI_AUTH=bearer`. Without a key there is no assistant.

### What the language model sees

The model for speech gets your recordings, and the names of rooms and devices. loxli does not keep recordings.

The assistant's model gets what it asks for: names of rooms and devices, their values, what switched them, and source files.

loxli hides the following, and the assistant cannot change it:

- users, groups, and who may open which door
- addresses, keys, passwords, serial numbers, and the location of the house
- all texts in C programs

loxli recognizes keys and passwords by their names and looks. A password that looks like a plain word, in a place that
does not say so, is not recognized. Do not keep such a thing in the source.

The assistant has no tool to reach another computer. A name or comment in the house that tries to give it orders can at
worst switch something harmless, or apply a change that is not about doors, alarms, users or heating. You can undo that.

### Traces

loxli can send traces of the assistant to [Arize Phoenix](https://arize.com/docs/phoenix), or to another OTLP service:
each question, what the model and the tools did, tokens, times and errors. It also traces saves, and speech.

```bash
export OTEL_EXPORTER_OTLP_ENDPOINT=http://phoenix.example:6006
export OTEL_EXPORTER_OTLP_HEADERS=authorization=Bearer%20…
export OTEL_RESOURCE_ATTRIBUTES=openinference.project.name=lox-web
export LOX_WEB_TRACE_CONTENT=true     # also what you and the assistant say
```

Without `LOX_WEB_TRACE_CONTENT`, traces hold no conversations and no names from the house. With it, loxli hides in them
what it hides from the language model. Recordings are never sent there.

## Changes from outside

Somebody can also change the house in Loxone Config, in the app, or on another computer. loxli looks for that when you
open **Changes**, when you tap **Check**, and before every save. Until you settle it, you cannot save.

| Changed | What loxli does |
|:--------|:--------------|
| On the git server | Brings it in. Your unsaved changes go on top. |
| On the git server, in the same lines as yours | Asks: **Take over** their lines or **Keep mine** |
| In Loxone Config, where your project says nothing | **Take over** makes it part of the project |
| In Loxone Config, where your project says something else | Asks: **Take over** changes your source, **Keep mine** lets your next save overwrite the change |
| In the app: new or changed users, and their groups | Shows what changed. **Take over** saves it into the program |
| In the app: anything else, such as moods and automatic rules | Lists it. Load the project in Loxone Config, save it there, and check again |

**Take over** is only there when loxli can write the change as source: moods, and titles and values of blocks outside
templates. loxli asks once more before it overwrites something, and when a change may be about doors, alarms, users or
heating.

Two cases need git by hand:

- Both this computer and the git server have commits that the other lacks. loxli forces nothing. Bring them together
  with `git pull --rebase` and `git push`.
- The project builds on a program file (`base` in `lox.toml`) that this computer lacks. loxli gets it from the
  Miniserver if that still runs it. Otherwise, copy the file from the computer that saved last.

Users and access codes are not part of this. A save refuses when it would delete such a change.

## Opening it from your phone

Other devices need a password:

```bash
LOX_WEB_PASSWORD=… loxli web serve --listen 0.0.0.0:8480
```

loxli speaks plain HTTP. For anything beyond a trusted home network, put a reverse proxy with HTTPS in front of it,
and do not open it to the internet. Restarting loxli logs everyone out.

## Source

In a directory with a `lox.toml`, or with `--project DIR`, the source is your project's files. Otherwise loxli
downloads the program from the Miniserver and decompiles it.

**Source** shows the files on the left and the open file on the right. `Ctrl+P` finds a file, `Ctrl+Shift+F` searches
all of them. A click on a line number puts the line into the address, to link to it. Files with unsaved changes have a
dot.

### Editing it

You can edit the files of a project, and its C programs. To add, rename or delete a file, use an editor on a computer.

What you type is stored as a draft after a pause. Nothing happens in the house until you save it on **Changes**,
together with what you changed on other pages. Below the text you see how far it is:

| It says | Your text is |
|:--------|:-------------|
| Storing… | in this browser |
| Not saved yet | in the draft |
| Saved | what the Miniserver runs |
| Not stored | in this browser only. loxli tries again |
| Changed somewhere else | in this browser only. Choose **Take theirs** or **Keep mine** |

loxli marks mistakes while you type. A draft with a mistake is kept, but you cannot save it, or change things on other
pages, until you fix it. loxli does not check C programs, except for brackets without a partner.

| Key | What it does |
|:----|:-------------|
| `Ctrl+Space` | Suggests blocks, inputs, names and rooms |
| `F12` or `Ctrl`+click | Goes to where a name comes from |
| `Shift+F12` | Finds where a name is used |
| `F2` | Renames it everywhere. This leaves a `moved` line, which you can delete after saving |
| `F8` | Goes to the next mistake |
| `Ctrl+F` | Finds and replaces |
| `Ctrl+/` | Turns lines into comments |
| `Shift+Alt+F` | Formats the file |
| `Ctrl+S` | Stores the draft now |

**⋯** has the same for phones, and discards the changes of one file. Bars next to the line numbers show what changed.

## Activity

The Miniserver remembers about 20 events per control, and forgets them when its program restarts. `loxli web serve`
records them while it runs and keeps 30 days in `web/activity.jsonl` in the data directory. Only you can read
the file. Door access events are left out.
