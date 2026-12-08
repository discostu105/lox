//! What the assistant can do. Everything here reads, or changes a copy of the
//! draft in memory. Nothing uploads or saves: `apply` only notes that the run
//! should, once it ended well. Only [`super::switch`] acts on the house.
//!
//! To add a tool, add an entry to [`TOOLS`]. Its function gets the [`Turn`] and
//! the model's arguments. What it returns is for the model; a line for the
//! user goes to [`Answer::step`]. Pass texts of the house through
//! [`Turn::safe`], and edits through [`Turn::change`].

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, anyhow, bail};
use loxone_config::{Lockfile, access::AccessModel, connectors};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::super::workspace::{Compiled, Draft, Workspace};
use super::super::{App, changes, moods, outside, rules, settings, source, switches};
use super::redact::Redactor;
use super::switch;
use crate::logic::Logic;

/// The longest result of a tool, in characters.
const MAX_RESULT: usize = 14_000;
const MAX_LINES: usize = 400;

pub struct Answer {
    /// For the model
    pub text: String,
    /// For the user: what was done, in a few words
    pub step: String,
}

pub fn answer(step: impl Into<String>, text: impl Into<String>) -> Result<Answer> {
    Ok(Answer {
        text: text.into(),
        step: step.into(),
    })
}

pub struct Tool {
    pub name: &'static str,
    about: &'static str,
    /// The arguments, as JSON schema properties
    args: fn() -> Value,
    required: &'static [&'static str],
    run: fn(&mut Turn, Value) -> Result<Answer>,
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "house",
        about: "Find things in the house by name or room, with what they do now. Without arguments: the rooms.",
        args: || {
            json!({
                "find": {"type": "string", "description": "Words of the name, as the app calls it"},
                "room": {"type": "string", "description": "Name of the room"},
            })
        },
        required: &[],
        run: house,
    },
    Tool {
        name: "control",
        about: "Everything about one thing: its values, the moods and lamps of a light, what is wired to it, what switched it lately, where its source is.",
        args: || json!({"id": {"type": "string", "description": "Id or exact name, from `house`"}}),
        required: &["id"],
        run: control,
    },
    Tool {
        name: "switch",
        about: "Switch one thing in the house, at once. It cannot be taken back with `start_over`.",
        args: switch::schema,
        required: &["id", "action"],
        run: switch::run,
    },
    Tool {
        name: "activity",
        about: "What switched lately and why, newest first: in the whole house, a room, or of one thing.",
        args: || {
            json!({
                "room": {"type": "string"},
                "control": {"type": "string", "description": "Id or exact name"},
            })
        },
        required: &[],
        run: activity,
    },
    Tool {
        name: "search",
        about: "Find text in all source files, ignoring case.",
        args: || json!({"text": {"type": "string"}}),
        required: &["text"],
        run: search,
    },
    Tool {
        name: "read",
        about: "Read a source file, or lines of it. Without a file: the list of files.",
        args: || {
            json!({
                "file": {"type": "string"},
                "from": {"type": "integer", "description": "First line, counted from 1"},
                "to": {"type": "integer", "description": "Last line"},
            })
        },
        required: &[],
        run: read,
    },
    Tool {
        name: "guide",
        about: "The Lox Logic language by topic, or a block type with its ports. Without a topic: the topics. A word that is neither finds block types by purpose.",
        args: || json!({"topic": {"type": "string", "description": "A topic, a block type such as Monoflop, or a word"}}),
        required: &[],
        run: guide,
    },
    Tool {
        name: "moods",
        about: "Change the moods of a light. Lamps and moods that you leave out stay as they are. Lights that share the moods keep theirs.",
        args: || {
            json!({
                "light": {"type": "string", "description": "Id or exact name"},
                "changes": {"type": "array", "items": {"type": "object", "properties": {
                    "mood": {"type": "string", "description": "Name of the mood; a new name makes a new mood"},
                    "rename": {"type": "string", "description": "Its new name"},
                    "remove": {"type": "boolean"},
                    "lamps": {
                        "type": "object",
                        "description": "By number of the lamp, as `control` lists them. A lamp is {\"kind\":\"off\"}, {\"kind\":\"on\"}, {\"kind\":\"dim\",\"percent\":40}, {\"kind\":\"white\",\"percent\":40,\"kelvin\":2700} or {\"kind\":\"color\",\"r\":100,\"g\":60,\"b\":0} (0 to 100)",
                        "additionalProperties": {"type": "object"},
                    },
                }, "required": ["mood"]}},
            })
        },
        required: &["light", "changes"],
        run: change_moods,
    },
    Tool {
        name: "keys",
        about: "The wall switches: their keys with ids, and what each one does.",
        args: || json!({"room": {"type": "string", "description": "Name of the room. Leave it out for the whole house"}}),
        required: &[],
        run: keys,
    },
    Tool {
        name: "key",
        about: "Change what a key of a wall switch controls. What you do not name stays. For another action of the same thing, remove the old one and add the new one.",
        args: || {
            let act = json!({"type": "array", "items": {"type": "object", "properties": {
                "target": {"type": "string", "description": "Id or exact name of a light, blind or switch"},
                "action": {"type": "string", "description": "As `keys` words it. A wrong one is answered with the list"},
            }, "required": ["target", "action"]}});
            json!({
                "key": {"type": "string", "description": "Id, from `keys`"},
                "add": act,
                "remove": act,
            })
        },
        required: &["key"],
        run: key,
    },
    Tool {
        name: "settings",
        about: "The sun automatic and run times of a blind, or the motion and brightness settings of a light. With `changes`, change them.",
        args: || {
            json!({
                "id": {"type": "string", "description": "Id or exact name"},
                "changes": {"type": "array", "items": {"type": "object", "properties": {
                    "key": {"type": "string"},
                    "value": {"type": "number", "description": "In the unit of the setting; a choice by its number; 1 for yes, 0 for no"},
                    "all": {"type": "boolean", "description": "Where several share it: change all of them, not only this one"},
                }, "required": ["key", "value"]}},
            })
        },
        required: &["id"],
        run: thing_settings,
    },
    Tool {
        name: "rules",
        about: "The automations: what the house does by itself, and when. With `find`, also what a rule can control that fits these words.",
        args: || json!({"find": {"type": "string"}}),
        required: &[],
        run: all_rules,
    },
    Tool {
        name: "rule",
        about: "Make, change or delete an automation. Call `rules` first and write `when` and `then` the same way. What you leave out stays.",
        args: || {
            json!({
                "id": {"type": "string", "description": "From `rules`. Leave it out for a new one"},
                "title": {"type": "string"},
                "active": {"type": "boolean"},
                "delete": {"type": "boolean"},
                "groups": {
                    "type": "array",
                    "description": "Runs when all conditions of one group hold. Conditions: {\"kind\":\"time\",\"at\":minutes since midnight}, {\"kind\":\"weekday\",\"days\":[\"mon\"]}, {\"kind\":\"sun\",\"what\":\"sunrise|sunset|dawn|dusk\"}, {\"kind\":\"daylight\",\"on\":true}, {\"kind\":\"mode\",\"mode\":name,\"on\":true}, {\"kind\":\"switch\",\"target\":id,\"on\":true}, {\"kind\":\"weather\",\"field\":\"sunshine|temperature|wind\",\"op\":\"is|above|below\",\"value\":1}",
                    "items": {"type": "array", "items": {"type": "object"}},
                },
                "then": {
                    "type": "array",
                    "description": "{\"kind\":\"control\",\"target\":id,\"command\":from `rules`}, {\"kind\":\"mode\",\"mode\":name,\"on\":true}, {\"kind\":\"wait\",\"seconds\":30}, {\"kind\":\"notify\",\"subject\":\"\",\"text\":\"\"}",
                    "items": {"type": "object"},
                },
            })
        },
        required: &[],
        run: rule,
    },
    Tool {
        name: "edit",
        about: "Replace text in a source file. `old` must be in the file exactly once, with its tabs and line breaks.",
        args: || {
            json!({
                "file": {"type": "string"},
                "old": {"type": "string"},
                "new": {"type": "string"},
            })
        },
        required: &["file", "old", "new"],
        run: edit,
    },
    Tool {
        name: "check",
        about: "What your changes do: whether they compile, what is different in the house, and the changed lines of source.",
        args: || json!({}),
        required: &[],
        run: check,
    },
    Tool {
        name: "start_over",
        about: "Take back everything you changed since the last message of the user.",
        args: || json!({}),
        required: &[],
        run: start_over,
    },
    Tool {
        name: "apply",
        about: "Apply your changes in the house when you finish, without the owner tapping Apply. Also those of your earlier answers that are not applied yet. Only when the owner asked for that.",
        args: || json!({}),
        required: &[],
        run: apply,
    },
];

