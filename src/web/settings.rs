//! The settings of blinds and lights that matter at home: how the automatic
//! shading works, how long a light stays on.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail};
use loxone_config::LoxoneDoc;
use loxone_config::doc::ports;
use loxone_config::logic::{Unit, Value};
use loxone_config::port_names::{key_or_raw, name_of};
use loxone_config::xml::Element;
use serde::{Deserialize, Serialize};

use super::changes::{Group, Said, leads_to_safety};
use super::guard::{self, Meant};
use super::parts::{Origin, Parts};
use super::workspace::{Compiled, Workspace};
use crate::logic::Logic;

/// How a setting is shown and what it can be.
#[derive(Debug, Clone, Copy, Serialize)]
struct Spec {
    /// Its name in the source
    key: &'static str,
    name: &'static str,
    help: &'static str,
    /// `s`, `min`, `°`, `lux`, `mm`, `%`; `clock` is a time of day in minutes
    unit: &'static str,
    min: f64,
    max: f64,
    step: f64,
    /// `on` and `off`
    flag: bool,
    /// What the numbers stand for
    choices: &'static [&'static str],
    /// Shown only on request
    advanced: bool,
}

const fn num(
    key: &'static str,
    name: &'static str,
    help: &'static str,
    unit: &'static str,
    (min, max, step): (f64, f64, f64),
) -> Spec {
    Spec {
        key,
        name,
        help,
        unit,
        min,
        max,
        step,
        flag: false,
        choices: &[],
        advanced: false,
    }
}

const fn advanced(s: Spec) -> Spec {
    Spec {
        advanced: true,
        ..s
    }
}

const BLIND: &[Spec] = &[
    Spec {
        flag: true,
        ..num(
            "Sun",
            "Only while the sun shines",
            "Uses the sunshine of the weather service",
            "",
            (0.0, 1.0, 1.0),
        )
    },
    Spec {
        choices: &["Stay as it is", "Open", "Close", "Slats level"],
        ..num(
            "AutoShadeEnd",
            "When the sun is gone",
            "",
            "",
            (0.0, 3.0, 1.0),
        )
    },
    num(
        "SunriseOffset",
        "Starts after sunrise",
        "Below 0 is before sunrise",
        "min",
        (-90.0, 90.0, 5.0),
    ),
    num(
        "SunsetOffset",
        "Ends after sunset",
        "Below 0 is before sunset",
        "min",
        (-90.0, 90.0, 5.0),
    ),
    num(
        "AutoShadeTime",
        "Moves the slats every",
        "",
        "min",
        (1.0, 180.0, 1.0),
    ),
    num(
        "Dir",
        "The window faces",
        "0 north, 90 east, 180 south, 270 west",
        "°",
        (0.0, 360.0, 1.0),
    ),
    num("OpenTime", "Time to open", "", "s", (1.0, 600.0, 1.0)),
    num("CloseTime", "Time to close", "", "s", (1.0, 600.0, 1.0)),
    advanced(num(
        "DirToleranceIn",
        "Sun comes in at",
        "How far from straight ahead",
        "°",
        (0.0, 90.0, 1.0),
    )),
    advanced(num(
        "DirToleranceOut",
        "Sun goes out at",
        "How far from straight ahead",
        "°",
        (0.0, 90.0, 1.0),
    )),
    advanced(num(
        "AutoShadeMode",
        "Mode of the sun automatic",
        "Its number in Loxone Config",
        "",
        (0.0, 3.0, 1.0),
    )),
    advanced(num(
        "LongClick",
        "Hold a key to move all the way",
        "",
        "s",
        (0.0, 10.0, 0.1),
    )),
    advanced(num(
        "DoubleClick",
        "Time for a double click",
        "0 turns it off",
        "s",
        (0.0, 2.0, 0.05),
    )),
    advanced(num(
        "SlatWidth",
        "Width of a slat",
        "",
        "mm",
        (0.0, 300.0, 1.0),
    )),
    advanced(num(
        "SlatSpacing",
        "Distance of the slats",
        "",
        "mm",
        (0.0, 300.0, 1.0),
    )),
    advanced(num(
        "ReturnTime",
        "Time to turn the slats",
        "",
        "s",
        (0.1, 60.0, 0.1),
    )),
    advanced(num(
        "MotorLock",
        "Pause before it turns around",
        "Protects the motor",
        "s",
        (0.5, 10.0, 0.1),
    )),
];

const LIGHT: &[Spec] = &[
    num(
        "BrightnessLimit",
        "Motion counts below",
        "When it is brighter, motion does not switch the light on",
        "lux",
        (0.0, 10000.0, 1.0),
    ),
    num(
        "MotionExtend",
        "Stays on after motion",
        "",
        "s",
        (0.0, 14400.0, 1.0),
    ),
    num(
        "PresenceTimeout",
        "Ignores motion after switching off",
        "",
        "s",
        (0.0, 14400.0, 1.0),
    ),
    num(
        "ManualTimeout",
        "Switches off by itself after",
        "Also when somebody switched it on by hand",
        "s",
        (0.0, 86400.0, 60.0),
    ),
    advanced(num(
        "FadingTime",
        "Fades for",
        "When the mood changes",
        "s",
        (0.0, 1800.0, 0.5),
    )),
    advanced(num(
        "DoubleClickTime",
        "Time for a double click",
        "",
        "s",
        (0.0, 2.0, 0.05),
    )),
];

