//! The moods of a light: read from the compiled program, changed in the source.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result, anyhow, bail};
use loxone_config::LoxoneDoc;
use loxone_config::logic::{
    ArgItem, Item, Module, MoodLine, MoodSetting, MoodsDecl, MoodsItem, TemplateParam,
};
use loxone_config::moods::{Mood, MoodValue, Moods, decode, encode, settings};
use loxone_config::xml::Element;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::changes::{Changes, Said};
use super::workspace::{Compiled, Workspace};
use crate::logic::Logic;

/// What a lamp does in a mood.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Level {
    Off,
    On,
    Dim {
        percent: u8,
    },
    Color {
        r: u8,
        g: u8,
        b: u8,
    },
    White {
        percent: u8,
        kelvin: u16,
    },
    /// A value loxli cannot read; kept as it is
    Raw {
        value: u32,
    },
}

impl From<MoodValue> for Level {
    fn from(v: MoodValue) -> Level {
        match v {
            MoodValue::Off => Level::Off,
            MoodValue::On => Level::On,
            MoodValue::Pct(percent) => Level::Dim { percent },
            MoodValue::Rgb(r, g, b) => Level::Color { r, g, b },
            MoodValue::Temp(percent, kelvin) => Level::White { percent, kelvin },
            MoodValue::Raw(value) => Level::Raw { value },
        }
    }
}

impl Level {
    /// The value for a circuit, checked against what it can hold.
    pub(super) fn value(self) -> Result<MoodValue> {
        let pct = |p: u8| -> Result<u8> {
            if p > 100 {
                bail!("{p}% is more than 100%");
            }
            Ok(p)
        };
        Ok(match self {
            Level::Off => MoodValue::Off,
            Level::On => MoodValue::On,
            Level::Dim { percent } => MoodValue::Pct(pct(percent)?),
            Level::Color { r, g, b } => MoodValue::Rgb(pct(r)?, pct(g)?, pct(b)?),
            Level::White { percent, kelvin } => {
                if !(1000..=9999).contains(&kelvin) {
                    bail!("{kelvin} K is not a color temperature");
                }
                MoodValue::Temp(pct(percent)?, kelvin)
            }
            Level::Raw { value } => MoodValue::Raw(value),
        })
    }
}

/// A lamp, or a group of lamps on one output.
#[derive(Debug, Serialize, PartialEq)]
pub struct Circuit {
    /// `1` for `AQ1`
    pub n: u8,
    pub name: String,
    /// `switch`, `dimmer`, `color` (colors only) or `full` (colors and white)
    pub kind: &'static str,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct MoodView {
    pub name: String,
    pub levels: BTreeMap<u8, Level>,
    /// The light needs it: it can change, but not go
    pub fixed: bool,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct LightView {
    pub circuits: Vec<Circuit>,
    pub moods: Vec<MoodView>,
    /// Other lights with the same moods in the source. Editing this light
    /// leaves them alone, unless `linked`.
    pub shared: usize,
    /// They change along
    pub linked: bool,
}

/// A mood as the editor sends it.
#[derive(Debug, Deserialize)]
pub struct MoodEdit {
    pub name: String,
    /// Its name until now; `None` for a new mood
    pub was: Option<String>,
    pub levels: BTreeMap<u8, Level>,
}

pub(super) fn controller<'a>(doc: &'a LoxoneDoc, uuid: &str) -> Result<&'a Element> {
    doc.objects()
        .into_iter()
        .find(|o| o.uuid == uuid && o.block_type == "LightController2")
        .and_then(|o| doc.element_at(&o.path))
        .context("This is not a light with moods")
}

pub(super) fn moods_of(el: &Element) -> Result<Moods> {
    Moods::read(el).context("This light has no moods yet")
}

