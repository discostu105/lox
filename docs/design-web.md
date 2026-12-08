# Design: `loxli web`

`loxli web serve` is a web UI for changing how a house behaves: what a wall switch does, what color a mood has, when a
blind closes. The user guide is [guides/web.md](guides/web.md). This page says what it is for, what was decided and
why, and [what comes next](#roadmap).

## What it is for

People think in rooms, buttons, lights and moods. Blocks and wires are how Loxone implements that. So the pages show
the house first, and logic and source are another view of the same thing.

1. **Change something easily.** By tapping, by asking the assistant, or in the source. All three make the same change.
2. **Understand.** Why did the light go on? What else switches it?
3. **See before it happens.** Every change can be looked at first, and undone after.

The phone comes first. Everything that matters works there.

Controlling the house is not the goal, because the Loxone app does that. loxli switches things where it helps to change
them: to try a mood, or when somebody asks the assistant.

## Principles

| Principle | What follows |
|:----------|:-------------|
| The source is the truth | All changes end up in the Lox Logic project. There is no second way to write. |
| One draft, one save | A save restarts the program, so changes collect until somebody saves them. |
| Code decides what is risky | The compiled difference tells, never the language model. |
| Confirm little | Harmless things go through. Doors, alarms, users and heating always ask. |
| Undo instead of fear | Every save is a commit and can be taken back with one tap. |
| Never overwrite silently | Changes from Loxone Config, the app or git are found before a save. |

## Decisions

| Decision | Why | Rejected |
|:---------|:----|:---------|
| No drawing of blocks and wires | It would take most of the work, and the assistant makes it unnecessary | A copy of Loxone Config |
| The house is the first page | A first mockup opened on logic and diffs, and felt like a tool for reviewing code | Pages of Loxone Config, or diffs, as the start |
| Needs a Lox Logic project to change things | One place to write to. Without a project, loxli shows the house | Writing to the Miniserver's program directly |
| Own assistant loop, in Rust, with any model behind an OpenAI-compatible API | One binary, and only tools that we define. It has no shell | Claude Code as a child process |
| The assistant may apply changes, within limits the server checks | Asking for every harmless change is annoying | A branch per conversation, which only a person merges |
| One password, inside the home network | It is for one household | Users and roles |
| Records activity for 30 days | The Miniserver forgets its history when its program restarts | Asking the Miniserver only |
| React pages compiled into the binary | One file to install | A separate web server |
| English pages | The project is public | |

## How it works

- **Server** (`src/web/`): axum, behind the cargo feature `web`. It holds one connection to the Miniserver (`hub.rs`)
  and passes on new values as server-sent events.
- **Pages** (`web/`): React and TypeScript, built into `src/web/dist/`.
- **Draft** (`workspace.rs`): the changed files. Every change must compile before it gets into the draft.
- **Save** (`save.rs`): look for changes from outside, compile, upload, restart, check, commit, push to the git server.
- **Assistant** (`ai/`): its tools edit a copy of the draft. `redact.rs` hides secrets from the model.
- **Trying moods** (`tryout.rs`): the server remembers what the lamps did and puts them back, even if the phone is gone.
  Set lamps mean that no mood is active. If one is, somebody chose it since, and the lamps stay.

## Roadmap

In this order. When a step is done, remove it here and describe it in the [guide](guides/web.md). When plans change,
change them here.

1. **From why to change.** A page leads to what it is about.
   - What switched a light, and what can switch it, in plain words. From there to the key, rule or setting, to change it.
   - A page per device: what it switches, what it reports, how it is connected. Make it flash to find it. Devices are in
     their rooms and in the search.
2. **Simulate before saving.** Show what a change does over a day: "the light goes off at midnight, unless somebody is
   in the room". It comes from the simulator, not from the assistant, and says what it cannot simulate. This matters
   more since the assistant can apply changes.
3. **History.** A timeline of all saves with their differences, and for each control: what changed here, and when?
   Saves also show up in Activity. Today there is a list of the last saves, without what they changed.
4. **Wall switches as they look.** Draw a Touch, a Touch Pure Flex and a rocker, and tap the part to change. This
   includes the tiles of a Touch Pure Flex, which only the source can change so far.
5. **Press a switch on the wall.** loxli opens that key, ready to change. First find out how fast the Miniserver reports
   a press, and whether it reports keys that do nothing.
6. **Schedules where they belong.** The page of a blind shows when it opens and closes, as a picture of the day with
   sunrise and sunset, to drag.
7. **What looks wrong.** Home points out mistakes in the program: a key that does nothing, a blind that opens two
   minutes before it closes.
8. **Curves.** Temperature, brightness and CO₂, for example to choose the brightness for motion.
9. **Go back in time.** Watch the house as it was at 14:10. This needs recorded values, not only activity.
10. **Suggestions.** A quiet list, such as "this motion sensor has not seen anything for 12 days". No notifications,
    and no changes that nobody asked for. This needs a few weeks of recorded activity.
11. **Other households.** Make a Lox Logic project from a Miniserver that has none, in the browser.

Small things, whenever they fit:

- Examples for the assistant on Home
- "On since 21:14" at a light
- Operating modes
- On Logic: compare before and after with a slider, and change the values of a block
- Logic and source next to each other on wide screens

Not planned: several Miniservers, users and roles, energy dashboards, and a full replacement of the Loxone app.