/// The tools as the model gets them.
pub fn schema() -> Value {
    TOOLS
        .iter()
        .map(|t| {
            json!({"type": "function", "function": {
                "name": t.name,
                "description": t.about,
                "parameters": {"type": "object", "properties": (t.args)(), "required": t.required},
            }})
        })
        .collect()
}

pub fn known(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

/// Run a tool the model called. Whatever it got wrong is an answer, too.
pub fn run(turn: &mut Turn, name: &str, args: &str) -> Result<Answer> {
    let tool = TOOLS.iter().find(|t| t.name == name).with_context(|| {
        let names: Vec<_> = TOOLS.iter().map(|t| t.name).collect();
        format!("There is no tool {name}. There are: {}", names.join(", "))
    })?;
    let args = if args.trim().is_empty() { "{}" } else { args };
    let args =
        serde_json::from_str(args).map_err(|e| anyhow!("The arguments are not valid JSON: {e}"))?;
    let mut a = (tool.run)(turn, args)?;
    if a.text.chars().count() > MAX_RESULT {
        a.text = a.text.chars().take(MAX_RESULT).collect();
        a.text.push_str("\n… (too long, the rest is left out)");
    }
    Ok(a)
}

/// One message of the user, and what the assistant does about it.
pub struct Turn {
    app: Arc<App>,
    project: Option<PathBuf>,
    /// The house with its values
    pub house: Value,
    /// When the turn began, or at its first change
    pub before: Draft,
    /// With the assistant's changes
    pub draft: Draft,
    /// From the first change on: nobody else changes the draft
    pub busy: Option<tokio::sync::OwnedMutexGuard<()>>,
    /// Source files of a house without a project
    decompiled: Option<BTreeMap<String, String>>,
    pub redact: Redactor,
    /// Something in the house was switched
    pub switched: Arc<AtomicBool>,
    /// To be applied when it ends
    pub apply: bool,
    logic: Option<Arc<Logic>>,
    rt: tokio::runtime::Handle,
}

pub fn args<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| anyhow!("Wrong arguments: {e}"))
}

impl Turn {
    /// Blocks: it reads the project.
    pub fn new(app: Arc<App>, rt: tokio::runtime::Handle) -> Result<Turn> {
        let draft = app.draft.lock().unwrap().clone();
        let mut t = Turn {
            house: app.hub.snapshot(),
            project: app.project.clone(),
            before: draft.clone(),
            draft,
            busy: None,
            decompiled: None,
            redact: Redactor::new(std::iter::empty()),
            switched: Arc::default(),
            apply: false,
            logic: None,
            rt,
            app,
        };
        if t.project.is_none() {
            let app = t.app.clone();
            // without the Miniserver there is no source, but still a house
            if let Ok((_, files)) =
                t.rt.block_on(async move { super::super::files(&app).await })
            {
                t.decompiled = Some(files.into_iter().map(|f| (f.name, f.text)).collect());
            }
        }
        t.redact = t.redactor()?;
        Ok(t)
    }

    /// A text of the house, without what the model must not see.
    pub fn safe(&self, text: &str) -> String {
        self.redact.text(text)
    }

    pub fn changed(&self) -> bool {
        self.draft != self.before
    }

    fn workspace(&self, draft: &Draft) -> Result<Workspace> {
        let project = self.project.as_ref().context(
            "There is no project, so nothing can change. The owner has to start `loxli web serve` with --project.",
        )?;
        Workspace::open(project, draft)
    }

    /// All source files, C programs too.
    fn files(&self) -> Result<BTreeMap<String, String>> {
        if self.project.is_none() {
            return Ok(self.decompiled.clone().unwrap_or_default());
        }
        Ok(self.workspace(&self.draft)?.files)
    }

    /// Hides what is secret in the source, as drafted and as it was before.
    fn redactor(&self) -> Result<Redactor> {
        let files = self.files()?;
        let was = self.draft.files.iter().map(|(n, e)| (n, &e.before));
        let all = files.iter().chain(was);
        Ok(Redactor::new(all.map(|(n, t)| (n.as_str(), t.as_str()))))
    }

    /// The program: with the draft, or as it is if that does not compile.
    fn logic(&mut self) -> Result<Arc<Logic>> {
        if let Some(l) = &self.logic {
            return Ok(l.clone());
        }
        let logic = if self.project.is_some() {
            let c = self
                .workspace(&self.draft)
                .and_then(|w| w.compile())
                .or_else(|_| self.workspace(&Draft::default())?.compile())?;
            Arc::new(Logic::parse(&c.doc.to_bytes())?)
        } else {
            let app = self.app.clone();
            let p = self.rt.block_on(async move { app.hub.program().await })?;
            Arc::new(Logic::parse(&p.bytes)?)
        };
        self.logic = Some(logic.clone());
        Ok(logic)
    }