/// The lamps of a light: what its outputs are named or wired to. `structure`
/// is the light in `LoxAPP3.json`, which tells a dimmer from a switch.
pub(super) fn circuits(
    doc: &LoxoneDoc,
    logic: &Logic,
    uuid: &str,
    structure: &Value,
) -> Result<Vec<Circuit>> {
    let el = controller(doc, uuid)?;
    let moods = moods_of(el)?;
    let prefixes = moods.prefixes().map_err(|e| anyhow!(e))?;
    let mut wired: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for w in logic
        .wiring_view(uuid, false, None)
        .into_iter()
        .flat_map(|w| w.outputs)
    {
        wired.entry(w.key).or_default().push(w.block.title);
    }
    let subs = structure["subs"].as_array();
    let mut out = Vec::new();
    for (i, prefix) in prefixes.iter().enumerate() {
        let n = i as u8 + 1;
        let sub = subs
            .into_iter()
            .flatten()
            .find(|s| s["uuid"] == format!("{uuid}/AI{n}"));
        // the lamp's title says more than the name of its device
        let targets = wired.get(&format!("AQ{n}")).map_or(&[][..], |t| t);
        let device = el.attr_decoded(&format!("NameAI{i}"));
        let name = match (targets, device) {
            ([one], _) => Some(one.clone()),
            (_, Some(device)) => Some(device.into_owned()),
            (several, None) => several.first().cloned(),
        };
        let Some(name) = name else { continue };
        let dims = || {
            moods
                .moods
                .iter()
                .any(|m| matches!(decode(m.qs[i]), MoodValue::Pct(_)))
        };
        let kind = match prefix {
            0 if sub.is_some_and(|s| s["type"] == "Dimmer") || dims() => "dimmer",
            0 => "switch",
            1 => "dimmer",
            4 => "color",
            5 | 6 => "full",
            // a kind loxli does not know stays as it is
            _ => continue,
        };
        out.push(Circuit { n, name, kind });
    }
    Ok(out)
}

/// The scene ids a light cannot lose: the built-in moods and those of its
/// motion settings.
fn fixed_ids(el: &Element) -> BTreeSet<String> {
    el.child_elements()
        .filter(|c| c.name == "LSConfig")
        .flat_map(|c| ["OpM", "ScMv"].into_iter().filter_map(|a| c.attr(a)))
        .chain(["776", "777"])
        .map(String::from)
        .collect()
}

pub fn view(ws: &Workspace, c: &Compiled, uuid: &str, structure: &Value) -> Result<LightView> {
    let el = controller(&c.doc, uuid)?;
    let moods = moods_of(el)?;
    let logic = Logic::parse(&c.doc.to_bytes())?;
    let circuits = circuits(&c.doc, &logic, uuid, structure)?;
    let fixed = fixed_ids(el);
    let fragments = ws.fragments()?;
    let claim = find_claim(&fragments, &slugs(c, uuid))?;
    let shared = users(ws, &claim.set)?.saturating_sub(1);
    Ok(LightView {
        moods: moods
            .moods
            .iter()
            .filter(|m| !m.is_off())
            .map(|m| MoodView {
                name: m.name.clone(),
                levels: circuits
                    .iter()
                    .map(|c| (c.n, decode(m.qs[usize::from(c.n) - 1]).into()))
                    .collect(),
                fixed: m.sid.as_ref().is_some_and(|s| fixed.contains(s)),
            })
            .collect(),
        circuits,
        shared,
        linked: shared > 0 && matches!(claim.by, By::Template),
    })
}

