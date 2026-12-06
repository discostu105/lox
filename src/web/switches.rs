//! The wall switches: what a key does, and giving it something else to do.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result, bail};
use loxone_config::LoxoneDoc;
use loxone_config::port_names::{key_or_raw, name_of};
use loxone_config::xml::Element;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::guard::{self, Meant};
use super::moods;
use super::parts::{Parts, Site};
use super::workspace::{Compiled, Workspace};
use crate::logic::Logic;

#[derive(Debug, Serialize)]
pub struct View {
    pub panels: Vec<Panel>,
    pub targets: Vec<Target>,
}

#[derive(Debug, Serialize)]
pub struct Panel {
    pub id: String,
    pub name: String,
    pub room: Option<String>,
    pub keys: Vec<Key>,
}

#[derive(Debug, Serialize)]
pub struct Key {
    pub uuid: String,
    pub name: String,
    pub acts: Vec<Doing>,
    /// What else hangs on it, which cannot change here
    pub logic: Vec<Other>,
}

/// One thing a key does.
#[derive(Debug, Serialize)]
pub struct Doing {
    pub target: String,
    pub name: String,
    pub room: Option<String>,
    /// The action's name for [`Act`]
    pub action: String,
    pub does: String,
    /// What else a press can do: "Double click", "off"
    pub also: Vec<(&'static str, String)>,
    /// The source makes the connection, in a way that can be edited
    pub editable: bool,
}

#[derive(Debug, Serialize)]
pub struct Other {
    pub uuid: String,
    pub name: String,
}

/// Something a key can control.
#[derive(Debug, Serialize)]
pub struct Target {
    pub uuid: String,
    pub name: String,
    pub room: Option<String>,
    /// `light`, `blind`, `switch` or `central`
    pub kind: &'static str,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Action {
    pub id: String,
    pub does: String,
    pub also: Vec<(&'static str, String)>,
}

/// What a key shall do.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Act {
    pub target: String,
    pub action: String,
}

// ── Actions ───────────────────────────────────────────────────────────────────

fn kind_of(typ: &str) -> Option<&'static str> {
    Some(match typ {
        "LightController2" => "light",
        "AutoJalousie" => "blind",
        "CentralLight" | "CentralShade" => "central",
        "PushButton" | "PButtonT" => "switch",
        _ => return None,
    })
}

