//! The devices: what each one switches and reports, and which of them a
//! control hangs on.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::extract::{Path, State};
use axum::response::Json;
use loxone_config::LoxoneDoc;
use serde::Serialize;
use serde_json::json;

use super::{Api, S, refused};
use crate::hardware;
use crate::livelearn;
use crate::logic::{BlockRef, Logic};

pub type Wires = BTreeSet<[String; 4]>;
type Names = HashMap<String, String>;

/// A device of the program.
#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub uuid: String,
    pub title: String,
    /// The room's name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// Its inputs and outputs, and what groups them
    pub parts: Vec<String>,
}

/// A device on its page.
#[derive(Debug, Serialize)]
pub struct View {
    #[serde(flatten)]
    device: Device,
    /// `TreeDevice`, `LoxAIRDevice` …
    #[serde(rename = "type")]
    typ: String,
    serial: Option<String>,
    /// The device it is connected to
    through: Option<BlockRef>,
    /// It can be made to flash
    flash: bool,
    /// What of it is in use
    uses: Vec<Use>,
}

#[derive(Debug, Serialize)]
struct Use {
    uuid: String,
    title: String,
    /// The device does something, rather than report something
    output: bool,
    with: Vec<BlockRef>,
}

/// Every device with its inputs and outputs. A part belongs to the innermost
/// device.
pub fn all(doc: &LoxoneDoc, logic: &Logic) -> Vec<Device> {
    let objects = doc.objects();
    let known: HashMap<String, hardware::ProgramDevice> = hardware::program_devices(doc)
        .into_iter()
        .map(|d| (d.uuid.clone(), d))
        .collect();
    let mut at: HashMap<&[usize], usize> = HashMap::new();
    let mut out: Vec<Device> = Vec::new();
    for o in &objects {
        if let Some(d) = known.get(&o.uuid) {
            at.insert(&o.path, out.len());
            out.push(Device {
                room: logic.blocks.get(&o.uuid).and_then(|b| b.room.clone()),
                uuid: o.uuid.clone(),
                title: d.title.clone(),
                parts: Vec::new(),
            });
            continue;
        }
        let Some(b) = logic.blocks.get(&o.uuid).filter(|b| b.page.is_none()) else {
            continue;
        };
        let owner = (0..o.path.len())
            .rev()
            .find_map(|n| at.get(&o.path[..n]).copied());
        let Some(i) = owner else { continue };
        // the whole program is in the Miniserver
        if known[&out[i].uuid].block_type != "LoxLIVE" || b.device.as_deref() == Some(&out[i].title)
        {
            out[i].parts.push(o.uuid.clone());
        }
    }
    out
}

pub fn view(doc: &LoxoneDoc, names: &Names, uuid: &str) -> Result<Option<View>> {
    let logic = Logic::parse(&doc.to_bytes())?;
    let devices = all(doc, &logic);
    let Some(device) = devices.iter().find(|d| d.uuid == uuid).cloned() else {
        return Ok(None);
    };
    let Some(p) = (hardware::program_devices(doc).into_iter()).find(|d| d.uuid == uuid) else {
        return Ok(None);
    };
    let wires = wires(&logic);
    let uses = (device.parts.iter())
        .filter_map(|u| {
            let up = reach(&logic, &wires, names, u, true);
            let down = reach(&logic, &wires, names, u, false);
            let output = !up.is_empty();
            let with = if output { up } else { down };
            (!with.is_empty()).then(|| Use {
                uuid: u.clone(),
                title: logic.blocks[u].title.clone(),
                output,
                with: with
                    .into_iter()
                    .map(|b| logic.block_ref(&b, None))
                    .collect(),
            })
        })
        .collect();
    let objects = doc.objects();
    let path = objects.iter().find(|o| o.uuid == uuid).map(|o| &o.path);
    let through = path.and_then(|path| {
        (objects.iter())
            .filter(|o| o.path.len() < path.len() && path.starts_with(&o.path))
            .filter(|o| devices.iter().any(|d| d.uuid == o.uuid))
            .max_by_key(|o| o.path.len())
    });
    Ok(Some(View {
        device,
        serial: p.serial,
        flash: can_flash(&p.block_type),
        typ: p.block_type,
        through: through.map(|o| logic.block_ref(&o.uuid, None)),
        uses,
    }))
}

// ── Following wires ───────────────────────────────────────────────────────────