const PULSE: &[Spec] = &[num("At", "Time of day", "", "clock", (0.0, 1439.0, 1.0))];

fn specs(typ: &str) -> &'static [Spec] {
    match typ {
        "AutoJalousie" => BLIND,
        "LightController2" => LIGHT,
        "PulseAt" => PULSE,
        _ => &[],
    }
}

#[derive(Debug, Serialize)]
pub struct Setting {
    #[serde(flatten)]
    spec: Spec,
    pub value: Option<f64>,
    /// More than one: a template says it for so many
    pub shared: usize,
    /// Something is connected, which decides it
    pub connected: bool,
}

#[derive(Debug, Serialize)]
pub struct View {
    pub settings: Vec<Setting>,
    /// What starts and stops the automatic
    pub facts: Vec<String>,
    pub editable: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SettingEdit {
    pub key: String,
    pub value: f64,
    /// For every one that comes from the template
    #[serde(default)]
    pub all: bool,
}

fn element<'a>(doc: &'a LoxoneDoc, uuid: &str) -> Option<(String, &'a Element)> {
    let o = doc.objects().into_iter().find(|o| o.uuid == uuid)?;
    Some((o.block_type, doc.element_at(&o.path)?))
}

/// The value of a setting in a program file, and whether it is connected.
fn read(typ: &str, el: &Element, key: &str) -> (Option<f64>, bool) {
    match key {
        "Sun" => {
            return (
                Some(f64::from(u8::from(el.attr("Sun") == Some("true")))),
                false,
            );
        }
        "At" => {
            let secs = el.attr("Sec").and_then(|s| s.parse::<f64>().ok());
            return (secs.map(|s| (s / 60.0).floor()), false);
        }
        _ => {}
    }
    let port = key_or_raw(typ, key);
    let Some(p) = ports(el).into_iter().find(|p| p.key == port) else {
        return (None, false);
    };
    let value = p.def.as_deref().and_then(|d| d.parse().ok());
    (value, !p.inputs.is_empty())
}

/// The settings of a blind or light.
pub fn view(
    doc: &LoxoneDoc,
    source: Option<(&Workspace, &Compiled)>,
    uuid: &str,
    names: &HashMap<String, String>,
) -> Result<View> {
    let (typ, el) = element(doc, uuid).context("The Miniserver does not have this")?;
    let logic = Logic::parse(&doc.to_bytes())?;
    let parts = source
        .map(|(ws, c)| Parts::new(ws, c, &logic))
        .transpose()?;
    let settings = specs(&typ)
        .iter()
        .map(|spec| {
            let (value, wired) = read(&typ, el, spec.key);
            let origin = parts
                .as_ref()
                .map_or(Origin::Own, |p| p.origin(uuid, spec.key));
            Setting {
                spec: *spec,
                value,
                connected: wired || origin == Origin::Connected,
                shared: match (&parts, origin) {
                    (Some(p), Origin::Template) => p.sharing(uuid, spec.key).len(),
                    _ => 1,
                },
            }
        })
        .collect();
    let mut facts: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    if typ == "AutoJalousie" {
        for w in logic.connections().iter().filter(|w| w[2] == uuid) {
            let what = match name_of(&typ, &w[3]) {
                "AutoShade" => "The sun automatic starts with",
                "DisableAutoShade" => "The sun automatic is off while on",
                "RestartAutoShade" => "The sun automatic starts again with",
                "Safety" => "Protected by",
                _ => continue,
            };
            let who = names.get(&w[0]).cloned().unwrap_or(logic.label(&w[0]));
            let all = facts.entry(what).or_default();
            if !all.contains(&who) {
                all.push(who);
            }
        }
    }
    Ok(View {
        settings,
        facts: (facts.into_iter())
            .map(|(what, who)| format!("{what}: {}", who.join(", ")))
            .collect(),
        editable: parts.is_some(),
    })
}

/// A number as the source writes it, like the one that was there.
fn write(spec: &Spec, n: f64, like: Option<&Value>) -> Value {
    if spec.flag || matches!(like, Some(Value::Bool(_))) {
        return Value::Bool(n != 0.0);
    }
    if spec.unit == "clock" {
        let m = n as u32;
        return Value::Clock(format!("{:02}:{:02}", m / 60, m % 60));
    }
    let text = |n: f64| ((n * 1000.0).round() / 1000.0).to_string();
    let plain = matches!(like, Some(Value::Number(_)));
    let (number, unit) = match spec.unit {
        _ if plain => return Value::Number(text(n)),
        "s" if n > 0.0 && n < 1.0 => (text(n * 1000.0), Unit::Ms),
        "s" => (text(n), Unit::S),
        "min" => (text(n), Unit::Min),
        _ => return Value::Number(text(n)),
    };
    Value::Unit { number, unit }
}