/// Give a light these moods, in the source.
pub fn edit(ws: &mut Workspace, c: &Compiled, uuid: &str, edits: &[MoodEdit]) -> Result<()> {
    let have = moods_of(controller(&c.doc, uuid)?)?;
    let prefixes = have.prefixes().map_err(|e| anyhow!(e))?;
    // what the Miniserver runs: a rename starts from the name there
    let live: BTreeSet<String> = controller(&c.base, uuid)
        .and_then(moods_of)
        .map(|m| m.moods.into_iter().map(|m| m.name).collect())
        .unwrap_or_default();
    let mut fragments = ws.fragments()?;
    let claim = find_claim(&fragments, &slugs(c, uuid))?;
    let old: MoodsDecl = fragments
        .iter()
        .find_map(|(_, m)| m.mood_sets().find(|s| s.name == claim.set))
        .cloned()
        .with_context(|| format!("No `moods {}` in the source", claim.set))?;

    let mut lines = Vec::new();
    for e in edits {
        let name = e.name.trim();
        if name.is_empty() {
            bail!("A mood needs a name");
        }
        if name.chars().count() > 60 || name.chars().any(char::is_control) {
            bail!("\"{name}\" is too long or not a name");
        }
        if lines.iter().any(|l: &MoodLine| l.name == name) {
            bail!("There already is a mood \"{name}\"");
        }
        let was = e.was.as_deref();
        let before = match was {
            Some(w) => Some(
                have.moods
                    .iter()
                    .find(|m| m.name == w && !m.is_off())
                    .with_context(|| format!("The light has no mood \"{w}\""))?,
            ),
            None => None,
        };
        let mut qs: Vec<u32> = match before {
            Some(m) => m.qs.clone(),
            None => prefixes.iter().map(|p| p << 28).collect(),
        };
        for (n, level) in &e.levels {
            let i = usize::from(*n).wrapping_sub(1);
            let prefix = prefixes
                .get(i)
                .with_context(|| format!("The light has no circuit {n}"))?;
            // a value that says the same may be written differently
            if Level::from(decode(qs[i])) != *level {
                qs[i] = encode(*prefix, level.value()?).map_err(|e| anyhow!(e))?;
            }
        }
        let line = was.and_then(|w| old.moods().find(|l| l.name == w));
        let root = line
            .and_then(|l| l.was.as_deref())
            .filter(|w| live.contains(*w))
            .or(was);
        let mut new = match line {
            Some(l) if before.is_some_and(|m| m.qs == qs) => l.clone(),
            _ => MoodLine {
                name: String::new(),
                was: None,
                settings: lines_of(&qs)?,
                comment: line.and_then(|l| l.comment.clone()),
            },
        };
        new.name = name.to_string();
        new.was = root
            .filter(|r| *r != name && live.contains(*r))
            .map(String::from);
        lines.push(new);
    }
    if old.moods().eq(lines.iter()) {
        return Ok(());
    }

    let own = matches!(claim.by, By::Template) || users(ws, &claim.set)? <= 1;
    if own {
        let (file, m) = fragments
            .iter_mut()
            .find(|(_, m)| m.mood_sets().any(|s| s.name == claim.set))
            .expect("found above");
        for item in &mut m.items {
            if let Item::Moods(set) = item
                && set.name == claim.set
            {
                set.body = merge(&set.body, lines);
                break;
            }
        }
        ws.files.insert(file.clone(), m.to_text());
        return Ok(());
    }

    // Others share the set: this light gets its own, next to where it is.
    let taken: BTreeSet<String> = fragments
        .iter()
        .flat_map(|(_, m)| m.mood_sets().map(|s| s.name.clone()))
        .collect();
    let (file, m) = &mut fragments[claim.file];
    let name = (1..)
        .map(|i| match i {
            1 => claim.own.clone(),
            i => format!("{}_{i}", claim.own),
        })
        .find(|n| !taken.contains(n) && !m.names_object(n))
        .expect("unbounded");
    match &mut m.items[claim.item] {
        Item::MoodsClaim(c) => c.moods = name.clone(),
        Item::Block(b) | Item::Instance(b) => {
            let By::Argument(param) = &claim.by else {
                unreachable!("a template's own claim is edited in place")
            };
            let text = format!("x = X({param}: {name})\n");
            let arg = match Module::parse_fragment(&text)?.items.into_iter().next() {
                Some(Item::Block(x) | Item::Instance(x)) => x.args.into_iter().next(),
                _ => None,
            }
            .context("cannot write the argument")?;
            match b
                .args
                .iter_mut()
                .find(|a| matches!(a, ArgItem::Binding(x) if &x.port == param))
            {
                Some(a) => *a = arg,
                None => b.args.push(arg),
            }
        }
        _ => unreachable!("find_claim points at a claim or an instance"),
    }
    // above the comments that belong to the statement
    let at = (0..claim.item)
        .rev()
        .take_while(|&i| matches!(m.items[i], Item::Comment(_)))
        .last()
        .unwrap_or(claim.item);
    m.items.insert(
        at,
        Item::Moods(MoodsDecl {
            name,
            body: lines.into_iter().map(MoodsItem::Mood).collect(),
            comment: None,
            end_comment: None,
        }),
    );
    ws.files.insert(file.clone(), m.to_text());
    Ok(())
}