    /// Change the source. From now on, the draft belongs to this turn.
    pub fn change<T>(
        &mut self,
        f: impl FnOnce(&mut Turn, &mut Workspace) -> Result<T>,
    ) -> Result<T> {
        if self.busy.is_none() {
            let guard = self.app.busy.clone().try_lock_owned().map_err(|_| {
                anyhow!("loxli is saving or looking for changes. Nothing can change now. Tell the user to ask again in a minute.")
            })?;
            let draft = self.app.draft.lock().unwrap().clone();
            if !draft.files.is_empty() && self.workspace(&draft)?.compile().is_err() {
                bail!(
                    "The user's unsaved changes have a mistake. Nothing else can change until they fix it in Source. Tell them."
                );
            }
            self.before = draft.clone();
            self.draft = draft;
            self.redact = self.redactor()?;
            self.busy = Some(guard);
        }
        let mut ws = self.workspace(&self.draft)?;
        let had = loaded(&ws);
        let done = f(self, &mut ws)?;
        let program = |f: &(&String, &String)| source::is_program(f.0);
        let before = self.workspace(&self.draft)?;
        if !ws
            .files
            .iter()
            .filter(program)
            .eq(before.files.iter().filter(program))
        {
            bail!("You can only change .loxl files.");
        }
        if !loaded(&ws).is_subset(&had) {
            bail!("You cannot load files that the source did not load before.");
        }
        self.draft = ws.draft();
        self.logic = None;
        Ok(done)
    }

    /// The draft compiled, before this turn and now.
    pub fn compile(&self) -> Result<(Arc<Compiled>, Arc<Compiled>)> {
        let ws = self.workspace(&self.draft)?;
        ws.compile()?;
        let before = self
            .workspace(&self.before)?
            .compile()
            .context("Your unsaved changes do not compile")?;
        let after = ws.compile_after(&before)?;
        if AccessModel::read(&before.doc) != AccessModel::read(&after.doc) {
            bail!("This changes users or who may open a door. You cannot do that.");
        }
        if outside::house_settings(&before.doc) != outside::house_settings(&after.doc) {
            bail!("This changes settings of the house or the Miniserver. You cannot do that.");
        }
        Ok((before, after))
    }

    /// What this turn changes in the house.
    pub fn changes(&self) -> Result<changes::Changes> {
        let (before, after) = self.compile()?;
        if before.doc == after.doc {
            return Ok(changes::Changes::default());
        }
        let step = Compiled {
            base: before.doc.clone(),
            doc: after.doc.clone(),
            lock: Lockfile::new(),
        };
        let mut c = moods::changes(&step, &super::super::names(&self.app))?;
        for o in &mut c.other {
            *o = outside::plain(o);
        }
        Ok(c)
    }

    /// After a change: the compiler's word.
    fn compiled(&self) -> String {
        match self.changes() {
            Ok(c) => format!(
                "It compiles. Your changes so far:\n{}",
                self.safe(&words(&c).join("\n"))
            ),
            Err(e) => format!(
                "It does not compile yet. Fix it, or `start_over`:\n{}",
                self.safe(&format!("{e:#}"))
            ),
        }
    }

    /// Take over the current values.
    pub fn look_again(&mut self) {
        self.house = self.app.hub.snapshot();
    }

    pub fn with_miniserver(
        &self,
        f: impl FnOnce(&loxone_client::client::LoxClient) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let app = self.app.clone();
        self.rt
            .block_on(async move { app.hub.with_client(f).await })
    }

    pub fn icons(&self, control: &str) -> super::super::hub::Icons {
        let house = self.app.hub.house();
        house.icons.get(control).cloned().unwrap_or_default()
    }

    /// It is on the `confirm:` list of the config.
    pub fn needs_confirmation(&self, uuid: &str, name: &str, room: &str) -> bool {
        let cfg = &self.app.hub.cfg;
        crate::actions::on_confirm_list(&cfg.confirm, &cfg.aliases, uuid, name, Some(room))
    }

    fn controls(&self) -> impl Iterator<Item = &Value> {
        self.house["controls"].as_array().into_iter().flatten()
    }

    pub fn room_name(&self, c: &Value) -> &str {
        self.house["rooms"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["uuid"] == c["room"])
            .and_then(|r| r["name"].as_str())
            .unwrap_or("no room")
    }

    /// A control by id or name.
    pub fn find(&self, id: &str) -> Result<Value> {
        let id = id.trim();
        if let Some(c) = self.controls().find(|c| c["uuid"] == id) {
            return Ok(c.clone());
        }
        let found: Vec<&Value> = self
            .controls()
            .filter(|c| same(text(&c["name"]), id))
            .collect();
        match found[..] {
            [one] => Ok(one.clone()),
            [] => bail!("Nothing is called {id:?}. Look for it with `house`."),
            _ => bail!("Several things are called {id:?}. Give the id, from `house`."),
        }
    }

    /// What the user looks at, for the model.
    pub fn seen(&self, seen: &super::Seen) -> Option<String> {
        let page = seen.page.as_deref();
        let block = seen.about.as_deref().and_then(|id| self.block(id));
        match (block, page.filter(|p| p.starts_with("/source/"))) {
            (Some(b), Some(p)) => Some(format!("{b}, in {}", self.page(p)?)),
            (Some(b), None) => Some(b),
            (None, _) => self.page(page?),
        }
    }

    /// A control, or a block that is not in the app.
    fn block(&self, id: &str) -> Option<String> {
        if let Some(c) = self.page(&format!("/control/{id}")) {
            return Some(c);
        }
        let place = place(self, id).ok()??;
        let (from, to) = *place.ranges.first()?;
        Some(format!(
            "the block at lines {from} to {to} of {:?}",
            place.file
        ))
    }

    /// What a page of the app shows, for the model.
    fn page(&self, path: &str) -> Option<String> {
        let mut parts = path.trim_matches('/').splitn(2, '/');
        match (parts.next()?, parts.next()) {
            ("control", Some(id)) => {
                let c = self.controls().find(|c| c["uuid"] == id)?;
                Some(format!(
                    "{:?} in the room {:?} (id {id})",
                    text(&c["name"]),
                    self.room_name(c)
                ))
            }
            ("room" | "activity", Some(id)) => self.house["rooms"]
                .as_array()?
                .iter()
                .find(|r| r["uuid"] == id)
                .map(|r| format!("the room {:?}", text(&r["name"]))),
            ("source", Some(file)) if file.len() < 200 => Some(format!("the source file {file:?}")),
            ("switches", _) => Some("the wall switches".into()),
            ("automations", _) => Some("the automations".into()),
            ("changes", _) => Some("their unsaved changes".into()),
            _ => None,
        }
    }