/// Blocks that only make a button of a switch.
const PASSES: &str = "Switch2Button";
const FAR: usize = 6;

/// All connections but those for the display of a panel.
pub fn wires(logic: &Logic) -> Wires {
    let mut all = logic.connections();
    all.retain(|[_, out, to, input]| {
        let panel = logic.blocks.get(to).is_some_and(|b| b.typ == "ApiActor");
        !panel && out != "OutputAPI" && input != "OutputAPI"
    });
    all
}

/// The key behind a block that only passes it on.
pub fn key_of<'a>(logic: &Logic, wires: &'a Wires, uuid: &'a str) -> &'a str {
    if logic.blocks.get(uuid).is_none_or(|b| b.typ != PASSES) {
        return uuid;
    }
    let mut from = wires.iter().filter(|w| w[2] == uuid).map(|w| w[0].as_str());
    match (from.next(), from.next()) {
        (Some(one), None) => one,
        _ => uuid,
    }
}

/// Where wires from a block lead: through logic, up to what is in the app or
/// in a device, or where they end.
fn reach(logic: &Logic, wires: &Wires, names: &Names, uuid: &str, up: bool) -> Vec<String> {
    let (here, there) = if up { (2, 0) } else { (0, 2) };
    let mut out = Vec::new();
    let mut seen = BTreeSet::from([uuid]);
    let mut todo = VecDeque::from([(uuid, 0)]);
    while let Some((at, far)) = todo.pop_front() {
        for next in wires.iter().filter(|w| w[here] == at).map(|w| &w[there]) {
            if !seen.insert(next) {
                continue;
            }
            let Some(b) = logic.blocks.get(next) else {
                continue;
            };
            let ends = names.contains_key(next)
                || b.device.is_some()
                || far + 1 >= FAR
                || !wires.iter().any(|w| w[here] == *next);
            if ends {
                out.push(next.clone());
            } else {
                todo.push_back((next, far + 1));
            }
        }
    }
    out
}

/// What is connected to one input or output of a control.
#[derive(Debug, Serialize)]
pub struct End {
    /// The control's input or output
    key: String,
    block: BlockRef,
    /// There is logic in between
    logic: bool,
}

/// What can switch a control.
pub fn sources(logic: &Logic, wires: &Wires, names: &Names, uuid: &str) -> Vec<End> {
    ends(logic, wires, names, uuid, true)
}

/// What a control switches.
pub fn effects(logic: &Logic, wires: &Wires, names: &Names, uuid: &str) -> Vec<End> {
    ends(logic, wires, names, uuid, false)
}

fn ends(logic: &Logic, wires: &Wires, names: &Names, uuid: &str, up: bool) -> Vec<End> {
    let (here, there) = if up { (2, 0) } else { (0, 2) };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for w in wires.iter().filter(|w| w[here] == uuid) {
        let (key, next) = (&w[here + 1], &w[there]);
        let Some(b) = logic.blocks.get(next) else {
            continue;
        };
        let mut add = |u: &str, through: bool| {
            if u != uuid && seen.insert((key.clone(), u.to_string())) {
                out.push(End {
                    key: key.clone(),
                    block: logic.block_ref(u, None),
                    logic: through,
                });
            }
        };
        if names.contains_key(next) || b.device.is_some() {
            add(next, false);
            continue;
        }
        let far = reach(logic, wires, names, next, up);
        let passes = b.typ == PASSES;
        if far.is_empty() {
            add(next, false);
        }
        for u in far {
            add(&u, !passes);
        }
    }
    out
}

// ── Flashing ──────────────────────────────────────────────────────────────────

/// Long enough to look around.
const FLASH: Duration = Duration::from_secs(10);

/// One device at a time, so that nobody looks at the wrong one.
static FLASHING: Mutex<()> = Mutex::new(());

fn can_flash(block_type: &str) -> bool {
    matches!(block_type, "TreeDevice" | "LoxAIRDevice")
}

struct Wait;

impl livelearn::Clock for Wait {
    fn elapsed(&self) -> Duration {
        Duration::ZERO
    }
    fn sleep(&mut self, d: Duration) -> bool {
        std::thread::sleep(d);
        true
    }
}