/// The edits that give a light the moods it has in `live`.
pub fn edits_to(c: &Compiled, live: &LoxoneDoc, uuid: &str) -> Result<Vec<MoodEdit>> {
    let (old, new) = (controller(&c.doc, uuid)?, controller(live, uuid)?);
    let had: Vec<(String, Mood)> = mood_ids(old)
        .into_iter()
        .zip(moods_of(old)?.moods)
        .collect();
    mood_ids(new)
        .into_iter()
        .zip(moods_of(new)?.moods)
        .filter(|(_, m)| !m.is_off())
        .map(|(id, m)| {
            Ok(MoodEdit {
                was: had
                    .iter()
                    .find(|h| h.0 == id)
                    .or_else(|| had.iter().find(|h| h.1.name == m.name))
                    .map(|h| h.1.name.clone()),
                levels: (1..)
                    .zip(&m.qs)
                    .map(|(n, q)| (n, decode(*q).into()))
                    .collect(),
                name: m.name,
            })
        })
        .collect()
}

fn lines_of(qs: &[u32]) -> Result<Vec<MoodSetting>> {
    settings(qs)
        .into_iter()
        .map(|(circuit, value)| {
            Ok(MoodSetting {
                circuit: circuit.map(u8::try_from).transpose()?,
                value,
            })
        })
        .collect()
}

/// The new moods, with the comments of the old body where they were.
fn merge(old: &[MoodsItem], lines: Vec<MoodLine>) -> Vec<MoodsItem> {
    let mut out: Vec<MoodsItem> = lines.into_iter().map(MoodsItem::Mood).collect();
    let mut at = 0;
    for item in old {
        match item {
            MoodsItem::Mood(_) => at += 1,
            MoodsItem::Comment(_) => {
                out.insert(at.min(out.len()), item.clone());
                at += 1;
            }
        }
    }
    out
}

/// How a light gets its set of moods.
#[derive(Debug, PartialEq)]
enum By {
    /// `light.moods = set`
    Claim,
    /// The argument of the template it comes from
    Argument(String),
    /// Its template, for every light that comes from it
    Template,
}

struct Claim {
    set: String,
    by: By,
    /// The claim, or the instance of the template: file and item
    file: usize,
    item: usize,
    /// A name for a set of its own
    own: String,
}

/// The names of an object in the compiled source.
pub(super) fn slugs(c: &Compiled, uuid: &str) -> BTreeSet<String> {
    let blocks = c.lock.objects.iter().map(|(s, o)| (s, &o.uuid));
    let externs = c.lock.externals.iter().map(|(s, o)| (s, &o.uuid));
    blocks
        .chain(externs)
        .filter(|(_, u)| *u == uuid)
        .map(|(s, _)| s.clone())
        .collect()
}