    /// What rooms and things are called.
    pub fn app_names(&self) -> Vec<String> {
        let rooms = self.house["rooms"].as_array().into_iter().flatten();
        rooms
            .chain(self.controls())
            .map(|x| text(&x["name"]).to_string())
            .collect()
    }

    /// The house in a few lines, for the start of a conversation.
    pub fn overview(&self) -> String {
        let rooms: Vec<&str> = self.house["rooms"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| text(&r["name"]))
            .collect();
        let mut s = format!("Rooms: {}\n", rooms.join(", "));
        if !self.before.files.is_empty() {
            let files: Vec<&str> = self.before.files.keys().map(String::as_str).collect();
            let _ = writeln!(
                s,
                "The user already has unsaved changes, in {}. They are part of the source you see. Leave them.",
                files.join(", ")
            );
        }
        if self.project.is_none() {
            s.push_str("There is no project: you can answer questions, but not change anything.\n");
        }
        self.safe(&s)
    }

    /// A control in a line: id, name, kind, room, what it does now.
    fn line(&self, c: &Value) -> String {
        format!(
            "{} | {} | {} | {} | {}",
            text(&c["uuid"]),
            text(&c["name"]),
            text(&c["type"]),
            self.room_name(c),
            self.now(c).join(", ")
        )
    }