/// Make a device flash. Answers when it is over.
pub async fn flash(State(app): S, Path(uuid): Path<String>) -> Api {
    let program = app.hub.program().await?;
    let doc = LoxoneDoc::parse(&program.bytes).map_err(anyhow::Error::from)?;
    let serial = (hardware::program_devices(&doc).into_iter())
        .find(|d| d.uuid == uuid && can_flash(&d.block_type))
        .and_then(|d| d.serial)
        .context("This device cannot flash.")
        .map_err(refused)?;
    // goes on when the page closes, so that the device stops flashing
    app.hub
        .with_client(move |lox| {
            let Ok(_one) = FLASHING.try_lock() else {
                bail!("Another device is flashing. Try again in a moment.");
            };
            let device = livelearn::paired(lox, &livelearn::TECHS)?
                .into_iter()
                .find(|d| livelearn::normalize_serial(&d.serial) == serial)
                .context("The Miniserver does not find this device.")?;
            let mut http = livelearn::LiveHttp(lox);
            let (base, serial) = (&device.base, &device.serial);
            livelearn::identify(&mut http, &mut Wait, base, serial, FLASH)
        })
        .await
        .map_err(refused)?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<ControlList>
<C Type="Document" U="doc">
<C Type="LoxLIVE" U="ms" Title="Miniserver" Serial="504F94000001">
<C Type="LoxCaption" U="cap" Title="Tree">
<C Type="LoxTree" U="tree" Title="Tree" Serial="B0000001">
<C Type="TreeDevice" U="dev" Title="Panel" Serial="B0000002">
<C Type="TreeSensor" U="key" Title="Key"><Co K="Q" U="keyq"/></C>
<C Type="TreeSensor" U="idle" Title="Idle"><Co K="Q" U="idleq"/></C>
<C Type="TreeAactor" U="lamp" Title="Lamp"><Co K="AI" U="lampi"><In Input="lightq"/></Co></C>
</C></C></C>
<C Type="Program" U="prog">
<C Type="Page" U="page" Title="One">
<C Type="Switch2Button" U="s2b" Title="Button"><Co K="InputTrigger" U="s2bi"><In Input="keyq"/></Co><Co K="Q" U="s2bq"/></C>
<C Type="Or" U="or" Title="Or"><Co K="I1" U="ori"><In Input="s2bq"/></Co><Co K="Q" U="orq"/></C>
<C Type="LightController2" U="light" Title="Light"><Co K="Sel1" U="lights"><In Input="s2bq"/></Co><Co K="On" U="lighto"><In Input="orq"/></Co><Co K="AQ1" U="lightq"/></C>
</C></C></C></C>
</ControlList>
"#;

    fn house() -> (LoxoneDoc, Logic, Names) {
        (
            LoxoneDoc::parse(XML.as_bytes()).unwrap(),
            Logic::parse(XML.as_bytes()).unwrap(),
            HashMap::from([("light".to_string(), "Light".to_string())]),
        )
    }

    #[test]
    fn a_part_belongs_to_its_device() {
        let (doc, logic, _) = house();
        let all = all(&doc, &logic);
        let of = |u: &str| &all.iter().find(|d| d.uuid == u).unwrap().parts;
        assert_eq!(of("dev"), &["key", "idle", "lamp"]);
        assert!(!of("ms").iter().any(|p| p == "light"));
    }

    #[test]
    fn a_device_says_what_it_is_for() {
        let (doc, _, names) = house();
        let v = view(&doc, &names, "dev").unwrap().unwrap();
        let uses: Vec<_> = (v.uses.iter())
            .map(|u| (u.uuid.as_str(), u.output, u.with[0].uuid.as_str()))
            .collect();
        assert_eq!(uses, [("key", false, "light"), ("lamp", true, "light")]);
        assert_eq!(v.through.unwrap().uuid, "tree");
        assert!(v.flash);
        assert!(view(&doc, &names, "key").unwrap().is_none());
    }

    #[test]
    fn a_control_says_what_switches_it() {
        let (_, logic, names) = house();
        let wires = wires(&logic);
        let from = sources(&logic, &wires, &names, "light");
        let from: Vec<_> = (from.iter())
            .map(|e| (e.key.as_str(), e.block.uuid.as_str(), e.logic))
            .collect();
        assert_eq!(from, [("On", "key", true), ("Sel1", "key", false)]);
        let to = effects(&logic, &wires, &names, "light");
        assert_eq!(to[0].block.uuid, "lamp");
        assert_eq!(key_of(&logic, &wires, "s2b"), "key");
        assert_eq!(key_of(&logic, &wires, "or"), "or");
    }
}