fn find_claim(fragments: &[(String, Module)], slugs: &BTreeSet<String>) -> Result<Claim> {
    // source writes a template's block as `hall.lc`, the lockfile as `hall_lc`
    let flat = |s: &str| s.replace('.', "_");
    let templates: Vec<_> = fragments
        .iter()
        .flat_map(|(_, m)| &m.items)
        .filter_map(|i| match i {
            Item::Template(t) => Some(t),
            _ => None,
        })
        .collect();
    for (file, (_, m)) in fragments.iter().enumerate() {
        for (item, i) in m.items.iter().enumerate() {
            match i {
                Item::MoodsClaim(c) if slugs.contains(&flat(&c.slug)) => {
                    return Ok(Claim {
                        set: c.moods.clone(),
                        by: By::Claim,
                        file,
                        item,
                        own: format!("{}_moods", flat(&c.slug)),
                    });
                }
                Item::Block(b) | Item::Instance(b) => {
                    let Some(t) = templates.iter().find(|t| t.name == b.block_type) else {
                        continue;
                    };
                    let Some(c) = t.body.iter().find_map(|i| match i {
                        Item::MoodsClaim(c)
                            if slugs.contains(&flat(&format!("{}.{}", b.slug, c.slug))) =>
                        {
                            Some(c)
                        }
                        _ => None,
                    }) else {
                        continue;
                    };
                    let param = t.params.iter().find(|p| p.name() == c.moods);
                    let given = b
                        .bindings()
                        .find(|x| x.port == c.moods)
                        .map(|x| x.kind.to_string());
                    let (set, by) = match (param, given) {
                        (Some(_), Some(set)) => (set, By::Argument(c.moods.clone())),
                        (
                            Some(TemplateParam::Set {
                                default: Some(d), ..
                            }),
                            None,
                        ) => (d.clone(), By::Argument(c.moods.clone())),
                        _ => (c.moods.clone(), By::Template),
                    };
                    return Ok(Claim {
                        set,
                        by,
                        file,
                        item,
                        own: format!("{}_{}", b.slug, c.moods),
                    });
                }
                _ => {}
            }
        }
    }
    bail!("The source does not set the moods of this light")
}

/// How many lights have a set of moods.
fn users(ws: &Workspace, set: &str) -> Result<usize> {
    Ok(ws
        .module()?
        .expand()?
        .moods_claims()
        .filter(|c| c.moods == set)
        .count())
}

// ── What a draft changes ──────────────────────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct LightChange {
    pub uuid: String,
    pub title: String,
    pub moods: Vec<MoodChange>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MoodChange {
    pub name: String,
    /// `added`, `removed` or `changed`
    pub what: &'static str,
    /// Its name until now, if it changes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    pub levels: Vec<LevelChange>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LevelChange {
    pub circuit: String,
    pub from: Level,
    pub to: Level,
}

/// What saving changes on the Miniserver. `names` are the app's names.
pub fn changes(c: &Compiled, names: &HashMap<String, String>) -> Result<Changes> {
    let (old, new) = (c.base.to_bytes(), c.doc.to_bytes());
    if old == new {
        return Ok(Changes::default());
    }
    let (before, after) = (Logic::parse(&old)?, Logic::parse(&new)?);
    let diff = crate::logic::diff_logic(&before, &after);
    let mut lights = Vec::new();
    for o in c.doc.objects() {
        if o.block_type != "LightController2" {
            continue;
        }
        let (Ok(a), Ok(b)) = (
            controller(&c.base, &o.uuid).and_then(moods_of),
            controller(&c.doc, &o.uuid).and_then(moods_of),
        ) else {
            continue;
        };
        if a == b {
            continue;
        }
        let lamps: BTreeMap<u8, String> = circuits(&c.doc, &after, &o.uuid, &Value::Null)
            .unwrap_or_default()
            .into_iter()
            .map(|c| (c.n, c.name))
            .collect();
        // A new mood can take the scene id of a removed one, so the ids
        // of the Miniserver do not tell a rename.
        let ids = |doc| -> Result<Vec<String>> { Ok(mood_ids(controller(doc, &o.uuid)?)) };
        let moods = mood_changes(
            &ids(&c.base)?.into_iter().zip(&a.moods).collect::<Vec<_>>(),
            &ids(&c.doc)?.into_iter().zip(&b.moods).collect::<Vec<_>>(),
            &lamps,
        );
        if !moods.is_empty() {
            lights.push(LightChange {
                title: names
                    .get(&o.uuid)
                    .or(o.title.as_ref())
                    .cloned()
                    .unwrap_or_default(),
                uuid: o.uuid,
                moods,
            });
        }
    }
    let of_a_light = |l: &crate::logic::DiffLine| {
        l.text.contains(" · mood") && lights.iter().any(|x| Some(&x.uuid) == l.block.as_ref())
    };
    let mut said = Said::default();
    let mut groups = super::switches::changes(c, &before, &after, names, &mut said);
    groups.extend(super::settings::changes(c, names, &mut said));
    groups.extend(super::rules::changes(c, &after, names, &mut said));
    let (mut other, mut other_at): (Vec<String>, Vec<_>) = diff
        .iter()
        .filter(|l| l.block.is_some() && !of_a_light(l) && !said.covers(l))
        .map(|l| (l.text.trim().to_string(), l.block.clone()))
        .unzip();
    if other.is_empty() && lights.is_empty() && groups.is_empty() {
        other.push("Changes the app does not show".into());
        other_at.push(None);
    }
    Ok(Changes {
        lights,
        groups,
        other,
        other_at,
    })
}