    /// The values of a control. Texts can be anything, so only those of
    /// lights are taken.
    pub fn now(&self, c: &Value) -> Vec<String> {
        let value = |state: &str| &self.house["values"][text(&c["states"][state])];
        if let Some(active) = value("activeMoods").as_str() {
            let list: Vec<Value> = value("moodList")
                .as_str()
                .and_then(|l| serde_json::from_str(l).ok())
                .unwrap_or_default();
            let active: Vec<i64> = serde_json::from_str(active).unwrap_or_default();
            let names: Vec<&str> = list
                .iter()
                .filter(|m| m["id"].as_i64().is_some_and(|i| active.contains(&i)))
                .map(|m| text(&m["name"]))
                .collect();
            return vec![format!(
                "mood: {}",
                if names.is_empty() {
                    "set by hand".into()
                } else {
                    names.join(" + ")
                }
            )];
        }
        c["states"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, u)| {
                let v = &self.house["values"][u.as_str()?];
                match v {
                    Value::Number(n) => {
                        let shown =
                            crate::util::state_text(c["format"].as_str(), name, n.as_f64()?)
                                .unwrap_or_else(|| n.to_string());
                        Some(format!("{name}: {shown}"))
                    }
                    Value::String(s) if name == "color" => Some(format!("color: {s}")),
                    _ => None,
                }
            })
            .take(12)
            .collect()
    }

    fn activity(&self, controls: Option<&HashSet<String>>, limit: usize) -> Vec<String> {
        let journal = self.app.hub.journal.lock().unwrap();
        journal
            .latest(controls, limit)
            .into_iter()
            .map(|r| {
                let name = self
                    .controls()
                    .find(|c| c["uuid"] == r.control.as_str())
                    .map_or("something removed", |c| text(&c["name"]));
                let when = chrono::DateTime::from_timestamp(r.entry.ts, 0)
                    .map(|t| {
                        t.with_timezone(&chrono::Local)
                            .format("%a %Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                // not who it was
                let by = match r.entry.trigger_type.as_str() {
                    "user" => "somebody in the app".to_string(),
                    "logic" if r.entry.trigger.is_empty() => "the program".to_string(),
                    kind if r.entry.trigger.is_empty() => kind.to_string(),
                    kind => format!("{} ({kind})", r.entry.trigger),
                };
                let what = if r.entry.trigger_type == "user" && !r.entry.trigger.is_empty() {
                    r.entry.what.replace(&r.entry.trigger, "somebody")
                } else {
                    r.entry.what.clone()
                };
                format!("{when} | {name} | {what} | by {by}")
            })
            .collect()
    }
}

/// The files that the source loads.
fn loaded(ws: &Workspace) -> HashSet<String> {
    ws.files
        .iter()
        .filter(|(name, _)| !source::is_program(name))
        .flat_map(|(_, t)| {
            let t: String = t.split_whitespace().collect();
            t.split("file(\"")
                .skip(1)
                .map(|r| r.split('"').next().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// What changes, in words.
pub fn words(c: &changes::Changes) -> Vec<String> {
    let level = |l: &moods::Level| match l {
        moods::Level::Off => "off".to_string(),
        moods::Level::On => "on".to_string(),
        moods::Level::Dim { percent } => format!("{percent}%"),
        moods::Level::Color { r, g, b } => format!("red {r}% green {g}% blue {b}%"),
        moods::Level::White { percent, kelvin } => format!("{percent}% white at {kelvin} K"),
        moods::Level::Raw { .. } => "something else".to_string(),
    };
    let mut out = Vec::new();
    for l in &c.lights {
        for m in &l.moods {
            let mut s = format!("{}: mood {:?} {}", l.title, m.name, m.what);
            if let Some(w) = &m.was {
                let _ = write!(s, ", was called {w:?}");
            }
            for x in &m.levels {
                let _ = write!(
                    s,
                    "; {} from {} to {}",
                    x.circuit,
                    level(&x.from),
                    level(&x.to)
                );
            }
            out.push(s);
        }
    }
    for g in &c.groups {
        out.extend(g.lines.iter().map(|l| format!("{}: {l}", g.title)));
    }
    out.extend(c.other.iter().cloned());
    if out.is_empty() {
        out.push("Nothing changes in the house.".into());
    }
    out
}

// ── Looking ───────────────────────────────────────────────────────────────────

fn house(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        find: Option<String>,
        room: Option<String>,
    }
    let a: A = args(v)?;
    let find = a.find.unwrap_or_default().to_lowercase();
    let room = a.room.unwrap_or_default();
    if find.trim().is_empty() && room.trim().is_empty() {
        let mut out = String::new();
        for r in t.house["rooms"].as_array().into_iter().flatten() {
            let n = t.controls().filter(|c| c["room"] == r["uuid"]).count();
            let _ = writeln!(out, "{}: {n} things", text(&r["name"]));
        }
        return answer("Looked at the house", t.safe(&out));
    }
    let words: Vec<&str> = find.split_whitespace().collect();
    let room_fits = |c: &Value| {
        room.trim().is_empty()
            || t.room_name(c)
                .to_lowercase()
                .contains(&room.trim().to_lowercase())
    };
    let score = |c: &Value| {
        let all = format!(
            "{} {} {}",
            text(&c["name"]),
            t.room_name(c),
            text(&c["type"])
        )
        .to_lowercase();
        words.iter().filter(|w| all.contains(**w)).count()
    };
    let mut found: Vec<(usize, &Value)> = t
        .controls()
        .filter(|c| room_fits(c))
        .map(|c| (score(c), c))
        .filter(|(n, _)| words.is_empty() || *n > 0)
        .collect();
    found.sort_by_key(|x| std::cmp::Reverse(x.0));
    let best = found.first().map_or(0, |x| x.0);
    let lines: Vec<String> = found
        .iter()
        .filter(|x| x.0 == best)
        .take(60)
        .map(|x| t.line(x.1))
        .collect();
    let step = match (find.trim().is_empty(), room.trim().is_empty()) {
        (true, false) => format!("Looked at {}", room.trim()),
        _ => format!("Looked for “{}”", find.trim()),
    };
    if lines.is_empty() {
        return answer(
            step,
            "Nothing found. Try another word, or no arguments for the rooms.",
        );
    }
    answer(
        step,
        t.safe(&format!(
            "id | name | type | room | now\n{}",
            lines.join("\n")
        )),
    )
}

fn control(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        id: String,
    }
    let a: A = args(v)?;
    let c = t.find(&a.id)?;
    let uuid = text(&c["uuid"]).to_string();
    let mut out = format!("{}\n", t.line(&c));
    for s in c["subs"].as_array().into_iter().flatten() {
        let _ = writeln!(out, "  {}: {}", text(&s["name"]), t.now(s).join(", "));
    }

    if text(&c["type"]).starts_with("LightController") && t.project.is_some() {
        let view = t.workspace(&t.draft).and_then(|ws| {
            let compiled = ws.compile()?;
            moods::view(&ws, &compiled, &uuid, &c)
        });
        match view {
            Ok(v) => {
                out.push_str("\nLamps (number, name, kind):\n");
                for l in &v.circuits {
                    let _ = writeln!(out, "  {} {:?} {}", l.n, l.name, l.kind);
                }
                out.push_str("Moods (lamp: level):\n");
                for m in &v.moods {
                    let _ = writeln!(out, "  {:?} {}", m.name, serde_json::to_string(&m.levels)?);
                }
                if v.linked {
                    out.push_str("  Other lights change along: they get their moods from the same template.\n");
                }
            }
            Err(e) => {
                let _ = writeln!(out, "\nMoods cannot be changed here: {e:#}");
            }
        }
    }

    match t.logic() {
        Ok(logic) => {
            if let Some(w) = logic.wiring_view(&uuid, false, None) {
                let block = |b: &crate::logic::BlockRef| {
                    let place = [&b.device, &b.room, &b.page];
                    let place: Vec<&str> =
                        place.into_iter().flatten().map(String::as_str).collect();
                    format!("{} ({}; {})", b.title, b.typ, place.join(", "))
                };
                out.push_str("\nWhat controls it:\n");
                for i in &w.inputs {
                    let _ = writeln!(out, "  {} <- {}", i.key, block(&i.block));
                }
                out.push_str("What it controls:\n");
                for o in &w.outputs {
                    let _ = writeln!(out, "  {} -> {}", o.key, block(&o.block));
                }
                // those of network blocks hold addresses
                if !w.block.typ.contains("Virtual") && !w.block.typ.contains("Http") {
                    out.push_str("Parameters:\n");
                    for p in &w.params {
                        let _ = writeln!(out, "  {} = {}", p.key, p.text);
                    }
                }
            }
        }
        Err(e) => {
            let _ = writeln!(out, "\nThe wiring is not available: {e:#}");
        }
    }

    out.push_str("\nLately (time | name | what | by):\n");
    let log = t.activity(Some(&HashSet::from([uuid.clone()])), 10);
    out.push_str(&if log.is_empty() {
        "  nothing recorded".into()
    } else {
        log.join("\n")
    });

    let place = place(t, &uuid)?;
    if let Some(p) = place {
        let lines: Vec<String> = p.ranges.iter().map(|(a, b)| format!("{a}-{b}")).collect();
        let _ = write!(out, "\n\nSource: {} lines {}", p.file, lines.join(", "));
    }
    answer(format!("Looked at {}", text(&c["name"])), t.safe(&out))
}

fn place(t: &Turn, uuid: &str) -> Result<Option<source::Place>> {
    let files: Vec<source::File> = t
        .files()?
        .into_iter()
        .filter(|(n, _)| !n.ends_with(".c"))
        .map(|(name, text)| source::File { name, text })
        .collect();
    let Some(project) = &t.project else {
        let program = t.logic.as_ref();
        return Ok(program.and_then(|l| source::locate_decompiled(l, &files, uuid)));
    };
    // the lockfile on disk does not know what was never saved
    let lock = match Workspace::open(project, &t.draft).and_then(|w| w.compile()) {
        Ok(c) => serde_json::to_value(&c.lock)?,
        Err(_) => return Ok(None),
    };
    Ok(source::lock_slug(&lock, uuid).and_then(|slug| source::locate(&files, &slug)))
}

fn activity(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        room: Option<String>,
        control: Option<String>,
    }
    let a: A = args(v)?;
    let (controls, of) = if let Some(id) = a.control.filter(|c| !c.is_empty()) {
        let c = t.find(&id)?;
        (
            Some(HashSet::from([text(&c["uuid"]).to_string()])),
            format!(" of {}", text(&c["name"])),
        )
    } else if let Some(room) = a.room.filter(|r| !r.is_empty()) {
        let set: HashSet<String> = t
            .controls()
            .filter(|c| same(t.room_name(c), &room))
            .map(|c| text(&c["uuid"]).to_string())
            .collect();
        if set.is_empty() {
            bail!("There is no room {room:?}.");
        }
        (Some(set), format!(" in {room}"))
    } else {
        (None, String::new())
    };
    let log = t.activity(controls.as_ref(), 60);
    let out = if log.is_empty() {
        "Nothing is recorded.".to_string()
    } else {
        format!("time | name | what | by\n{}", log.join("\n"))
    };
    answer(format!("Looked at the activity{of}"), t.safe(&out))
}

// ── Source ────────────────────────────────────────────────────────────────────

fn search(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        text: String,
    }
    let a: A = args(v)?;
    let what = a.text.trim().to_lowercase();
    if what.is_empty() {
        bail!("Give the text to look for.");
    }
    let mut out = Vec::new();
    'all: for (name, text) in t.files()? {
        // what is hidden is not found either
        for (i, l) in t.redact.file(&name, &text).lines().enumerate() {
            if l.to_lowercase().contains(&what) {
                out.push(format!("{name}:{}: {}", i + 1, l.trim()));
                if out.len() == 80 {
                    out.push("… and more. Look for something more special.".into());
                    break 'all;
                }
            }
        }
    }
    if out.is_empty() {
        out.push("Nothing found.".into());
    }
    answer("Searched the source", out.join("\n"))
}

/// A file of the project, and nothing else.
fn file(t: &Turn, name: &str) -> Result<(String, String)> {
    let files = t.files()?;
    let name = name.trim().trim_start_matches("./");
    files
        .get_key_value(name)
        .map(|(n, t)| (n.clone(), t.clone()))
        .with_context(|| {
            let names: Vec<&str> = files.keys().map(String::as_str).collect();
            format!("There is no file {name:?}. There are: {}", names.join(", "))
        })
}

fn read(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        file: Option<String>,
        from: Option<usize>,
        to: Option<usize>,
    }
    let a: A = args(v)?;
    let Some(name) = a.file.filter(|f| !f.is_empty()) else {
        let list: Vec<String> = t
            .files()?
            .iter()
            .map(|(n, t)| format!("{n}: {} lines", t.lines().count()))
            .collect();
        return answer("Looked at the source", list.join("\n"));
    };
    let (name, text) = file(t, &name)?;
    let shown = t.redact.file(&name, &text);
    let lines: Vec<&str> = shown.lines().collect();
    let from = a.from.unwrap_or(1).clamp(1, lines.len().max(1));
    let to =
        a.to.unwrap_or(usize::MAX)
            .clamp(from, from + MAX_LINES - 1)
            .min(lines.len());
    let part = lines.get(from - 1..to).unwrap_or_default().join("\n");
    answer(
        "Read the source",
        format!("{name}, lines {from} to {to} of {}:\n{part}", lines.len()),
    )
}