/// What the types of targets can do; a light adds its moods and lamps.
fn fixed_actions(typ: &str) -> Vec<Action> {
    const DOUBLE: &str = "Double click";
    let a = |id: &str, does: &str, also: &[(&'static str, &str)]| Action {
        id: id.into(),
        does: does.into(),
        also: also.iter().map(|(g, d)| (*g, d.to_string())).collect(),
    };
    match typ {
        "LightController2" => vec![
            a("NextMood", "next mood", &[(DOUBLE, "off")]),
            a("PrevMood", "previous mood", &[(DOUBLE, "off")]),
            a("On", "all on", &[]),
            a("Reset", "off", &[]),
        ],
        "CentralLight" => vec![
            a("NextMood", "next mood", &[]),
            a("PrevMood", "previous mood", &[]),
            a("On", "all on", &[]),
            a("Reset", "all off", &[]),
        ],
        "AutoJalousie" | "CentralShade" => {
            let mut all = vec![
                a("Toggle", "open, stop and close in turn", &[]),
                a("TriggerUp", "up while held", &[(DOUBLE, "up all the way")]),
                a(
                    "TriggerDown",
                    "down while held",
                    &[(DOUBLE, "down all the way")],
                ),
                a("EndUp", "open", &[]),
                a("EndDown", "close", &[]),
                a("Shade", "shade, slightly open", &[]),
                a("AutoShade", "start the sun automatic", &[]),
                a("Stop", "stop", &[]),
            ];
            if typ == "AutoJalousie" {
                for x in all
                    .iter_mut()
                    .filter(|x| x.id == "EndUp" || x.id == "EndDown")
                {
                    x.also = vec![("While it moves", "stop".into())];
                }
            }
            all
        }
        "PushButton" => vec![
            a("Toggle", "on and off in turn", &[]),
            a("On", "on", &[]),
            a("Reset", "off", &[]),
        ],
        "PButtonT" => vec![a("Trigger", "start", &[])],
        _ => Vec::new(),
    }
}

fn actions(doc: &LoxoneDoc, logic: &Logic, uuid: &str, typ: &str) -> Vec<Action> {
    let mut out = fixed_actions(typ);
    if typ != "LightController2" {
        return out;
    }
    if let Ok(m) = moods::controller(doc, uuid).and_then(moods::moods_of) {
        for mood in &m.moods {
            let n = mood.sid.as_deref().and_then(|s| s.parse::<u8>().ok());
            if let Some(n @ 1..=8) = n {
                out.push(Action {
                    id: format!("Sel{n}"),
                    does: format!("mood \"{}\"", mood.name),
                    also: vec![
                        ("Click again", "next mood".into()),
                        ("Hold", "add this mood".into()),
                    ],
                });
            }
        }
    }
    for lamp in moods::circuits(doc, logic, uuid, &Value::Null).unwrap_or_default() {
        if lamp.n <= 8 {
            let dims = lamp.kind != "switch";
            out.push(Action {
                id: format!("In{}", lamp.n),
                does: format!("{} on and off", lamp.name),
                also: dims
                    .then(|| ("Hold", "dim".to_string()))
                    .into_iter()
                    .collect(),
            });
        }
    }
    out
}

/// What an input of a target does; `None` for one that is no key's.
fn action(actions: &[Action], typ: &str, key: &str) -> Option<Action> {
    let port = name_of(typ, key);
    if let Some(a) = actions.iter().find(|a| a.id == port) {
        return Some(a.clone());
    }
    let does = match port.strip_prefix("Sel").or(port.strip_prefix("In")) {
        Some(n) if n.parse::<u8>().is_ok() && kind_of(typ).is_some() => match port {
            p if p.starts_with("Sel") => format!("mood {n}"),
            _ => format!("lamp {n} on and off"),
        },
        _ if port == "T5" => "each key as Loxone sets it".to_string(),
        _ => return None,
    };
    Some(Action {
        id: port.to_string(),
        does,
        also: Vec::new(),
    })
}

// ── Keys ──────────────────────────────────────────────────────────────────────

/// Devices that are nothing but keys.
const TOUCH: &[&str] = &["32771", "32773", "32799", "22", "6", "74"];
/// Devices with inputs that a key may hang on.
const INPUTS: &[&str] = &["7", "2", "5", "76"];

struct Found {
    uuid: String,
    name: String,
    panel: String,
    panel_name: String,
    room: Option<String>,
    /// A key for sure, not just an input
    touch: bool,
    /// Free inputs of this kind are worth showing
    input: bool,
    /// What the panel itself does
    tile: Vec<(String, Vec<String>)>,
}

fn parent(doc: &LoxoneDoc, path: &[usize], up: usize) -> Option<Element> {
    let path = path.get(..path.len().checked_sub(up)?)?;
    doc.element_at(path).cloned()
}

fn find_keys(doc: &LoxoneDoc, logic: &Logic) -> Vec<Found> {
    let mut out = Vec::new();
    for o in doc.objects() {
        let analog = matches!(o.block_type.as_str(), "TreeAsensor" | "LoxAIRAsensor");
        let digital = matches!(
            o.block_type.as_str(),
            "TreeSensor" | "LoxAIRsensor" | "DigitalIn"
        );
        if !analog && !digital {
            continue;
        }
        let (Some(el), Some(b)) = (doc.element_at(&o.path), logic.blocks.get(&o.uuid)) else {
            continue;
        };
        // the low battery
        if el.attr("EnoceanSubType") == Some("68") {
            continue;
        }
        let Some(mut device) = parent(doc, &o.path, 1) else {
            continue;
        };
        let panel = device.attr("U").unwrap_or_default().to_string();
        let caption = device.attr("Type") == Some("LoxDeviceCaption");
        if caption {
            device = parent(doc, &o.path, 2).unwrap_or(device);
        }
        let sub = device.attr("SubType").unwrap_or_default();
        let touch = digital && (caption || TOUCH.contains(&sub));
        let iname = o.iname.clone().unwrap_or_default();
        let n = iname.trim_start_matches(|c: char| c.is_alphabetic());
        let name = if analog {
            "All keys".to_string()
        } else if b.title == iname {
            format!("Key {n}")
        } else {
            b.title.clone()
        };
        let title = device
            .attr_decoded("Title")
            .unwrap_or_default()
            .into_owned();
        out.push(Found {
            name,
            panel_name: b.device.clone().unwrap_or(title),
            room: b.room.clone(),
            touch,
            input: digital && (INPUTS.contains(&sub) || o.block_type == "DigitalIn"),
            tile: if sub == "32799" {
                tile(&device, n, logic)
            } else {
                Vec::new()
            },
            panel,
            uuid: o.uuid,
        });
    }
    out
}

/// What a panel with a display does itself when a tile is touched.
fn tile(device: &Element, n: &str, logic: &Logic) -> Vec<(String, Vec<String>)> {
    let Some(i) = n.parse::<u8>().ok().and_then(|n| n.checked_sub(1)) else {
        return Vec::new();
    };
    let button = device
        .child_elements()
        .filter(|e| e.name == "btns")
        .flat_map(|e| e.child_elements())
        .find(|b| b.attr("i") == Some(i.to_string().as_str()));
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for f in button.into_iter().flat_map(|b| b.child_elements()) {
        let Some(api) = f.attr_decoded("api") else {
            continue;
        };
        let does = match api
            .split(';')
            .nth(1)
            .unwrap_or_default()
            .trim_end_matches(')')
        {
            "Co" => "open",
            "Cc" => "close",
            "Tg" => "toggle",
            "M+" => "next mood",
            "M-" => "previous mood",
            "So" => "shade",
            "Off" => "off",
            x if x.starts_with("Lc") => "a lamp on and off",
            x if x.starts_with("T5") => "a mood",
            _ => "a function of the panel",
        };
        let targets = f
            .attr("ctrls")
            .unwrap_or_default()
            .split(',')
            .filter(|u| logic.blocks.contains_key(*u))
            .map(String::from)
            .collect::<Vec<_>>();
        match out.iter_mut().find(|(_, t)| *t == targets) {
            Some((d, _)) if d.split(", ").any(|x| x == does) => {}
            Some((d, _)) => *d = format!("{d}, {does}"),
            None => out.push((does.to_string(), targets)),
        }
    }
    out
}

/// The blocks that only pass a key on: the key itself, and a block that
/// makes a push-button of a rocker switch.
fn sources(wires: &BTreeSet<[String; 4]>, logic: &Logic, key: &str) -> Vec<String> {
    let mut out = vec![key.to_string()];
    for [from, _, to, input] in wires {
        let passes = from == key
            && (logic.blocks.get(to))
                .is_some_and(|b| b.typ == "Switch2Button" && name_of(&b.typ, input) == "Trigger")
            && wires.iter().filter(|w| w[2] == *to).count() == 1;
        if passes {
            out.push(to.clone());
        }
    }
    out
}

/// Everything a page of switches shows. `source` is the project; without it,
/// nothing can change.
pub fn view(
    doc: &LoxoneDoc,
    source: Option<(&Workspace, &Compiled)>,
    names: &HashMap<String, String>,
) -> Result<View> {
    let logic = Logic::parse(&doc.to_bytes())?;
    let wires = logic.connections();
    let sites: Vec<Site> = match source {
        Some((ws, c)) => Parts::new(ws, c, &logic)?.sites(),
        None => Vec::new(),
    };
    let name = |uuid: &str| {
        names
            .get(uuid)
            .cloned()
            .unwrap_or_else(|| logic.label(uuid))
    };
    let mut targets: BTreeMap<String, Target> = BTreeMap::new();
    for b in logic.blocks.values() {
        if let Some(kind) = kind_of(&b.typ) {
            targets.insert(
                b.uuid.clone(),
                Target {
                    uuid: b.uuid.clone(),
                    name: name(&b.uuid),
                    room: b.room.clone(),
                    kind,
                    actions: actions(doc, &logic, &b.uuid, &b.typ),
                },
            );
        }
    }
    let rules: Vec<(String, String, String)> = doc
        .objects()
        .into_iter()
        .filter(|o| o.block_type == "AutopilotRule")
        .filter_map(|o| {
            let apc = doc.element_at(&o.path)?.attr_decoded("APC")?.into_owned();
            Some((o.uuid, o.title.unwrap_or_default(), apc))
        })
        .collect();

    let mut panels: Vec<Panel> = Vec::new();
    for k in find_keys(doc, &logic) {
        let from = sources(&wires, &logic, &k.uuid);
        let (mut acts, mut other) = (Vec::new(), Vec::new());
        for [s, _, to, input] in wires.iter().filter(|w| from.contains(&w[0])) {
            if from.contains(to) {
                continue;
            }
            let act = targets
                .get(to)
                .and_then(|t| action(&t.actions, &logic.blocks[to].typ, input).map(|a| (t, a)));
            match act {
                Some((t, a)) => acts.push(Doing {
                    target: to.clone(),
                    name: t.name.clone(),
                    room: t.room.clone(),
                    editable: sites
                        .iter()
                        .any(|x| x.from == *s && x.to == [(to.clone(), input.clone())]),
                    action: a.id,
                    does: a.does,
                    also: a.also,
                }),
                None => other.push(Other {
                    uuid: to.clone(),
                    name: name(to),
                }),
            }
        }
        // two outputs of a key can go to the same input
        acts.dedup_by(|a, b| (&a.target, &a.action) == (&b.target, &b.action));
        for (does, to) in &k.tile {
            let to: Vec<String> = to.iter().map(|t| name(t)).collect();
            other.push(Other {
                uuid: k.uuid.clone(),
                name: if to.is_empty() {
                    format!("On the panel itself: {does}")
                } else {
                    format!("On the panel itself: {} ({does})", to.join(", "))
                },
            });
        }
        for (uuid, title, apc) in &rules {
            if apc.contains(&k.uuid) {
                other.push(Other {
                    uuid: uuid.clone(),
                    name: format!("Automation \"{title}\""),
                });
            }
        }
        let wired = wires.iter().any(|w| from.contains(&w[0]));
        let shown = !acts.is_empty() || k.touch || k.input && !wired;
        if !shown {
            continue;
        }
        let key = Key {
            uuid: k.uuid,
            name: k.name,
            acts,
            logic: other,
        };
        match panels.iter_mut().find(|p| p.id == k.panel) {
            Some(p) => p.keys.push(key),
            None => panels.push(Panel {
                id: k.panel,
                name: k.panel_name,
                room: k.room,
                keys: vec![key],
            }),
        }
    }
    panels.sort_by_key(|p| (p.room.is_none(), p.room.clone(), p.name.to_lowercase()));
    let mut targets: Vec<Target> = targets
        .into_values()
        .filter(|t| !t.actions.is_empty())
        .collect();
    targets.sort_by_key(|t| (t.room.clone(), t.name.to_lowercase()));
    Ok(View { panels, targets })
}

/// Give a key exactly these things to do, in the source.
pub fn edit(ws: &mut Workspace, c: &Compiled, key: &str, acts: &[Act]) -> Result<()> {
    let logic = Logic::parse(&c.doc.to_bytes())?;
    let wires = logic.connections();
    if !find_keys(&c.doc, &logic).iter().any(|k| k.uuid == key) {
        bail!("This is not a key of a switch");
    }
    let from = sources(&wires, &logic, key);
    let typ = |uuid: &str| logic.blocks.get(uuid).map_or("", |b| b.typ.as_str());

    let mut want: BTreeSet<(String, String)> = BTreeSet::new();
    for a in acts {
        let t = typ(&a.target);
        if kind_of(t).is_none() {
            bail!("A key cannot control that");
        }
        let input = key_or_raw(t, &a.action).to_string();
        let have = wires
            .iter()
            .any(|w| from.contains(&w[0]) && w[2] == a.target && w[3] == input);
        let can = actions(&c.doc, &logic, &a.target, t)
            .iter()
            .any(|x| x.id == a.action);
        if !have && !can {
            bail!("{} cannot do that", logic.label(&a.target));
        }
        want.insert((a.target.clone(), input));
    }

    let mut meant = Meant::default();
    let mut gone = BTreeSet::new();
    let mut have = BTreeSet::new();
    for [s, _, to, input] in wires.iter().filter(|w| from.contains(&w[0])) {
        if action(&actions(&c.doc, &logic, to, typ(to)), typ(to), input).is_none()
            || kind_of(typ(to)).is_none()
        {
            continue;
        }
        let end = (to.clone(), input.clone());
        if want.contains(&end) {
            have.insert(end);
        } else {
            gone.insert((s.clone(), to.clone(), input.clone()));
        }
    }
    let new: Vec<_> = want.difference(&have).cloned().collect();
    if gone.is_empty() && new.is_empty() {
        return Ok(());
    }

    let mut parts = Parts::new(ws, c, &logic)?;
    let mut remove = Vec::new();
    for (s, to, input) in &gone {
        let sites: Vec<Site> = parts
            .sites()
            .into_iter()
            .filter(|x| x.from == *s && x.to == [(to.clone(), input.clone())])
            .collect();
        if sites.is_empty() {
            bail!(
                "lox cannot take {} off this key: that is not in the source, or goes through logic.",
                logic.label(to)
            );
        }
        remove.extend(sites);
    }
    parts.disconnect(remove);
    let source = from.last().expect("at least the key");
    let output = match typ(source) {
        "TreeAsensor" | "LoxAIRAsensor" => "AQ",
        _ => "Q",
    };
    for (to, input) in new {
        parts.connect(source, output, &to, &input)?;
        meant.connect.insert((source.clone(), to, input));
    }
    meant.disconnect = gone;
    parts.store(ws);
    let after = ws.compile().context("This does not work")?;
    guard::only(&c.doc, &after.doc, &meant)
}

// ── What a draft changes ──────────────────────────────────────────────────────

/// What changes for the keys: by key, in plain words, and the lines of the
/// diff that say the same.
pub fn changes(
    c: &Compiled,
    before: &Logic,
    after: &Logic,
    names: &HashMap<String, String>,
) -> (Vec<super::changes::Group>, HashSet<String>) {
    let (old, new) = (before.connections(), after.connections());
    let mut said = HashSet::new();
    let mut groups: Vec<super::changes::Group> = Vec::new();
    for k in find_keys(&c.doc, after) {
        let (mut lines, mut careful) = (Vec::new(), false);
        for (a, b, logic, doc, word, sign) in [
            (&old, &new, before, &c.base, "No longer", '-'),
            (&new, &old, after, &c.doc, "Now", '+'),
        ] {
            let from = sources(a, logic, &k.uuid);
            for w in a.difference(b).filter(|w| from.contains(&w[0])) {
                let Some(t) = logic
                    .blocks
                    .get(&w[2])
                    .filter(|t| kind_of(&t.typ).is_some())
                else {
                    continue;
                };
                let all = actions(doc, logic, &w[2], &t.typ);
                let Some(x) = action(&all, &t.typ, &w[3]) else {
                    continue;
                };
                let target = names.get(&w[2]).unwrap_or(&t.title);
                lines.push(format!("{word}: {target}, {}", x.does));
                // a button may open a door at the end of some logic
                careful |= kind_of(&t.typ) == Some("switch")
                    && (logic.trace(&w[2], false, 6).iter())
                        .filter_map(|n| logic.blocks.get(&n.block))
                        .any(|b| super::outside::careful(&format!("{} {}", b.title, b.typ)));
                said.insert(format!("{sign} wire   {}", logic.connection_label(w)));
            }
        }
        if !lines.is_empty() {
            groups.push(super::changes::Group {
                title: format!("{}, {}", k.panel_name, k.name),
                to: Some("/switches".into()),
                subject: format!("Switch {}", k.panel_name),
                lines,
                careful,
            });
        }
    }
    (groups, said)
}