/// The UUIDs of a light's moods, in order.
fn mood_ids(el: &Element) -> Vec<String> {
    el.child_elements()
        .filter(|c| c.name == "LightscenesC")
        .flat_map(|c| c.child_elements())
        .filter(|c| c.name == "LightsceneC")
        .map(|c| c.attr("UUID").unwrap_or_default().to_string())
        .collect()
}

fn mood_changes(
    a: &[(String, &Mood)],
    b: &[(String, &Mood)],
    names: &BTreeMap<u8, String>,
) -> Vec<MoodChange> {
    let mut out = Vec::new();
    for (id, m) in b {
        let before = a.iter().find(|x| x.0 == *id).map(|x| x.1);
        let levels: Vec<LevelChange> =
            m.qs.iter()
                .enumerate()
                .filter_map(|(i, q)| {
                    let from = before
                        .and_then(|x| x.qs.get(i))
                        .copied()
                        .unwrap_or(q >> 28 << 28);
                    let circuit = names.get(&(i as u8 + 1))?.clone();
                    (from != *q).then(|| LevelChange {
                        circuit,
                        from: decode(from).into(),
                        to: decode(*q).into(),
                    })
                })
                .collect();
        let was = before.filter(|x| x.name != m.name).map(|x| x.name.clone());
        let what = if before.is_none() { "added" } else { "changed" };
        if before.is_none() || was.is_some() || !levels.is_empty() {
            out.push(MoodChange {
                name: m.name.clone(),
                what,
                was,
                levels,
            });
        }
    }
    for (id, m) in a {
        if !b.iter().any(|x| x.0 == *id) {
            out.push(MoodChange {
                name: m.name.clone(),
                what: "removed",
                was: None,
                levels: Vec::new(),
            });
        }
    }
    if out.is_empty() {
        out.push(MoodChange {
            name: "Order of the moods".into(),
            what: "changed",
            was: None,
            levels: Vec::new(),
        });
    }
    out
}

/// Renames for an undo: the moods that `after` renamed get their old name
/// back without losing their identity. `before` is the file to go back to.
pub fn undo_renames(before: &str, after: &str) -> Result<String> {
    let (mut old, new) = (
        Module::parse_fragment(before)?,
        Module::parse_fragment(after)?,
    );
    let mut changed = false;
    for item in &mut old.items {
        let Item::Moods(set) = item else { continue };
        let Some(now) = new.mood_sets().find(|s| s.name == set.name) else {
            continue;
        };
        for line in &mut set.body {
            let MoodsItem::Mood(l) = line else { continue };
            let Some(n) = now.moods().find(|n| n.was.as_ref() == Some(&l.name)) else {
                continue;
            };
            l.was = Some(n.name.clone());
            changed = true;
        }
    }
    Ok(if changed {
        old.to_text()
    } else {
        before.to_string()
    })
}