const LANGUAGE: &str = include_str!("../../../crates/loxone-config/docs/language.md");
const INTRO: &str = include_str!("../../../crates/loxone-config/docs/agents.md");

/// The sections of a Markdown text: level, title, the text to the next one.
fn sections(md: &str) -> Vec<(usize, &str, &str)> {
    let mut heads = Vec::new();
    let (mut at, mut fenced) = (0, false);
    for l in md.split_inclusive('\n') {
        if l.starts_with("```") {
            fenced = !fenced;
        }
        let level = l.bytes().take_while(|b| *b == b'#').count();
        if !fenced && level > 0 && l[level..].starts_with(' ') {
            heads.push((level, l[level..].trim(), at));
        }
        at += l.len();
    }
    heads
        .iter()
        .enumerate()
        .map(|(i, (level, title, start))| {
            let end = heads.get(i + 1).map_or(md.len(), |h| h.2);
            (*level, *title, &md[*start..end])
        })
        .collect()
}

/// The language in a page, for the prompt.
pub fn language() -> &'static str {
    sections(INTRO)
        .into_iter()
        .find(|s| s.1.starts_with("The language in"))
        .map_or("", |s| s.2)
}

const NOT_FOR_HOUSES: &[&str] = &["Errors", "Changes from v1", "Changes from v2", "Versioning"];

fn guide(_: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        topic: Option<String>,
    }
    let a: A = args(v)?;
    let step = "Read the language guide";
    let topics: Vec<_> = sections(LANGUAGE)
        .into_iter()
        .skip(1)
        .filter(|s| !NOT_FOR_HOUSES.contains(&s.1))
        .collect();
    let topic = a.topic.unwrap_or_default();
    let topic = topic.trim();
    let list = || {
        let names: Vec<&str> = topics.iter().map(|s| s.1).collect();
        format!("Topics:\n{}", names.join("\n"))
    };
    if topic.is_empty() {
        return answer(step, list());
    }
    if let Some(name) = connectors::BUILTIN_TYPES.iter().find(|b| same(b, topic)) {
        return answer(step, block(name));
    }
    let low = topic.to_lowercase();
    let found = topics.iter().position(|s| same(s.1, topic)).or_else(|| {
        topics
            .iter()
            .position(|s| s.1.to_lowercase().contains(&low))
    });
    if let Some(i) = found {
        // with what is below it
        let parts: Vec<&str> = std::iter::once(topics[i].2)
            .chain(
                topics[i + 1..]
                    .iter()
                    .take_while(|s| s.0 > topics[i].0)
                    .map(|s| s.2),
            )
            .collect();
        return answer(step, parts.concat());
    }
    let types = loxone_config::blockdoc::search(topic);
    if types.is_empty() {
        bail!("No topic and no block type fits {topic:?}. {}", list());
    }
    let types: Vec<String> = types
        .iter()
        .map(|t| {
            format!(
                "{t}: {}",
                loxone_config::blockdoc::summary(t).unwrap_or_default()
            )
        })
        .collect();
    answer(step, format!("Block types:\n{}", types.join("\n")))
}

fn block(name: &str) -> String {
    let mut out = format!(
        "{name}: {}\n",
        loxone_config::blockdoc::summary(name).unwrap_or_default()
    );
    for p in connectors::builtin(name).unwrap_or_default() {
        let meta = loxone_config::port_meta::port_meta(name, p.key);
        let dir = match p.dir {
            connectors::PortDir::Input => "input",
            connectors::PortDir::Output => "output",
            connectors::PortDir::Param => "parameter",
            connectors::PortDir::Api => "api",
        };
        let _ = write!(out, "  {} ({dir}", p.name);
        if let Some(u) = meta.and_then(|m| m.unit) {
            let _ = write!(out, ", {u}");
        }
        let _ = writeln!(
            out,
            ") {}",
            loxone_config::port_doc::describe(name, p.key).unwrap_or_default()
        );
    }
    let more = connectors::attr_params(name);
    if !more.is_empty() {
        let _ = writeln!(out, "  More parameters: {}", more.join(", "));
    }
    out
}

// ── Changing ──────────────────────────────────────────────────────────────────

fn edit(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        file: String,
        old: String,
        new: String,
    }
    let a: A = args(v)?;
    let (name, _) = file(t, &a.file)?;
    if !name.ends_with(".loxl") {
        bail!("You can only change .loxl files.");
    }
    t.change(|t, ws| {
        let text = ws.files.get(&name).context("The file is gone.")?;
        let new = t.redact.edit(&name, text, &a.old, &a.new)?;
        if new == *text {
            bail!("That changes nothing.");
        }
        ws.files.insert(name.clone(), new);
        Ok(())
    })?;
    answer("Changed the source", t.compiled())
}

