//! Automations: the rules of the app's Automatic Designer, the schedules of
//! timers, and pulses at a time of day.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail};
use loxone_config::LoxoneDoc;
use loxone_config::logic::{
    CmpOp, Day, Interval, Item, ModeName, RemovedDecl, RuleDecl, RuleItem, RuleStmt, RuleStmtKind,
    ScheduleItem, ScheduleLine, read_rule, rule_targets,
};
use serde::{Deserialize, Serialize};

use super::changes::{Group, Said};
use super::guard::{self, Meant};
use super::moods;
use super::parts::Parts;
use super::workspace::{Compiled, Workspace};
use crate::logic::Logic;

#[derive(Debug, Serialize)]
pub struct View {
    pub editable: bool,
    pub rules: Vec<Rule>,
    pub schedules: Vec<Schedule>,
    /// Timers whose times the source does not say
    pub timers: Vec<String>,
    pub pulses: Vec<Pulse>,
    /// The operating modes a rule can ask for
    pub modes: Vec<String>,
    pub targets: Vec<Target>,
}

#[derive(Debug, Serialize)]
pub struct Rule {
    /// Its name in the source; `None` for a rule that is only in the app
    pub id: Option<String>,
    pub uuid: String,
    pub title: String,
    pub active: bool,
    /// Fires when all conditions of a group hold
    pub groups: Vec<Vec<Cond>>,
    pub then: Vec<Do>,
    /// Why it cannot be shown
    pub unclear: Option<String>,
    /// The source made it, so it can go too
    pub own: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Cond {
    /// Minutes since midnight
    Time {
        at: u16,
    },
    /// `mon` … `sun`
    Weekday {
        days: Vec<String>,
    },
    /// `sunrise`, `sunset`, `dawn` or `dusk`
    Sun {
        what: String,
    },
    Daylight {
        on: bool,
    },
    Mode {
        mode: String,
        on: bool,
    },
    Switch {
        target: String,
        on: bool,
    },
    /// `sunshine`, `temperature` or `wind`; `op` is `above`, `below` or `is`
    Weather {
        field: String,
        op: String,
        value: f64,
    },
    /// Anything else: stays as it is
    Other {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Do {
    Control { target: String, command: String },
    Mode { mode: String, on: bool },
    Wait { seconds: u32 },
    Notify { subject: String, text: String },
    Other { text: String },
}

#[derive(Debug, Serialize)]
pub struct Target {
    pub uuid: String,
    pub name: String,
    pub room: Option<String>,
    /// `light`, `blind`, `switch` or `central`
    pub kind: &'static str,
    pub commands: Vec<Command>,
    /// A rule can ask whether it is on
    pub asks: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Command {
    pub id: String,
    pub does: String,
}

#[derive(Debug, Serialize)]
pub struct Schedule {
    pub id: String,
    /// The timers that follow it
    pub timers: Vec<String>,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub days: Vec<String>,
    pub times: Vec<Span>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub from: u16,
    pub to: u16,
    /// What an analog timer gives
    #[serde(default)]
    pub value: Option<String>,
    /// Only after the timer got a pulse
    #[serde(default)]
    pub activate: bool,
}

#[derive(Debug, Serialize)]
pub struct Pulse {
    pub uuid: String,
    pub name: String,
    pub at: Option<u16>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuleEdit {
    pub title: String,
    pub active: bool,
    pub groups: Vec<Vec<Cond>>,
    pub then: Vec<Do>,
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const SUN: [&str; 4] = ["sunrise", "sunset", "dawn", "dusk"];

// ── Reading ───────────────────────────────────────────────────────────────────

/// A line of a rule as the source writes it.
fn text(s: &RuleStmt) -> String {
    let kind = s.kind.clone();
    let decl = RuleDecl {
        slug: "x".into(),
        title: None,
        body: vec![RuleItem::Stmt(RuleStmt {
            kind,
            comment: None,
        })],
        comment: None,
        end_comment: None,
    };
    let m = loxone_config::Module {
        items: vec![Item::Rule(decl)],
    };
    m.to_text().lines().nth(1).unwrap_or_default().trim().into()
}

fn days(words: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in DAYS {
        let weekend = d == "sat" || d == "sun";
        if words.iter().any(|w| match w.as_str() {
            "daily" => true,
            "weekdays" => !weekend,
            "weekend" => weekend,
            w => w == d,
        }) {
            out.push(d.into());
        }
    }
    out
}

fn words(days: &[String]) -> Vec<String> {
    let all = |from: usize, to: usize| days.len() == to - from && days == &DAYS[from..to];
    match () {
        () if all(0, 7) => vec!["daily".into()],
        () if all(0, 5) => vec!["weekdays".into()],
        () if all(5, 7) => vec!["weekend".into()],
        () => days.to_vec(),
    }
}

fn mode_title(logic: &Logic, m: &ModeName) -> String {
    match m {
        ModeName::Slug(uuid) => logic
            .blocks
            .get(uuid)
            .map_or(uuid.clone(), |b| b.title.clone()),
        ModeName::Title(t) => t.clone(),
    }
}

fn cond(s: &RuleStmt, logic: &Logic) -> Cond {
    let other = || Cond::Other {
        text: text(s).trim_start_matches("when ").to_string(),
    };
    match &s.kind {
        RuleStmtKind::Time(at) => Cond::Time { at: *at },
        RuleStmtKind::Weekday(w) => Cond::Weekday { days: days(w) },
        RuleStmtKind::Sun(what) => Cond::Sun { what: what.clone() },
        RuleStmtKind::Daylight(on) => Cond::Daylight { on: *on },
        RuleStmtKind::Mode { mode, on } => Cond::Mode {
            mode: mode_title(logic, mode),
            on: *on,
        },
        RuleStmtKind::State {
            target,
            state,
            op: CmpOp::Eq,
            value,
        } if state == "active" && (value == "on" || value == "off") => Cond::Switch {
            target: target.clone(),
            on: value == "on",
        },
        RuleStmtKind::Weather { field, op, value } => {
            let number = match value.as_str() {
                "on" => Some(1.0),
                "off" => Some(0.0),
                v => v.parse().ok(),
            };
            let op = match op {
                CmpOp::Gt => "above",
                CmpOp::Lt => "below",
                CmpOp::Eq if field == "sunshine" => "is",
                _ => return other(),
            };
            match number {
                Some(value) if ["sunshine", "temperature", "wind"].contains(&field.as_str()) => {
                    Cond::Weather {
                        field: field.clone(),
                        op: op.into(),
                        value,
                    }
                }
                _ => other(),
            }
        }
        _ => other(),
    }
}

fn action(s: &RuleStmt, logic: &Logic) -> Do {
    let other = || Do::Other {
        text: text(s).trim_start_matches("then ").to_string(),
    };
    match &s.kind {
        RuleStmtKind::Then { target, command } => Do::Control {
            target: target.clone(),
            command: command.clone(),
        },
        RuleStmtKind::ThenMode { mode, on } => Do::Mode {
            mode: mode_title(logic, mode),
            on: *on,
        },
        RuleStmtKind::Wait(t) => match t.strip_suffix('s').and_then(|n| n.parse().ok()) {
            Some(seconds) => Do::Wait { seconds },
            None => other(),
        },
        RuleStmtKind::Notify { subject, text } => Do::Notify {
            subject: subject.clone(),
            text: text.clone(),
        },
        _ => other(),
    }
}

/// Each condition and action with its line in the rule.
type Read<'a> = (Vec<Vec<(Cond, &'a RuleStmt)>>, Vec<(Do, &'a RuleStmt)>);

fn pieces<'a>(decl: &'a RuleDecl, logic: &Logic) -> Read<'a> {
    let (mut groups, mut then) = (vec![Vec::new()], Vec::new());
    for s in decl.stmts() {
        match &s.kind {
            RuleStmtKind::Active(_) => {}
            RuleStmtKind::Or => groups.push(Vec::new()),
            RuleStmtKind::Then { .. }
            | RuleStmtKind::ThenMode { .. }
            | RuleStmtKind::Notify { .. }
            | RuleStmtKind::Mail { .. }
            | RuleStmtKind::Wait(_)
            | RuleStmtKind::Message { .. } => then.push((action(s, logic), s)),
            _ => groups
                .last_mut()
                .expect("never empty")
                .push((cond(s, logic), s)),
        }
    }
    (groups, then)
}

fn active(decl: &RuleDecl) -> bool {
    !(decl.stmts()).any(|s| matches!(s.kind, RuleStmtKind::Active(false)))
}

fn target_kind(control_type: &str) -> Option<&'static str> {
    Some(match control_type {
        "LightControllerV2" => "light",
        "Jalousie" => "blind",
        "CentralLightController" | "CentralJalousie" => "central",
        "Switch" | "Pushbutton" | "TimedSwitch" => "switch",
        _ => return None,
    })
}

/// What a command does, in words.
fn does(control_type: &str, command: &str) -> Option<&'static str> {
    Some(match (control_type, command) {
        ("LightControllerV2" | "CentralLightController", "on") => "all on",
        ("LightControllerV2" | "CentralLightController", "reset") => "off",
        ("Jalousie" | "CentralJalousie", "fullup") => "open",
        ("Jalousie" | "CentralJalousie", "fulldown") => "close",
        ("Jalousie" | "CentralJalousie", "shade") => "shade, slightly open",
        ("Jalousie" | "CentralJalousie", "stop") => "stop",
        ("Jalousie" | "CentralJalousie", "auto") => "start the sun automatic",
        ("Jalousie" | "CentralJalousie", "noauto") => "stop the sun automatic",
        ("Switch" | "Pushbutton", "on") => "on",
        ("Switch" | "Pushbutton" | "TimedSwitch", "off") => "off",
        ("Pushbutton", "pulse") => "press",
        ("TimedSwitch", "pulse") => "start",
        _ => return None,
    })
}

fn targets(doc: &LoxoneDoc, logic: &Logic, names: &HashMap<String, String>) -> Vec<Target> {
    let known = rule_targets(doc);
    let mut out = Vec::new();
    for o in doc.objects() {
        let Some(t) = known.get(&o.uuid.to_ascii_lowercase()) else {
            continue;
        };
        let Some(kind) = target_kind(&t.control_type) else {
            continue;
        };
        let mut commands: Vec<Command> = Vec::new();
        for c in &t.commands {
            if let Some(d) = does(&t.control_type, c)
                && !commands.iter().any(|x| x.id == *c)
            {
                commands.push(Command {
                    id: c.to_string(),
                    does: d.into(),
                });
            }
        }
        if kind == "light"
            && let Ok(m) = moods::controller(doc, &o.uuid).and_then(moods::moods_of)
        {
            for mood in m.moods.iter().filter(|m| !m.is_off()) {
                if let Some(id) = &mood.sid {
                    commands.push(Command {
                        id: format!("changeTo/{id}"),
                        does: format!("mood \"{}\"", mood.name),
                    });
                }
            }
        }
        out.push(Target {
            name: names.get(&o.uuid).cloned().unwrap_or(logic.label(&o.uuid)),
            room: logic.blocks.get(&o.uuid).and_then(|b| b.room.clone()),
            kind,
            asks: kind == "switch" && t.states.contains(&"active"),
            commands,
            uuid: o.uuid,
        });
    }
    out.sort_by_key(|t| (t.room.clone(), t.name.to_lowercase()));
    out
}

/// What a rule says, or why loxli cannot read it.
type Declared = std::result::Result<RuleDecl, String>;

/// The rules of a program: UUID, title and, if loxli understands it, what it says.
fn rules(doc: &LoxoneDoc) -> BTreeMap<String, (String, Declared)> {
    doc.objects()
        .into_iter()
        .filter(|o| o.block_type == "AutopilotRule")
        .map(|o| {
            let decl = read_rule(doc, &o.uuid);
            (o.uuid, (o.title.unwrap_or_default(), decl))
        })
        .collect()
}

/// The rules the source declares: UUID → name, and whether it made them.
fn declared(parts: &Parts, c: &Compiled) -> HashMap<String, (String, bool)> {
    (parts.files.iter())
        .flat_map(|(_, m)| m.rule_decls())
        .filter_map(|d| {
            let own = d.title.is_some();
            let uuid = match own {
                true => c.lock.rules.get(&d.slug)?.clone(),
                false => c.lock.externals.get(&d.slug)?.uuid.to_string(),
            };
            Some((uuid, (d.slug.clone(), own)))
        })
        .collect()
}

/// Everything the page of automations shows.
pub fn view(
    doc: &LoxoneDoc,
    source: Option<(&Workspace, &Compiled)>,
    names: &HashMap<String, String>,
) -> Result<View> {
    let logic = Logic::parse(&doc.to_bytes())?;
    let parts = source
        .map(|(ws, c)| Parts::new(ws, c, &logic))
        .transpose()?;
    let declared = match (&parts, source) {
        (Some(p), Some((_, c))) => declared(p, c),
        _ => HashMap::new(),
    };
    let mut out: Vec<Rule> = rules(doc)
        .into_iter()
        .map(|(uuid, (title, decl))| {
            let source = declared.get(&uuid);
            let mut r = Rule {
                id: source.map(|s| s.0.clone()),
                own: source.is_some_and(|s| s.1),
                uuid: uuid.clone(),
                title,
                active: true,
                groups: Vec::new(),
                then: Vec::new(),
                unclear: None,
            };
            match decl {
                Ok(d) => {
                    let (groups, then) = pieces(&d, &logic);
                    r.active = active(&d);
                    r.groups = groups
                        .into_iter()
                        .map(|g| g.into_iter().map(|x| x.0).collect())
                        .collect();
                    r.then = then.into_iter().map(|x| x.0).collect();
                }
                Err(e) => {
                    let el = logic.autopilot_rules().into_iter().find(|x| x.uuid == uuid);
                    r.active = el.and_then(|x| x.active).unwrap_or(false);
                    r.unclear = Some(e);
                }
            }
            r
        })
        .collect();
    out.sort_by_key(|r| (r.id.is_none(), r.title.to_lowercase()));

    let mut schedules = Vec::new();
    let mut followed = Vec::new();
    let timer = |uuid: &str| names.get(uuid).cloned().unwrap_or(logic.label(uuid));
    if let Some(p) = &parts {
        for s in p.files.iter().flat_map(|(_, m)| m.schedules()) {
            let uuids = followers(p, &s.name);
            schedules.push(Schedule {
                id: s.name.clone(),
                timers: uuids.iter().map(|u| timer(u)).collect(),
                lines: s.lines().map(line).collect(),
            });
            followed.extend(uuids);
        }
    }
    let of = |typ: &str| {
        let mut all: Vec<_> = doc
            .objects()
            .into_iter()
            .filter(|o| o.block_type == typ)
            .collect();
        all.sort_by_key(|o| o.title.clone());
        all
    };
    Ok(View {
        editable: source.is_some(),
        rules: out,
        schedules,
        timers: of("DayTimer")
            .into_iter()
            .filter(|o| !followed.contains(&o.uuid))
            .map(|o| timer(&o.uuid))
            .collect(),
        pulses: of("PulseAt")
            .into_iter()
            .map(|o| Pulse {
                at: doc
                    .element_at(&o.path)
                    .and_then(|el| el.attr("Sec")?.parse::<u32>().ok())
                    .map(|s| (s / 60) as u16),
                name: timer(&o.uuid),
                uuid: o.uuid,
            })
            .collect(),
        modes: of("Mode").into_iter().filter_map(|o| o.title).collect(),
        targets: targets(doc, &logic, names),
    })
}

/// The timers that follow a schedule.
fn followers(p: &Parts, schedule: &str) -> Vec<String> {
    (p.files.iter())
        .flat_map(|(_, m)| &m.items)
        .filter_map(|i| match i {
            Item::ScheduleClaim(c) if c.schedule == schedule => p.uuid(&c.slug).map(String::from),
            _ => None,
        })
        .collect()
}

fn line(l: &ScheduleLine) -> Line {
    Line {
        days: l.days.iter().map(Day::to_string).collect(),
        times: (l.intervals.iter())
            .map(|i| Span {
                from: i.from,
                to: i.to,
                value: i.value.clone(),
                activate: i.activate,
            })
            .collect(),
    }
}

// ── Changing ──────────────────────────────────────────────────────────────────

/// Where the source has a rule: file and item.
fn find(parts: &Parts, id: &str) -> Result<(usize, usize)> {
    (parts.files.iter().enumerate())
        .find_map(|(f, (_, m))| {
            let of = |i: &Item| matches!(i, Item::Rule(r) if r.slug == id);
            Some((f, m.items.iter().position(of)?))
        })
        .context("The source does not have this automation")
}

fn container(doc: &LoxoneDoc) -> impl Iterator<Item = String> {
    (doc.objects().into_iter())
        .filter(|o| o.block_type == "AutoPilot")
        .map(|o| o.uuid)
}

/// What may change when a rule does.
fn meant(c: &Compiled, uuid: Option<&str>) -> Meant {
    Meant {
        // what the rules watch is connected to their container
        wired: container(&c.doc).collect(),
        settings: uuid
            .into_iter()
            .map(|u| (u.into(), String::new()))
            .collect(),
        renamed: uuid.into_iter().map(String::from).collect(),
        ..Meant::default()
    }
}

/// Change an automation, or make a new one (`id` is `None`).
pub fn edit(ws: &mut Workspace, c: &Compiled, id: Option<&str>, edit: &RuleEdit) -> Result<()> {
    let title = edit.title.trim();
    if title.is_empty() || title.chars().count() > 60 || title.chars().any(char::is_control) {
        bail!("The automation needs a name of up to 60 characters");
    }
    if edit.then.is_empty() {
        bail!("Say what shall happen");
    }
    if edit.groups.is_empty() || edit.groups.iter().any(Vec::is_empty) {
        bail!("Say when it shall happen");
    }
    let logic = Logic::parse(&c.doc.to_bytes())?;
    let mut parts = Parts::new(ws, c, &logic)?;
    let declared = declared(&parts, c);
    let uuid = (declared.iter())
        .find(|(_, (slug, _))| Some(slug.as_str()) == id)
        .map(|(u, _)| u.clone());
    let all = rules(&c.doc);
    if all
        .iter()
        .any(|(u, r)| r.0 == title && Some(u) != uuid.as_ref())
    {
        bail!("There already is an automation \"{title}\"");
    }
    if id.is_none() && all.is_empty() {
        bail!(
            "The Loxone app decides where automations live. Make one there first, then check for changes from outside."
        );
    }
    let was = match &uuid {
        Some(u) => Some(match &all[u].1 {
            Ok(d) => d.clone(),
            Err(e) => bail!("loxli cannot change this automation: {e}"),
        }),
        None => None,
    };
    let at = match id {
        Some(id) => Some(find(&parts, id)?),
        None => None,
    };
    if uuid.is_none() && id.is_some() {
        bail!("The source does not have this automation");
    }
    let file = match at {
        Some((f, _)) => f,
        // with the other rules
        None => (parts.files.iter())
            .position(|(_, m)| m.rule_decls().next().is_some())
            .or(parts.files.len().checked_sub(1))
            .context("The project has no source")?,
    };

    let mut new = Vec::new();
    let mut w = Writer {
        parts: &mut parts,
        logic: &logic,
        doc: &c.doc,
        file,
        was: was.as_ref(),
    };
    new.push(RuleStmtKind::Active(edit.active));
    for (n, g) in edit.groups.iter().enumerate() {
        if n > 0 {
            new.push(RuleStmtKind::Or);
        }
        for x in g {
            new.push(w.cond(x)?);
        }
    }
    for x in &edit.then {
        new.push(w.action(x)?);
    }

    let mut meant = meant(c, uuid.as_deref());
    match at {
        Some((f, i)) => {
            let Item::Rule(r) = &mut parts.touch(f).items[i] else {
                unreachable!("find points at a rule")
            };
            match &mut r.title {
                Some(t) => *t = title.to_string(),
                None if was.as_ref().and_then(|w| w.title.as_deref()) == Some(title) => {}
                None => bail!("Rename this automation in the Loxone app"),
            }
            // lines that stay keep their comments
            let mut old: Vec<RuleStmt> = r.stmts().cloned().collect();
            let comments = (r.body.iter())
                .filter(|i| matches!(i, RuleItem::Comment(_)))
                .cloned();
            let lines = new.into_iter().map(|kind| {
                let have = old.iter().position(|s| s.kind == kind);
                RuleItem::Stmt(match have {
                    Some(i) => old.remove(i),
                    None => RuleStmt {
                        kind,
                        comment: None,
                    },
                })
            });
            let body = comments.collect::<Vec<_>>().into_iter().chain(lines);
            let body: Vec<_> = body.collect();
            r.body = body;
        }
        None => {
            meant.objects = &["AutopilotRule"];
            let slug = parts.free(title);
            let decl = RuleDecl {
                slug,
                title: Some(title.to_string()),
                body: new
                    .into_iter()
                    .map(|kind| {
                        RuleItem::Stmt(RuleStmt {
                            kind,
                            comment: None,
                        })
                    })
                    .collect(),
                comment: None,
                end_comment: None,
            };
            parts.touch(file).items.push(Item::Rule(decl));
        }
    }
    parts.store(ws);
    check(ws, c, meant)
}

fn check(ws: &Workspace, c: &Compiled, mut meant: Meant) -> Result<()> {
    let after = ws.compile_after(c).context("This does not work")?;
    meant.wired.extend(container(&after.doc));
    guard::only(&c.doc, &after.doc, &meant)
}

struct Writer<'a, 'p> {
    parts: &'a mut Parts<'p>,
    logic: &'a Logic,
    doc: &'a LoxoneDoc,
    file: usize,
    was: Option<&'a RuleDecl>,
}

impl Writer<'_, '_> {
    fn mode(&self, title: &str) -> ModeName {
        let uuid = (self.doc.objects().into_iter())
            .find(|o| o.block_type == "Mode" && o.title.as_deref() == Some(title))
            .map(|o| o.uuid);
        match uuid.and_then(|u| self.parts.name_of(&u)) {
            Some(slug) => ModeName::Slug(slug),
            None => ModeName::Title(title.to_string()),
        }
    }

    /// The name of what a rule controls or watches.
    fn target(&mut self, uuid: &str) -> Result<String> {
        if !self.logic.blocks.contains_key(uuid) {
            bail!("The Miniserver does not have that");
        }
        self.parts.name(uuid, self.file)
    }

    /// A line of the rule as it was, in the words of the source.
    fn kept(&mut self, found: Option<RuleStmtKind>) -> Result<RuleStmtKind> {
        let mut kind = found.context("This line was not in the automation")?;
        match &mut kind {
            RuleStmtKind::State { target, .. } | RuleStmtKind::Then { target, .. } => {
                *target = self.target(target)?;
            }
            _ => {}
        }
        Ok(kind)
    }

    fn cond(&mut self, c: &Cond) -> Result<RuleStmtKind> {
        Ok(match c {
            Cond::Time { at } if *at < 24 * 60 => RuleStmtKind::Time(*at),
            Cond::Time { .. } => bail!("This is not a time of day"),
            Cond::Weekday { days } => {
                let picked: Vec<String> = DAYS
                    .iter()
                    .filter(|d| days.iter().any(|x| x == *d))
                    .map(|d| d.to_string())
                    .collect();
                if picked.is_empty() {
                    bail!("Pick a day");
                }
                RuleStmtKind::Weekday(words(&picked))
            }
            Cond::Sun { what } if SUN.contains(&what.as_str()) => RuleStmtKind::Sun(what.clone()),
            Cond::Sun { .. } => bail!("This is not a time of the sun"),
            Cond::Daylight { on } => RuleStmtKind::Daylight(*on),
            Cond::Mode { mode, on } => RuleStmtKind::Mode {
                mode: self.mode(mode),
                on: *on,
            },
            Cond::Switch { target, on } => RuleStmtKind::State {
                target: self.target(target)?,
                state: "active".into(),
                op: CmpOp::Eq,
                value: if *on { "on" } else { "off" }.into(),
            },
            Cond::Weather { field, op, value } => {
                let (op, value) = match (field.as_str(), op.as_str()) {
                    ("sunshine", _) => (CmpOp::Eq, if *value != 0.0 { "on" } else { "off" }.into()),
                    ("temperature" | "wind", "above") => (CmpOp::Gt, value.to_string()),
                    ("temperature" | "wind", "below") => (CmpOp::Lt, value.to_string()),
                    _ => bail!("The weather cannot be asked that"),
                };
                RuleStmtKind::Weather {
                    field: field.clone(),
                    op,
                    value,
                }
            }
            Cond::Other { .. } => {
                let logic = self.logic;
                let found = self.was.and_then(|d| {
                    let (groups, _) = pieces(d, logic);
                    (groups.iter().flatten().find(|x| x.0 == *c)).map(|x| x.1.kind.clone())
                });
                self.kept(found)?
            }
        })
    }

    fn action(&mut self, d: &Do) -> Result<RuleStmtKind> {
        Ok(match d {
            Do::Control { target, command } => {
                let had = self.was.is_some_and(|w| {
                    let (_, then) = pieces(w, self.logic);
                    then.iter().any(|x| x.0 == *d)
                });
                let can = || {
                    targets(self.doc, self.logic, &HashMap::new())
                        .iter()
                        .any(|t| t.uuid == *target && t.commands.iter().any(|x| x.id == *command))
                };
                if !had && !can() {
                    bail!("An automation cannot do that");
                }
                RuleStmtKind::Then {
                    target: self.target(target)?,
                    command: command.clone(),
                }
            }
            Do::Mode { mode, on } => RuleStmtKind::ThenMode {
                mode: self.mode(mode),
                on: *on,
            },
            Do::Wait { seconds } if (1..=86400).contains(seconds) => {
                RuleStmtKind::Wait(format!("{seconds}s"))
            }
            Do::Wait { .. } => bail!("It can wait between 1 second and 24 hours"),
            Do::Notify { subject, text } if !subject.trim().is_empty() => RuleStmtKind::Notify {
                subject: subject.clone(),
                text: text.clone(),
            },
            Do::Notify { .. } => bail!("The message needs a subject"),
            Do::Other { .. } => {
                let logic = self.logic;
                let found = self.was.and_then(|w| {
                    let (_, then) = pieces(w, logic);
                    then.iter().find(|x| x.0 == *d).map(|x| x.1.kind.clone())
                });
                self.kept(found)?
            }
        })
    }
}

/// Delete an automation that the source made.
pub fn delete(ws: &mut Workspace, c: &Compiled, id: &str) -> Result<()> {
    let logic = Logic::parse(&c.doc.to_bytes())?;
    let mut parts = Parts::new(ws, c, &logic)?;
    let (f, i) = find(&parts, id)?;
    let uuid = (declared(&parts, c).into_iter())
        .find(|(_, (slug, _))| slug == id)
        .map(|(u, _)| u);
    if !matches!(&parts.files[f].1.items[i], Item::Rule(r) if r.title.is_some()) {
        bail!("Delete this automation in the Loxone app");
    }
    // only what the Miniserver has must be taken away there
    let there = uuid
        .as_deref()
        .is_some_and(|u| c.base.objects().iter().any(|o| o.uuid == u));
    let m = parts.touch(f);
    if there {
        m.items[i] = Item::Removed(RemovedDecl {
            slug: id.to_string(),
            comment: None,
        });
    } else {
        m.items.remove(i);
    }
    parts.store(ws);
    let mut meant = meant(c, uuid.as_deref());
    meant.objects = &["AutopilotRule"];
    check(ws, c, meant)
}

/// Give a schedule these times.
pub fn edit_schedule(ws: &mut Workspace, c: &Compiled, id: &str, lines: &[Line]) -> Result<()> {
    const WORDS: &[&str] = &[
        "mon", "tue", "wed", "thu", "fri", "sat", "sun", "weekdays", "weekend", "daily", "holiday",
        "vacation", "dayoff", "heating", "cooling",
    ];
    let logic = Logic::parse(&c.doc.to_bytes())?;
    let mut parts = Parts::new(ws, c, &logic)?;
    let timers = followers(&parts, id);
    let (f, i) = (parts.files.iter().enumerate())
        .find_map(|(f, (_, m))| {
            let of = |i: &Item| matches!(i, Item::Schedule(s) if s.name == id);
            Some((f, m.items.iter().position(of)?))
        })
        .context("The source does not have this schedule")?;
    let Item::Schedule(s) = &mut parts.touch(f).items[i] else {
        unreachable!("found above")
    };
    let known: Vec<Day> = s.lines().flat_map(|l| l.days.clone()).collect();
    let mut body: Vec<ScheduleItem> = (s.body.iter())
        .filter(|x| matches!(x, ScheduleItem::Comment(_)))
        .cloned()
        .collect();
    for l in lines {
        if l.days.is_empty() {
            bail!("Pick a day");
        }
        let days = (l.days.iter())
            .map(|d| {
                (known.iter().find(|k| k.to_string() == *d).cloned())
                    .or_else(|| WORDS.contains(&d.as_str()).then(|| Day::Keyword(d.clone())))
                    .with_context(|| format!("{d} is not a day"))
            })
            .collect::<Result<Vec<Day>>>()?;
        let mut intervals = Vec::new();
        for t in &l.times {
            if t.from >= t.to || t.to > 24 * 60 {
                bail!("A time must end after it starts, and at midnight at the latest");
            }
            intervals.push(Interval {
                from: t.from,
                to: t.to,
                value: t.value.clone(),
                activate: t.activate,
            });
        }
        intervals.sort_by_key(|i| i.from);
        let comment = (s.lines())
            .find(|x| x.days == days)
            .and_then(|x| x.comment.clone());
        body.push(ScheduleItem::Line(ScheduleLine {
            days,
            intervals,
            comment,
        }));
    }
    s.body = body;
    parts.store(ws);
    let meant = Meant {
        settings: timers
            .into_iter()
            .map(|u| (u, "schedule".to_string()))
            .collect(),
        ..Meant::default()
    };
    let after = ws.compile_after(c).context("This does not work")?;
    guard::only(&c.doc, &after.doc, &meant)
}

/// The rules that differ between two programs: UUID, title, and the blocks and
/// modes each can act on. `None`: loxli cannot tell.
pub fn differing(a: &LoxoneDoc, b: &LoxoneDoc) -> Vec<(String, String, Option<Vec<String>>)> {
    let (old, new) = (rules(a), rules(b));
    let acts = |d: &RuleDecl| -> Vec<String> {
        d.stmts()
            .filter_map(|s| match &s.kind {
                RuleStmtKind::Then { target, .. } => Some(target.clone()),
                RuleStmtKind::ThenMode { mode, .. } => Some(match mode {
                    ModeName::Slug(x) | ModeName::Title(x) => x.clone(),
                }),
                _ => None,
            })
            .collect()
    };
    let uuids: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    uuids
        .into_iter()
        .filter(|u| old.get(*u) != new.get(*u))
        .map(|u| {
            let sides: Vec<_> = old.get(u).into_iter().chain(new.get(u)).collect();
            let title = sides.last().map_or(String::new(), |s| s.0.clone());
            let all: Option<Vec<Vec<String>>> =
                sides.iter().map(|s| s.1.as_ref().ok().map(acts)).collect();
            (u.clone(), title, all.map(|x| x.concat()))
        })
        .collect()
}

// ── What a draft changes ──────────────────────────────────────────────────────

fn clock(m: u16) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// A rule in words, a line for when and one for what.
fn describe(
    decl: &RuleDecl,
    logic: &Logic,
    doc: &LoxoneDoc,
    names: &HashMap<String, String>,
) -> Vec<String> {
    let name = |uuid: &String| names.get(uuid).cloned().unwrap_or(logic.label(uuid));
    let all = targets(doc, logic, names);
    let (groups, then) = pieces(decl, logic);
    let on = |on: bool| if on { "on" } else { "off" };
    let when: Vec<String> = groups
        .iter()
        .map(|g| {
            let words: Vec<String> = (g.iter())
                .map(|(c, _)| match c {
                    Cond::Time { at } => format!("at {}", clock(*at)),
                    Cond::Weekday { days } => words(days).join(", "),
                    Cond::Sun { what } => format!("at {what}"),
                    Cond::Daylight { on: true } => "by day".into(),
                    Cond::Daylight { on: false } => "by night".into(),
                    Cond::Mode { mode, on: true } => format!("during {mode}"),
                    Cond::Mode { mode, on: false } => format!("not during {mode}"),
                    Cond::Switch { target, on: x } => format!("{} is {}", name(target), on(*x)),
                    Cond::Weather { field, value, .. } if field == "sunshine" => {
                        if *value != 0.0 {
                            "the sun shines".into()
                        } else {
                            "the sun does not shine".into()
                        }
                    }
                    Cond::Weather { field, op, value } => format!("{field} {op} {value}"),
                    Cond::Other { text } => text.clone(),
                })
                .collect();
            words.join(" and ")
        })
        .collect();
    let what: Vec<String> = then
        .iter()
        .map(|(d, _)| match d {
            Do::Control { target, command } => {
                let does = (all.iter().find(|t| t.uuid == *target))
                    .and_then(|t| t.commands.iter().find(|x| x.id == *command))
                    .map_or(command.clone(), |x| x.does.clone());
                format!("{}: {does}", name(target))
            }
            Do::Mode { mode, on: x } => format!("{mode}: {}", on(*x)),
            Do::Wait { seconds } => format!("wait {seconds} s"),
            Do::Notify { subject, .. } => format!("message \"{subject}\""),
            Do::Other { text } => text.clone(),
        })
        .collect();
    vec![
        format!("When: {}", when.join(", or ")),
        format!("Then: {}", what.join(", ")),
    ]
}

/// What changes about automations.
pub fn changes(
    c: &Compiled,
    after: &Logic,
    names: &HashMap<String, String>,
    said: &mut Said,
) -> Vec<Group> {
    let mut out = Vec::new();
    let (old, new) = (rules(&c.base), rules(&c.doc));
    // the conditions of rules are connected to their container
    if old != new {
        said.objects.extend(container(&c.doc));
    }
    let mut group = |uuid: &str, title: &str, lines: Vec<String>| {
        out.push(Group {
            title: format!("Automation \"{title}\""),
            to: Some("/automations".into()),
            at: Some(uuid.to_string()),
            subject: format!("Automation {title}"),
            lines,
        });
    };
    for (uuid, (title, rule)) in &new {
        let before = old.get(uuid);
        if before.is_some_and(|b| b.0 == *title && b.1 == *rule) {
            continue;
        }
        let mut lines = Vec::new();
        let on = |r: &Declared| r.as_ref().ok().map(active);
        let (was, now) = (before.and_then(|b| on(&b.1)), on(rule));
        match before {
            None => lines.push("New".to_string()),
            Some((t, _)) if t != title => lines.push(format!("Renamed from \"{t}\"")),
            _ => {}
        }
        if before.is_none() && now == Some(false) || before.is_some() && was != now {
            lines.push(
                if now == Some(true) {
                    "Switched on"
                } else {
                    "Switched off"
                }
                .into(),
            );
        }
        if let Ok(d) = rule {
            let is = describe(d, after, &c.doc, names);
            let had = before
                .and_then(|b| b.1.as_ref().ok())
                .map(|d| describe(d, after, &c.doc, names))
                .unwrap_or_default();
            lines.extend(is.into_iter().filter(|l| !had.contains(l)));
        }
        if lines.is_empty() {
            // not in words: the diff says it
            continue;
        }
        said.objects.insert(uuid.clone());
        group(uuid, title, lines);
    }
    for (uuid, (title, _)) in &old {
        if !new.contains_key(uuid) {
            said.objects.insert(uuid.clone());
            group(uuid, title, vec!["Deleted".into()]);
        }
    }
    let mut times: Vec<Group> = Vec::new();
    for p in loxone_config::diff::diff(&c.base, &c.doc).param_changes {
        let Some(days) = p.port_key.strip_prefix("schedule ") else {
            continue;
        };
        said.params
            .push((p.object_uuid.clone(), p.port_key.clone()));
        let name = names
            .get(&p.object_uuid)
            .cloned()
            .unwrap_or(after.label(&p.object_uuid));
        let say = |v: &Option<String>| v.clone().unwrap_or("nothing".into());
        let line = format!("{days}: {} → {}", say(&p.from), say(&p.to));
        match times.iter_mut().find(|g| g.title == name) {
            Some(g) => g.lines.push(line),
            None => times.push(Group {
                subject: format!("Times of {name}"),
                to: Some("/automations".into()),
                at: Some(p.object_uuid.clone()),
                title: name,
                lines: vec![line],
            }),
        }
    }
    out.extend(times);
    out
}