/// Change settings of a blind or light, in the source.
pub fn edit(ws: &mut Workspace, c: &Compiled, uuid: &str, edits: &[SettingEdit]) -> Result<()> {
    let (typ, el) = element(&c.doc, uuid).context("The Miniserver does not have this")?;
    let logic = Logic::parse(&c.doc.to_bytes())?;
    let mut parts = Parts::new(ws, c, &logic)?;
    let mut meant = Meant::default();
    for e in edits {
        let spec = specs(&typ)
            .iter()
            .find(|s| s.key == e.key)
            .with_context(|| format!("There is no setting {}", e.key))?;
        if !e.value.is_finite() || e.value < spec.min || e.value > spec.max {
            bail!(
                "{}: {} is not between {} and {}",
                spec.name,
                e.value,
                spec.min,
                spec.max
            );
        }
        let (now, wired) = read(&typ, el, spec.key);
        if wired {
            bail!("{}: something else decides this", spec.name);
        }
        if now == Some(e.value) && !e.all {
            continue;
        }
        let write = |like: Option<&Value>| write(spec, e.value, like);
        let uuids = parts
            .set(uuid, spec.key, e.all, &write)
            .with_context(|| spec.name.to_string())?;
        for u in uuids {
            meant
                .settings
                .push((u, key_or_raw(&typ, spec.key).to_string()));
        }
    }
    parts.store(ws);
    let after = ws.compile().context("This does not work")?;
    guard::only(&c.doc, &after.doc, &meant)?;
    let (_, el) = element(&after.doc, uuid).context("The blind or light is gone")?;
    for e in edits {
        if read(&typ, el, &e.key).0 != Some(e.value) {
            bail!("lox cannot set this here. Change it in the source.");
        }
    }
    Ok(())
}

// ── What a draft changes ──────────────────────────────────────────────────────

fn said(spec: &Spec, value: Option<f64>) -> String {
    let Some(v) = value else {
        return "not set".into();
    };
    if let Some(c) = spec.choices.get(v as usize) {
        return c.to_lowercase();
    }
    match spec.unit {
        _ if spec.flag => if v == 0.0 { "off" } else { "on" }.into(),
        "clock" => format!("{:02}:{:02}", v as u32 / 60, v as u32 % 60),
        "s" if v >= 60.0 && v % 60.0 == 0.0 => format!("{} min", v / 60.0),
        "" => v.to_string(),
        "°" => format!("{v}°"),
        u => format!("{v} {u}"),
    }
}

/// What changes about settings.
pub fn changes(
    c: &Compiled,
    after: &Logic,
    names: &HashMap<String, String>,
    covered: &mut Said,
) -> Vec<Group> {
    // the blinds of a template change alike
    /// UUID, name, kind
    type Who = (String, String, &'static str);
    let mut by_lines: Vec<(Vec<String>, Vec<Who>)> = Vec::new();
    let old: HashMap<String, Vec<usize>> = (c.base.objects().into_iter())
        .map(|o| (o.uuid, o.path))
        .collect();
    for o in c.doc.objects() {
        let specs = specs(&o.block_type);
        let Some(path) = old.get(&o.uuid).filter(|_| !specs.is_empty()) else {
            continue;
        };
        let (Some(a), Some(b)) = (c.base.element_at(path), c.doc.element_at(&o.path)) else {
            continue;
        };
        let mut lines = Vec::new();
        for spec in specs {
            let (from, to) = (
                read(&o.block_type, a, spec.key).0,
                read(&o.block_type, b, spec.key).0,
            );
            if from == to {
                continue;
            }
            lines.push(format!(
                "{}: {} → {}",
                spec.name,
                said(spec, from),
                said(spec, to)
            ));
            let shown = match spec.key {
                "Sun" | "At" => spec.key,
                k => key_or_raw(&o.block_type, k),
            };
            covered.params.push((o.uuid.clone(), shown.to_string()));
        }
        if lines.is_empty() {
            continue;
        }
        let name = names
            .get(&o.uuid)
            .or(o.title.as_ref())
            .cloned()
            .unwrap_or_default();
        let kind = match o.block_type.as_str() {
            "AutoJalousie" => "blinds",
            "LightController2" => "lights",
            _ => "things",
        };
        match by_lines.iter_mut().find(|(l, _)| *l == lines) {
            Some((_, who)) => who.push((o.uuid, name, kind)),
            None => by_lines.push((lines, vec![(o.uuid, name, kind)])),
        }
    }
    by_lines
        .into_iter()
        .flat_map(|(lines, who)| {
            // a blind or a light is harmless, what a pulse starts may not be
            let careful = (who.iter()).any(|w| w.2 == "things" && leads_to_safety(after, &w.0));
            let group = |title: String, to: Option<String>| Group {
                subject: format!("Settings of {title}"),
                title,
                to,
                lines: lines.clone(),
                careful,
            };
            if who.len() > 3 {
                vec![group(format!("{} {}", who.len(), who[0].2), None)]
            } else {
                (who.into_iter())
                    .map(|(uuid, name, _)| group(name, Some(format!("/control/{uuid}"))))
                    .collect()
            }
        })
        .collect()
}