fn change_moods(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct Change {
        mood: String,
        rename: Option<String>,
        #[serde(default)]
        remove: bool,
        #[serde(default)]
        lamps: BTreeMap<u8, moods::Level>,
    }
    #[derive(Deserialize)]
    struct A {
        light: String,
        changes: Vec<Change>,
    }
    let a: A = args(v)?;
    if a.changes.is_empty() {
        bail!("Give at least one change.");
    }
    let c = t.find(&a.light)?;
    let uuid = text(&c["uuid"]).to_string();
    let n = a.changes.len();
    t.change(|_, ws| {
        let compiled = ws.compile()?;
        let view = moods::view(ws, &compiled, &uuid, &c)?;
        let mut edits: Vec<moods::MoodEdit> = view
            .moods
            .iter()
            .map(|m| moods::MoodEdit {
                name: m.name.clone(),
                was: Some(m.name.clone()),
                levels: m.levels.clone(),
            })
            .collect();
        for x in a.changes {
            if let Some(no) = x
                .lamps
                .keys()
                .find(|n| !view.circuits.iter().any(|c| c.n == **n))
            {
                bail!("The light has no lamp {no}.");
            }
            let at = edits.iter().position(|e| same(&e.name, &x.mood));
            match at {
                Some(i) if x.remove => {
                    let fixed = edits[i]
                        .was
                        .as_ref()
                        .is_some_and(|w| view.moods.iter().any(|m| m.fixed && m.name == *w));
                    if fixed {
                        bail!(
                            "The light needs the mood {:?}. It can change, but not go.",
                            x.mood
                        );
                    }
                    edits.remove(i);
                }
                Some(i) => {
                    edits[i].levels.extend(x.lamps);
                    if let Some(new) = x.rename {
                        edits[i].name = new;
                    }
                }
                None if x.remove || x.rename.is_some() => {
                    bail!("The light has no mood {:?}.", x.mood)
                }
                None => edits.push(moods::MoodEdit {
                    name: x.mood,
                    was: None,
                    levels: x.lamps,
                }),
            }
        }
        moods::edit(ws, &compiled, &uuid, &edits)
    })?;
    let step = match n {
        1 => format!("Changed a mood of {}", text(&c["name"])),
        n => format!("Changed {n} moods of {}", text(&c["name"])),
    };
    answer(step, t.compiled())
}

/// What is hidden must not come back as text.
fn open(v: &Value) -> Result<()> {
    if v.to_string().contains('⟦') {
        bail!(
            "loxli hides this part, and you cannot write it. Leave it out, so that it stays as it is."
        );
    }
    Ok(())
}

impl Turn {
    /// Look at the source as the turn changed it.
    fn look<T: serde::Serialize>(
        &self,
        f: impl FnOnce(&Workspace, &Compiled, &std::collections::HashMap<String, String>) -> Result<T>,
    ) -> Result<Value> {
        let ws = self.workspace(&self.draft)?;
        let c = ws.compile()?;
        Ok(json!(f(&ws, &c, &super::super::names(&self.app))?))
    }

    fn switches(&self) -> Result<Value> {
        self.look(|ws, c, names| switches::view(&c.doc, Some((ws, c)), names))
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn keys(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        room: Option<String>,
    }
    let a: A = args(v)?;
    let room = a.room.filter(|r| !r.trim().is_empty());
    let view = t.switches()?;
    let mut out = String::new();
    for p in list(&view["panels"]) {
        let here = text(&p["room"]);
        if room.as_ref().is_some_and(|r| !same(r, here)) {
            continue;
        }
        let _ = writeln!(out, "{} ({here})", text(&p["name"]));
        for k in list(&p["keys"]) {
            let mut acts: Vec<String> = list(&k["acts"])
                .map(|x| {
                    let fixed = if x["editable"] == true {
                        ""
                    } else {
                        " (fixed)"
                    };
                    format!("{}: {}{fixed}", text(&x["name"]), text(&x["does"]))
                })
                .collect();
            acts.extend(list(&k["logic"]).map(|x| format!("logic {:?}", text(&x["name"]))));
            let does = if acts.is_empty() {
                "nothing".into()
            } else {
                acts.join("; ")
            };
            let _ = writeln!(
                out,
                "  {} id {}: {does}",
                text(&k["name"]),
                text(&k["uuid"])
            );
        }
    }
    if out.is_empty() {
        out.push_str("There are none.");
    }
    answer("Looked at the wall switches", t.safe(&out))
}

fn key(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct Act {
        target: String,
        action: String,
    }
    #[derive(Deserialize)]
    struct A {
        key: String,
        #[serde(default)]
        add: Vec<Act>,
        #[serde(default)]
        remove: Vec<Act>,
    }
    open(&v)?;
    let a: A = args(v)?;
    if a.add.is_empty() && a.remove.is_empty() {
        bail!("Say what to add or remove.");
    }
    let name = t.change(|t, ws| {
        let c = ws.compile()?;
        let names = super::super::names(&t.app);
        let view = json!(switches::view(&c.doc, Some((ws, &c)), &names)?);
        let (panel, k) = list(&view["panels"])
            .flat_map(|p| list(&p["keys"]).map(move |k| (p, k)))
            .find(|(_, k)| k["uuid"] == a.key)
            .context("There is no such key. Look for it with `keys`.")?;
        let mut acts: Vec<switches::Act> = list(&k["acts"])
            .map(|x| serde_json::from_value(x.clone()))
            .collect::<Result<_, _>>()?;
        let target = |id: &str| -> Result<&Value> {
            let fits = |x: &&Value| x["uuid"] == id.trim() || same(text(&x["name"]), id);
            let found: Vec<&Value> = list(&view["targets"]).filter(fits).collect();
            match found[..] {
                [one] => Ok(one),
                [] => bail!("A key cannot control {id:?}."),
                _ => bail!("Several things are called {id:?}. Give the id, from `house`."),
            }
        };
        let action = |x: &Value, word: &str| -> Result<String> {
            let all: Vec<&str> = list(&x["actions"]).map(|x| text(&x["does"])).collect();
            list(&x["actions"])
                .find(|x| x["id"] == word || same(text(&x["does"]), word))
                .map(|x| text(&x["id"]).to_string())
                .with_context(|| {
                    format!(
                        "{} cannot do {word:?}, but: {}",
                        text(&x["name"]),
                        all.join(", ")
                    )
                })
        };
        for x in &a.remove {
            let of = target(&x.target)?;
            let id = action(of, &x.action)?;
            let at = acts
                .iter()
                .position(|y| of["uuid"] == y.target && y.action == id)
                .context("The key does not do that.")?;
            acts.remove(at);
        }
        for x in &a.add {
            let of = target(&x.target)?;
            acts.push(switches::Act {
                target: text(&of["uuid"]).to_string(),
                action: action(of, &x.action)?,
            });
        }
        let name = format!("{}, {}", text(&panel["name"]), text(&k["name"]));
        switches::edit(ws, &c, &a.key, &acts)?;
        Ok(name)
    })?;
    answer(format!("Changed {name}"), t.compiled())
}

fn thing_settings(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        id: String,
        #[serde(default)]
        changes: Vec<settings::SettingEdit>,
    }
    let a: A = args(v)?;
    let c = t.find(&a.id)?;
    let (uuid, name) = (text(&c["uuid"]).to_string(), text(&c["name"]).to_string());
    if !a.changes.is_empty() {
        t.change(|_, ws| settings::edit(ws, &*ws.compile()?, &uuid, &a.changes))?;
        return answer(format!("Changed the settings of {name}"), t.compiled());
    }
    let view = t.look(|ws, c, names| settings::view(&c.doc, Some((ws, c)), &uuid, names))?;
    let mut out = String::new();
    for s in list(&view["settings"]) {
        let _ = write!(
            out,
            "{} ({}) = {} {}, from {} to {}",
            text(&s["key"]),
            text(&s["name"]),
            s["value"],
            text(&s["unit"]),
            s["min"],
            s["max"]
        );
        for (n, x) in list(&s["choices"]).enumerate() {
            let _ = write!(out, "; {n}: {}", text(x));
        }
        if s["connected"] == true {
            out.push_str("; fixed, logic decides it");
        }
        if s["shared"].as_u64() > Some(1) {
            let _ = write!(out, "; {} share it", s["shared"]);
        }
        out.push('\n');
    }
    for f in list(&view["facts"]) {
        let _ = writeln!(out, "{}", text(f));
    }
    if out.is_empty() {
        out.push_str("It has no settings here.");
    }
    answer(format!("Looked at the settings of {name}"), t.safe(&out))
}

fn all_rules(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        find: Option<String>,
    }
    let a: A = args(v)?;
    let view = t.look(|ws, c, names| rules::view(&c.doc, Some((ws, c)), names))?;
    let mut out = String::from("Rules (without an id: only the Loxone app changes them):\n");
    for r in list(&view["rules"]) {
        let _ = writeln!(out, "{r}");
    }
    let find = a.find.unwrap_or_default().to_lowercase();
    let used = view["rules"].to_string();
    out.push_str("Things:\n");
    for x in list(&view["targets"]) {
        let of = format!("{} {}", text(&x["name"]), text(&x["room"]));
        let hit = !find.trim().is_empty()
            && find
                .split_whitespace()
                .all(|w| of.to_lowercase().contains(w));
        if hit || used.contains(text(&x["uuid"])) {
            let _ = writeln!(out, "{x}");
        }
    }
    let _ = writeln!(out, "Operating modes: {}", view["modes"]);
    answer("Looked at the automations", t.safe(&out))
}

fn rule(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        id: Option<String>,
        title: Option<String>,
        active: Option<bool>,
        groups: Option<Vec<Vec<rules::Cond>>>,
        then: Option<Vec<rules::Do>>,
        #[serde(default)]
        delete: bool,
    }
    open(&v)?;
    let a: A = args(v)?;
    let step = t.change(|t, ws| {
        let c = ws.compile()?;
        let id = a.id.filter(|i| !i.trim().is_empty());
        if a.delete {
            let id = id.context("Give the id, from `rules`.")?;
            rules::delete(ws, &c, &id)?;
            return Ok("Deleted an automation".to_string());
        }
        let names = super::super::names(&t.app);
        let view = rules::view(&c.doc, Some((ws, &c)), &names)?;
        let old = match &id {
            Some(id) => Some(
                view.rules
                    .into_iter()
                    .find(|r| r.id.as_ref() == Some(id))
                    .context("There is no such rule that you can change. See `rules`.")?,
            ),
            None => None,
        };
        let (title, active, groups, then) = match old {
            Some(r) => (r.title, r.active, r.groups, r.then),
            None => (String::new(), true, Vec::new(), Vec::new()),
        };
        let new = rules::RuleEdit {
            title: a.title.unwrap_or(title),
            active: a.active.unwrap_or(active),
            groups: a.groups.unwrap_or(groups),
            then: a.then.unwrap_or(then),
        };
        rules::edit(ws, &c, id.as_deref(), &new)?;
        Ok(format!("Changed the automation “{}”", new.title))
    })?;
    answer(step, t.compiled())
}

fn check(t: &mut Turn, _: Value) -> Result<Answer> {
    if !t.changed() {
        return answer("Checked the changes", "You have not changed anything.");
    }
    let mut out = t.compiled();
    if let Ok((before, after)) = t.compile() {
        let findings = |c: &Compiled| -> Result<Vec<String>> {
            let l = Logic::parse(&c.doc.to_bytes())?;
            Ok(l.lint()
                .into_iter()
                .filter(|f| f.severity == "warn")
                .map(|f| format!("{}: {}", l.label(&f.block), f.message))
                .collect())
        };
        let old = findings(&before)?;
        let new: Vec<String> = findings(&after)?
            .into_iter()
            .filter(|f| !old.contains(f))
            .collect();
        if !new.is_empty() {
            let _ = write!(out, "\n\nThis looks wrong:\n{}", t.safe(&new.join("\n")));
        }
        if careful(&before, &after)? {
            out.push_str("\n\nThis touches something delicate, such as a door, an alarm or the heating. Is it what the user asked for? Say so in your answer.");
        }
    }
    out.push_str("\n\nChanged source:");
    let (a, b) = (t.workspace(&t.before)?.files, t.workspace(&t.draft)?.files);
    for (name, new) in &b {
        let old = a.get(name).map_or("", String::as_str);
        if old != new {
            let _ = write!(
                out,
                "\n{name}\n{}",
                changed_lines(&t.redact.file(name, old), &t.redact.file(name, new))
            );
        }
    }
    answer("Checked the changes", out)
}

/// Whether a step needs a second thought.
pub fn careful(before: &Compiled, after: &Compiled) -> Result<bool> {
    Ok(!outside::delicate(&before.doc, &after.doc)?.is_empty())
}

/// What is between the same start and the same end of two texts.
fn changed_lines(a: &str, b: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let mut out = String::new();
    for l in &a[start..a.len() - end] {
        let _ = writeln!(out, "-{l}");
    }
    for l in &b[start..b.len() - end] {
        let _ = writeln!(out, "+{l}");
    }
    out
}

fn start_over(t: &mut Turn, _: Value) -> Result<Answer> {
    t.draft = t.before.clone();
    t.logic = None;
    t.apply = false;
    answer("Took the changes back", "All your changes are gone.")
}

fn apply(t: &mut Turn, _: Value) -> Result<Answer> {
    if t.draft.files.is_empty() && t.app.draft.lock().unwrap().files.is_empty() {
        bail!("There is nothing to apply. Change something first.");
    }
    t.apply = true;
    answer(
        "Applies it when done",
        "It is applied when you finish, unless the owner has to confirm it. The app shows them which.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_has_the_language() {
        assert!(language().contains("moods"), "{}", language());
        let heads = sections(LANGUAGE);
        assert!(heads.len() > 30);
        assert!(
            heads
                .iter()
                .any(|s| s.1.starts_with("`rule`") && s.2.contains("then"))
        );
        assert!(block("Monoflop").contains("Trigger (input"));
    }

    #[test]
    fn only_what_changed() {
        assert_eq!(changed_lines("a\nb\nc", "a\nx\nc"), "-b\n+x\n");
        assert_eq!(changed_lines("a\na", "a\na\na"), "+a\n");
    }
}
