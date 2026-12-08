//! Miniserver operations behind the MCP tools.
//!
//! Everything here is synchronous (`reqwest::blocking`) and runs on tokio's
//! blocking pool. The output types derive `JsonSchema`, so every tool
//! publishes an `outputSchema` and returns matching `structuredContent`.

use anyhow::{Context, Result, bail};
use loxone_client::system::code_of;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use super::Profile;
use crate::actions::{self, Action, Risk, RiskTarget};
use crate::blind::{self, BlindInfo, BlindState};
use crate::config::Config;
use crate::inventory::{is_energy_type, is_sensor_type};
use crate::scene::{Scene, SceneStep};
use crate::usermgmt;
use crate::util::json_val_str;
use loxone_client::client::{Control, LoxClient};

/// The Miniserver client together with the config it was built from: the
/// tools need both, loxli's settings (confirm list, scenes, config repo) and
/// the client. Derefs to the client.
///
/// Under a profile that denies controls, the client's structure no longer
/// has them: listing and name resolution cannot find them, and an action on
/// their UUID fails. `denied` keeps what was removed, to name the reason.
pub struct Lox {
    pub cfg: Config,
    pub client: LoxClient,
    pub profile: Option<Arc<Profile>>,
    denied: Vec<Control>,
    /// The denied controls' UUIDs, their sub-controls' and their states'
    denied_uuids: HashSet<String>,
}

impl Lox {
    pub fn new(cfg: Config, profile: Option<Arc<Profile>>) -> Result<Self> {
        let mut lox = Lox {
            client: cfg.client()?,
            cfg,
            profile,
            denied: Vec::new(),
            denied_uuids: HashSet::new(),
        };
        if let Some(p) = lox.profile.clone().filter(|p| p.restricts_controls()) {
            let aliases = lox.cfg.aliases.clone();
            lox.denied = lox
                .client
                .list_controls(None, None)?
                .into_iter()
                .filter(|c| p.denies(c, &aliases))
                .collect();
            let structure = lox.client.get_structure()?;
            for c in &lox.denied {
                lox.denied_uuids.insert(c.uuid.clone());
                collect_uuids(&structure["controls"][&c.uuid], &mut lox.denied_uuids);
            }
            let top: HashSet<String> = lox.denied.iter().map(|c| c.uuid.clone()).collect();
            lox.client.remove_controls(&top)?;
        }
        Ok(lox)
    }

    /// Refuse a UUID (or `uuid/sub`) that belongs to a control the profile denies.
    pub fn check_uuid(&self, uuid: &str) -> Result<()> {
        let base = uuid.split('/').next().unwrap_or(uuid);
        if self.denied_uuids.contains(uuid) || self.denied_uuids.contains(base) {
            let name = self
                .denied
                .iter()
                .find(|c| c.uuid == base)
                .map(|c| c.name.as_str())
                .unwrap_or(uuid);
            return Err(self.denied_error(name));
        }
        Ok(())
    }

    /// Refuse a lookup of `query` (a name, `Name [Room]`, alias or UUID,
    /// with `room`) that also names a denied control. `found` is the name of
    /// the control the lookup found, if it found one.
    ///
    /// Without this, "Garage" for a denied gate would quietly resolve to the
    /// allowed "Licht Garage", and a failed lookup would say "not found" and
    /// send the model looking for other ways in. A query that names the found
    /// control exactly, and no denied one, goes through.
    fn check_query(&self, query: &str, room: Option<&str>, found: Option<&str>) -> Result<()> {
        if self.denied.is_empty() {
            return Ok(());
        }
        let uuid = self
            .cfg
            .aliases
            .get(query)
            .map(String::as_str)
            .unwrap_or(query);
        let base = uuid.split('/').next().unwrap_or(uuid);
        if let Some(c) = self.denied.iter().find(|c| c.uuid == base) {
            return Err(self.denied_error(&c.name));
        }
        let (name, room) = match query.strip_suffix(']').and_then(|q| q.rsplit_once('[')) {
            Some((n, r)) => (n.trim(), Some(r.trim())),
            None => (query.trim(), room),
        };
        if name.is_empty() {
            return Ok(());
        }
        let has = |hay: &str, needle: &str| hay.to_lowercase().contains(&needle.to_lowercase());
        let matches: Vec<&Control> = self
            .denied
            .iter()
            .filter(|c| {
                has(&c.name, name) && room.is_none_or(|r| has(c.room.as_deref().unwrap_or(""), r))
            })
            .collect();
        let Some(first) = matches.first() else {
            return Ok(());
        };
        let exact = |n: &str| n.eq_ignore_ascii_case(name);
        if found.is_some_and(exact) && !matches.iter().any(|c| exact(&c.name)) {
            return Ok(());
        }
        Err(self.denied_error(&first.name))
    }

    fn denied_error(&self, name: &str) -> anyhow::Error {
        tool_error(
            "denied_by_profile",
            format!(
                "'{}' is not available here (MCP profile '{}'). Do not try other tools for it; the user can use the Loxone app.",
                name,
                self.profile
                    .as_ref()
                    .map(|p| p.name.as_str())
                    .unwrap_or("?")
            ),
        )
    }
}

/// Every UUID inside a control's structure entry: sub-controls and states.
fn collect_uuids(v: &Value, out: &mut HashSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                if k == "subControls" {
                    if let Value::Object(subs) = v {
                        out.extend(subs.keys().cloned());
                    }
                } else if let Value::String(s) = v
                    && !matches!(k.as_str(), "name" | "room" | "cat")
                    && loxone_client::client::is_uuid(s)
                {
                    out.insert(s.clone());
                }
                collect_uuids(v, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| collect_uuids(v, out)),
        _ => {}
    }
}

impl std::ops::Deref for Lox {
    type Target = LoxClient;
    fn deref(&self) -> &LoxClient {
        &self.client
    }
}

impl std::ops::DerefMut for Lox {
    fn deref_mut(&mut self) -> &mut LoxClient {
        &mut self.client
    }
}

// ── Errors ────────────────────────────────────────────────────────────────────

/// A tool failure with an explicit error code (on top of the CLI's codes).
#[derive(Debug)]
pub struct ToolError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ToolError {}

pub fn tool_error(code: &'static str, message: impl std::fmt::Display) -> anyhow::Error {
    ToolError {
        code,
        message: message.to_string(),
    }
    .into()
}

pub fn invalid(message: impl std::fmt::Display) -> anyhow::Error {
    tool_error("invalid_arguments", message)
}

/// The CLI's `-o json` error envelope for a failed tool call.
pub fn error_envelope(e: &anyhow::Error) -> Value {
    let code = match e.downcast_ref::<ToolError>() {
        Some(te) => te.code,
        None => crate::categorize_error(e),
    };
    let mut message = format!("{:#}", e);
    if code == "ambiguous_control" {
        // the resolver speaks CLI; tool callers pass `room` instead of `--room`
        message = message.replace(
            "Use [Room] qualifier or --room flag.",
            "Pass `room`, write the name as 'Name [Room]', or use the UUID.",
        );
    }
    json!({ "ok": false, "error": code, "message": message })
}

// ── Output types ──────────────────────────────────────────────────────────────

/// A control as the tools report it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ControlRef {
    /// Control name as configured in Loxone Config
    pub name: String,
    /// Loxone control type, e.g. Jalousie, LightControllerV2, Switch
    #[serde(rename = "type")]
    pub typ: String,
    pub uuid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The MCP tool that operates this control, if any
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

impl From<&Control> for ControlRef {
    fn from(c: &Control) -> Self {
        Self {
            name: c.name.clone(),
            typ: c.typ.clone(),
            uuid: c.uuid.clone(),
            room: c.room.clone(),
            category: c.cat.clone(),
            tool: tool_for_type(&c.typ).map(str::to_string),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Room {
    pub name: String,
    pub uuid: String,
    /// Number of controls in this room
    pub controls: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RoomList {
    pub count: usize,
    pub rooms: Vec<Room>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ControlList {
    pub count: usize,
    pub controls: Vec<ControlRef>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ControlState {
    #[serde(flatten)]
    pub control: ControlRef,
    /// Main value (number when numeric)
    pub value: Value,
    /// Raw state attributes as the Miniserver reports them. For a blind
    /// (Jalousie): StatePos 0-1 (0 = up/open, 1 = down/closed), StateUp/StateDown
    /// 1 while the motor runs that way, StateShade the slats. Prefer the
    /// interpreted position_percent and moving fields
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub states: BTreeMap<String, Value>,
    /// Blinds only: the states in plain terms
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub blind: Option<BlindInfo>,
    /// Named outputs of the control
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, Value>,
    /// The control is secured (visualization password)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secured: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Sensor {
    #[serde(flatten)]
    pub control: ControlRef,
    pub value: Value,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SensorList {
    pub kind: String,
    pub count: usize,
    pub sensors: Vec<Sensor>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Mood {
    /// Mood ID, for the `light` tool (action=mood)
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct MoodList {
    pub control: ControlRef,
    pub moods: Vec<Mood>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SceneInfo {
    /// Scene ID for `run_scene`
    pub scene: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<usize>,
    /// Set when the scene file could not be loaded
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SceneList {
    pub count: usize,
    pub scenes: Vec<SceneInfo>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SystemStatus {
    pub firmware: String,
    /// running, started, error, booting, updating or unknown
    pub plc_state: String,
    pub plc_running: bool,
    /// Raw heap string, e.g. "12000/32000kB"
    pub heap: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heap_used_kb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heap_total_kb: Option<f64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ActionResult {
    pub ok: bool,
    pub control: ControlRef,
    /// The action in words, e.g. "pos 30"
    pub action: String,
    /// Loxone commands sent (or that would be sent); PINs are masked
    pub commands: Vec<String>,
    /// The equivalent `loxli` command line
    pub cli: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// High-risk action that needs the user's confirmation
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_confirmation: bool,
    /// The user confirmed this high-risk action
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirmed: bool,
    /// Miniserver response code
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<Value>,
    /// Miniserver response value
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// Blinds only: the state after the command
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub blind: Option<BlindInfo>,
    /// Blinds, up/down: the blind did not move after the first command, so it
    /// was sent again
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retried: bool,
    /// Why ok is false, or a note on what was (not) sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct StepResult {
    pub control: String,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SceneRun {
    /// All steps succeeded and the run was not cancelled
    pub ok: bool,
    pub scene: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// The client cancelled the run; remaining steps were skipped
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    pub steps: Vec<StepResult>,
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// A Miniserver value as JSON: numbers become numbers, everything else stays text.
pub fn typed(s: &str) -> Value {
    if let Ok(i) = s.parse::<i64>() {
        return json!(i);
    }
    match s.parse::<f64>() {
        Ok(f) if f.is_finite() => json!(f),
        _ => Value::String(s.to_string()),
    }
}

/// The MCP tool that operates a control type, if any.
pub fn tool_for_type(typ: &str) -> Option<&'static str> {
    Some(match typ {
        "Jalousie" | "CentralJalousie" => "blind",
        "LightControllerV2"
        | "LightController"
        | "CentralLightController"
        | "ColorPickerV2"
        | "ColorPicker"
        | "Dimmer"
        | "EIBDimmer" => "light",
        "Switch" | "Pushbutton" | "TimedSwitch" => "switch",
        "IRoomControllerV2" | "IRoomController" => "thermostat",
        "Gate" | "CentralGate" => "gate",
        "Alarm" => "alarm",
        t if t.contains("DoorLock") => "door",
        _ => return None,
    })
}

type ValueMap = BTreeMap<String, Value>;

/// Parse `/dev/sps/io/{uuid}/all`: the main value, `State*`-style attributes,
/// and named outputs. Outputs come either as `n1`/`v1`, `n2`/`v2`, … attributes
/// on the root element, or as `<output name=".." nr=".." value=".."/>` children
/// (LightControllerV2 circuits); a name used twice gets its `nr` appended.
pub fn parse_all_xml(xml: &str) -> (Option<Value>, ValueMap, ValueMap) {
    use quick_xml::Reader;
    use quick_xml::events::{BytesStart, Event};

    let attrs_of = |e: &BytesStart| crate::xml::attrs(e);
    let mut root: Option<Vec<(String, String)>> = None;
    let mut children: Vec<Vec<(String, String)>> = Vec::new();
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if root.is_none() {
                    root = Some(attrs_of(&e));
                } else if crate::xml::tag(&e) == "output" {
                    children.push(attrs_of(&e));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let attrs = root.unwrap_or_default();
    let get = |k: &str| attrs.iter().find(|(key, _)| key == k).map(|(_, v)| v);
    let value = get("value").map(|v| typed(v));
    let mut states = BTreeMap::new();
    let mut outputs = BTreeMap::new();
    for (k, v) in &attrs {
        let is_indexed = |p: char| {
            k.strip_prefix(p)
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        };
        if is_indexed('n') {
            if !v.is_empty() {
                let val = get(&format!("v{}", &k[1..]))
                    .map(|x| typed(x))
                    .unwrap_or(Value::Null);
                outputs.insert(v.clone(), val);
            }
        } else if is_indexed('v') || matches!(k.as_str(), "control" | "value" | "Code") {
            continue;
        } else {
            states.insert(k.clone(), typed(v));
        }
    }
    let field = |c: &[(String, String)], k: &str| {
        c.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let named = |c: &&Vec<(String, String)>| !field(c, "name").is_empty();
    for c in children.iter().filter(named) {
        let name = field(c, "name");
        let shared = children
            .iter()
            .filter(named)
            .filter(|o| field(o, "name") == name)
            .count()
            > 1;
        let key = if shared {
            format!("{} ({})", name, field(c, "nr"))
        } else {
            name
        };
        outputs.insert(key, typed(&field(c, "value")));
    }
    (value, states, outputs)
}

/// Commands as shown to the model: an alarm PIN is never echoed back.
pub fn visible_commands(action: &Action) -> Vec<String> {
    let cmds = action.commands();
    match action {
        Action::Alarm { pin: Some(pin), .. } => cmds
            .into_iter()
            .map(|c| match c.strip_suffix(&format!("/{}", pin)) {
                Some(base) => format!("{}/****", base),
                None => c,
            })
            .collect(),
        _ => cmds,
    }
}

// ── Read operations ───────────────────────────────────────────────────────────

pub fn list_rooms(lox: &mut Lox) -> Result<RoomList> {
    let denied_rooms = lox
        .profile
        .as_ref()
        .map(|p| p.denied_rooms())
        .unwrap_or_default();
    let controls = lox.list_controls(None, None)?;
    let structure = lox.get_structure()?;
    let mut rooms: Vec<(String, String)> = structure
        .get("rooms")
        .and_then(|r| r.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(uuid, r)| {
                    r.get("name")
                        .and_then(|n| n.as_str())
                        .map(|n| (n.to_string(), uuid.clone()))
                })
                .collect()
        })
        .unwrap_or_default();
    rooms.retain(|(name, _)| {
        let name = name.to_lowercase();
        !denied_rooms.iter().any(|r| name.contains(r))
    });
    rooms.sort();
    let rooms: Vec<Room> = rooms
        .into_iter()
        .map(|(name, uuid)| {
            let controls = controls
                .iter()
                .filter(|c| c.room.as_deref() == Some(name.as_str()))
                .count();
            Room {
                name,
                uuid,
                controls,
            }
        })
        .collect();
    Ok(RoomList {
        count: rooms.len(),
        rooms,
    })
}

pub struct ControlFilter<'a> {
    pub name: Option<&'a str>,
    pub room: Option<&'a str>,
    pub typ: Option<&'a str>,
    pub category: Option<&'a str>,
    pub favorites_only: bool,
}

pub fn list_controls(lox: &mut LoxClient, f: &ControlFilter) -> Result<ControlList> {
    let name = f.name.map(str::to_lowercase);
    let controls: Vec<ControlRef> = lox
        .list_controls_ext(f.typ, f.room, f.category, f.favorites_only)?
        .iter()
        .filter(|c| {
            name.as_deref()
                .is_none_or(|n| c.name.to_lowercase().contains(n))
        })
        .map(ControlRef::from)
        .collect();
    Ok(ControlList {
        count: controls.len(),
        controls,
    })
}

/// Resolve a control name like the CLI does. A control the profile denies
/// is refused with `denied_by_profile`.
pub fn resolve(lox: &mut Lox, name: &str, room: Option<&str>) -> Result<Control> {
    let found = lox
        .resolve_with_room(name, room)
        .and_then(|uuid| lox.find_control(&uuid));
    match found {
        Ok(c) => {
            lox.check_query(name, room, Some(&c.name))?;
            Ok(c)
        }
        Err(e) => {
            lox.check_query(name, room, None)?;
            Err(e.into())
        }
    }
}

pub fn get_control(lox: &mut Lox, name: &str, room: Option<&str>) -> Result<ControlState> {
    let ctrl = resolve(lox, name, room)?;
    let xml = lox.get_all(&ctrl.uuid)?;
    let (value, states, outputs) = parse_all_xml(&xml);
    let blind = blind::is_blind_type(&ctrl.typ)
        .then(|| BlindState::from_states(&states))
        .flatten()
        .map(|s| s.info());
    Ok(ControlState {
        control: ControlRef::from(&ctrl),
        value: value.unwrap_or(Value::Null),
        states,
        blind,
        outputs,
        secured: ctrl.is_secured,
    })
}

/// States of a control that only the WebSocket reports correctly: a
/// lighting controller's circuits are subcontrols, and `/all` answers 383
/// for every one of them whatever the mood (#171).
#[derive(Debug, Default, PartialEq)]
pub struct LiveStates {
    /// Output label → state UUID (the circuits)
    pub outputs: Vec<(String, String)>,
    /// State name → state UUID
    pub states: Vec<(String, String)>,
}

impl LiveStates {
    pub fn uuids(&self) -> Vec<String> {
        self.outputs
            .iter()
            .chain(&self.states)
            .map(|(_, u)| u.clone())
            .collect()
    }
}

/// The live states of a control (its `LoxAPP3.json` entry), if its `/all`
/// answer is wrong for them.
pub fn live_states(ctrl: &Value) -> Option<LiveStates> {
    if ctrl["type"] != "LightControllerV2" {
        return None;
    }
    let mut live = LiveStates::default();
    let mut circuits: Vec<(String, String)> = Vec::new();
    for (key, sub) in ctrl["subControls"].as_object().into_iter().flatten() {
        // the master switch/color acts on all circuits; it is not one
        if key.ends_with("/masterValue") || key.ends_with("/masterColor") {
            continue;
        }
        let states = &sub["states"];
        let Some(uuid) = ["active", "position", "value", "color"]
            .iter()
            .find_map(|k| states[*k].as_str())
        else {
            continue;
        };
        let name = json_val_str(&sub["name"]).unwrap_or_default();
        circuits.push((name, uuid.to_string()));
    }
    for (i, (name, uuid)) in circuits.iter().enumerate() {
        let twice = circuits.iter().filter(|(n, _)| n == name).count() > 1;
        let label = if twice {
            format!("{} ({})", name, i + 1)
        } else {
            name.clone()
        };
        live.outputs.push((label, uuid.clone()));
    }
    if let Some(uuid) = ctrl["states"]["activeMoods"].as_str() {
        live.states.push(("activeMoods".into(), uuid.to_string()));
    }
    Some(live)
}

/// Replace what `/all` reported for `live` with the WebSocket values. A
/// circuit whose state did not arrive reads `null`; a JSON text state is
/// parsed (`activeMoods` → `[778]`).
pub fn apply_live_states(
    state: &mut ControlState,
    live: &LiveStates,
    values: &std::collections::HashMap<String, Value>,
) {
    state.outputs = live
        .outputs
        .iter()
        .map(|(label, uuid)| {
            (
                label.clone(),
                values.get(uuid).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    for (name, uuid) in &live.states {
        if let Some(v) = values.get(uuid) {
            let v = match v.as_str().map(serde_json::from_str::<Value>) {
                Some(Ok(parsed)) => parsed,
                _ => v.clone(),
            };
            state.states.insert(name.clone(), v);
        }
    }
}

pub fn list_sensors(lox: &mut LoxClient, kind: &str, room: Option<&str>) -> Result<SensorList> {
    let controls = lox.list_controls(None, room)?;
    let mut sensors = Vec::new();
    for c in controls.iter().filter(|c| {
        if kind == "energy" {
            is_energy_type(&c.typ)
        } else {
            is_sensor_type(kind, c)
        }
    }) {
        let xml = lox.get_all(&c.uuid).unwrap_or_default();
        let (value, _, _) = parse_all_xml(&xml);
        sensors.push(Sensor {
            control: ControlRef::from(c),
            value: value.unwrap_or(Value::Null),
        });
    }
    Ok(SensorList {
        kind: kind.to_string(),
        count: sensors.len(),
        sensors,
    })
}

/// The energy flow, and optionally the meters ranked by power.
#[derive(Debug, Serialize, JsonSchema)]
pub struct EnergyFlow {
    #[serde(flatten)]
    pub flow: crate::energy::FlowReport,
    /// Meters by current power, highest first (with `top`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_meters: Option<Vec<crate::energy::MeterPower>>,
}

pub fn energy_flow(lox: &mut LoxClient, top: Option<usize>) -> Result<EnergyFlow> {
    let flow = crate::energy::read_flow(lox)?;
    let top_meters = match top {
        Some(n) => Some(crate::energy::top_meters(lox, None, n)?.0),
        None => None,
    };
    Ok(EnergyFlow { flow, top_meters })
}

pub fn list_scenes(lox: &mut Lox) -> Result<SceneList> {
    let cfg = lox.cfg.clone();
    let cfg = &cfg;
    let mut scenes = Vec::new();
    for id in Scene::list_with_config(cfg)? {
        if lox.profile.is_some()
            && let Ok(scene) = Scene::load_with_config(&id, cfg)
            && check_scene(lox, &id, &scene).is_err()
        {
            continue;
        }
        scenes.push(match Scene::load_with_config(&id, cfg) {
            Ok(s) => SceneInfo {
                scene: id,
                name: s.name,
                description: s.description,
                steps: Some(s.steps.len()),
                error: None,
            },
            Err(e) => SceneInfo {
                scene: id,
                name: None,
                description: None,
                steps: None,
                error: Some(format!("{:#}", e)),
            },
        });
    }
    Ok(SceneList {
        count: scenes.len(),
        scenes,
    })
}

/// Which way `get_wiring` follows the wires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trace {
    Up,
    Down,
    Both,
}

/// The logic around one block of the Loxone Config program.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Wiring {
    /// The config the wiring was read from: `gitops` (newest snapshot of the
    /// config repository), `cached` or `downloaded`
    pub config: String,
    /// The app control this block is, if it is visualized
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control: Option<ControlRef>,
    /// With `live`: the app control's main value now (its `value`, `active`
    /// or `position` state), formatted as the app shows it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<crate::logic::LiveValue>,
    /// With `live`: why the live values are missing (the WebSocket failed);
    /// the wiring itself is still the config's
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_error: Option<String>,
    #[serde(flatten)]
    pub wiring: crate::logic::WiringView,
}

/// What `get_wiring` with `live` reads: the streamed states among the wire
/// sources (and the center control's main value). Wires whose source is no
/// streamed state (an unvisualized block, a hardware input) get no value.
pub struct LivePlan {
    owners: std::collections::HashMap<String, crate::logic::StateOwner>,
    /// The center control's main state UUID
    main: Option<String>,
    /// The state UUIDs to read, each once
    pub uuids: Vec<String>,
}

pub fn live_plan(structure: &Value, w: &Wiring) -> LivePlan {
    let owners = crate::logic::state_owners(structure);
    let states = &structure["controls"][&w.wiring.block.uuid]["states"];
    let main = ["value", "active", "position"]
        .iter()
        .find_map(|k| states[*k].as_str())
        .map(str::to_string);
    let v = &w.wiring;
    let mut uuids: Vec<String> = Vec::new();
    let sources = main
        .iter()
        .chain(v.inputs.iter().chain(&v.outputs).map(|x| &x.source))
        .chain(
            v.upstream
                .iter()
                .chain(&v.downstream)
                .flatten()
                .map(|t| &t.source),
        );
    for s in sources {
        if owners.contains_key(s) && !uuids.contains(s) {
            uuids.push(s.clone());
        }
    }
    LivePlan {
        owners,
        main,
        uuids,
    }
}

/// Fill in the values read for `plan` (one WebSocket state dump).
pub fn apply_live_plan(
    w: &mut Wiring,
    plan: &LivePlan,
    values: &std::collections::HashMap<String, Value>,
) {
    let live = |source: &str| crate::logic::live_value(&plan.owners, values, source);
    w.value = plan.main.as_deref().and_then(live);
    let v = &mut w.wiring;
    for x in v.inputs.iter_mut().chain(v.outputs.iter_mut()) {
        x.live = live(&x.source);
    }
    for t in v
        .upstream
        .iter_mut()
        .chain(v.downstream.iter_mut())
        .flatten()
    {
        t.live = live(&t.source);
    }
}

/// The hardware the Miniserver reports against the program file.
#[derive(Debug, Serialize, JsonSchema)]
pub struct HwReport {
    /// The program file compared with
    pub config: String,
    /// Problems first: serial-changed, missing, not-in-program, offline, ok
    pub devices: Vec<crate::hardware::HwEntry>,
    /// Devices per status, before `problems` filters
    pub counts: std::collections::BTreeMap<String, usize>,
}

/// `/data/status` against the hardware of the program file (repo, cache, or
/// an FTP download). Read-only.
pub fn hw_status(lox: &mut Lox, download: bool, problems: bool) -> Result<HwReport> {
    use crate::hardware::{self, HwStatus};
    let snap = if download {
        crate::snapshot::download(&lox.cfg, None)
    } else {
        crate::snapshot::current(&lox.cfg)
    }
    .map_err(|e| {
        tool_error(
            "config_unavailable",
            format!(
                "{:#} — pass download=true to fetch the config from the Miniserver (read-only FTP)",
                e
            ),
        )
    })?;
    let doc = loxone_config::LoxoneDoc::parse(&snap.bytes)
        .with_context(|| format!("cannot read the program file {}", snap.label))?;
    let live = hardware::read_live(&lox.client)?;
    let mut devices = hardware::compare(&live, &hardware::program_devices(&doc));
    let counts = hardware::counts(&devices)
        .into_iter()
        .map(|(s, n)| (s.key().to_string(), n))
        .collect();
    if problems {
        devices.retain(|e| e.status != HwStatus::Ok);
    }
    Ok(HwReport {
        config: snap.label,
        devices,
        counts,
    })
}

/// What is wired to a control or logic block: inputs, outputs, parameters,
/// or the whole path up to the sensors / down to the actuators. Read-only:
/// it reads the `.Loxone` config (repo, cache, or an FTP download).
pub fn get_wiring(
    lox: &mut Lox,
    name: &str,
    room: Option<&str>,
    trace: Option<Trace>,
    depth: usize,
    all_params: bool,
    download: bool,
) -> Result<Wiring> {
    let snap = if download {
        crate::snapshot::download(&lox.cfg, None)
    } else {
        crate::snapshot::current(&lox.cfg)
    }
    .map_err(|e| {
        tool_error(
            "config_unavailable",
            format!(
                "{:#} — pass download=true to fetch the config from the Miniserver (read-only FTP)",
                e
            ),
        )
    })?;
    let l = crate::logic::Logic::parse(&snap.bytes)?;
    // app names, aliases and 'Name [Room]' first, then the config's own titles
    let ctrl = resolve(lox, name, room)
        .ok()
        .filter(|c| l.blocks.contains_key(&c.uuid));
    let uuid = match &ctrl {
        Some(c) => c.uuid.clone(),
        None => l
            .resolve(name, room)
            .map_err(|e| tool_error("not_found", format!("{:#}", e)))?
            .uuid
            .clone(),
    };
    lox.check_uuid(&uuid)?;
    let tr = trace.map(|t| (t != Trace::Down, t != Trace::Up, depth.clamp(1, 8)));
    let wiring = l
        .wiring_view(&uuid, all_params, tr)
        .ok_or_else(|| tool_error("not_found", "the block has no wiring in the config"))?;
    let control = ctrl.as_ref().map(ControlRef::from).or_else(|| {
        lox.find_control(&wiring.block.uuid)
            .ok()
            .map(|c| ControlRef::from(&c))
    });
    Ok(Wiring {
        config: snap.label,
        control,
        value: None,
        live_error: None,
        wiring,
    })
}

// ── Users and access ──────────────────────────────────────────────────────────

#[derive(Debug, Serialize, JsonSchema)]
pub struct UserList {
    pub count: usize,
    pub users: Vec<usermgmt::UserSummary>,
}

pub fn list_users(lox: &mut LoxClient) -> Result<UserList> {
    let mut users = usermgmt::user_list(lox)?;
    users.sort_by_key(|u| u.name.to_lowercase());
    Ok(UserList {
        count: users.len(),
        users,
    })
}

pub fn get_user(lox: &mut LoxClient, name: &str) -> Result<usermgmt::User> {
    usermgmt::resolve_user(lox, name)
}

/// Join the live user with the access rights of the program file: a fresh
/// FTP download (read-only), or the cached config with `cached`.
pub fn access_check(
    lox: &mut Lox,
    user: &str,
    code_touch: Option<&str>,
    cached: bool,
) -> Result<usermgmt::AccessReport> {
    let u = usermgmt::resolve_user(lox, user)?;
    let snap = if cached {
        crate::snapshot::current(&lox.cfg)
    } else {
        crate::snapshot::download(&lox.cfg, None)
    }
    .map_err(|e| {
        tool_error(
            "config_unavailable",
            format!(
                "{:#}. The access rights are in the Loxone Config program: {}",
                e,
                if cached {
                    "pass cached=false to download it from the Miniserver (read-only FTP)"
                } else {
                    "check the FTP access of the Miniserver"
                }
            ),
        )
    })?;
    usermgmt::access_report(lox, &u, code_touch, &snap.bytes, &snap.label)
}

pub fn system_status(lox: &mut LoxClient) -> Result<SystemStatus> {
    let sys = lox.system_status()?;
    Ok(SystemStatus {
        plc_state: sys.plc.name().to_string(),
        plc_running: sys.plc.is_running(),
        heap_used_kb: sys.heap.map(|h| h.used_kb),
        heap_total_kb: sys.heap.map(|h| h.total_kb).filter(|t| *t > 0.0),
        firmware: sys.firmware,
        heap: sys.heap_raw,
    })
}

// ── Actions ───────────────────────────────────────────────────────────────────

/// Is this control on the user's `confirm:` list in the config?
/// See [`actions::on_confirm_list`].
pub fn on_confirm_list(cfg: &Config, ctrl: &Control) -> bool {
    actions::on_confirm_list(
        &cfg.confirm,
        &cfg.aliases,
        &ctrl.uuid,
        &ctrl.name,
        ctrl.room.as_deref(),
    )
}

/// Does this action on this control need the user's confirmation (before the
/// `confirm:` list, which the caller checks)? See [`Action::risk_on`].
pub fn needs_confirmation(action: &Action, ctrl: &Control) -> bool {
    let target = RiskTarget {
        typ: &ctrl.typ,
        icon: ctrl.icon.as_deref(),
        cat_icon: ctrl.cat_icon.as_deref(),
        is_secured: ctrl.is_secured,
        listed: false,
    };
    action.risk_on(&target) == Risk::Confirm
}

/// Resolve the target of an action and check that the action fits its type.
pub fn resolve_for_action(
    lox: &mut Lox,
    name: &str,
    room: Option<&str>,
    action: &Action,
) -> Result<Control> {
    let ctrl = resolve(lox, name, room)?;
    action.check_type(&ctrl.name, &ctrl.typ).map_err(invalid)?;
    Ok(ctrl)
}

/// The result of an action before anything is sent.
pub fn planned(ctrl: &Control, action: &Action) -> ActionResult {
    ActionResult {
        ok: true,
        control: ControlRef::from(ctrl),
        action: action.describe(),
        commands: visible_commands(action),
        cli: action.to_cli(&ctrl.name, ctrl.room.as_deref()),
        dry_run: false,
        needs_confirmation: false,
        confirmed: false,
        code: None,
        value: None,
        blind: None,
        retried: false,
        message: None,
    }
}

/// Send an action's commands and record the Miniserver's answer.
pub fn send(
    lox: &mut LoxClient,
    ctrl: &Control,
    action: &Action,
    out: &mut ActionResult,
) -> Result<()> {
    let mut last = Value::Null;
    let mut io = blind::ClientIo {
        lox,
        uuid: &ctrl.uuid,
    };
    let mut travel = None;
    if let Some(dir) = blind::travel_direction(action) {
        let t = blind::full_travel(&mut io, dir)?;
        out.commands = t.commands.clone();
        last = t.last.clone();
        travel = Some((dir, t));
    } else {
        for cmd in action.commands() {
            last = io.lox.send_cmd(&ctrl.uuid, &cmd)?;
        }
    }
    let code = code_of(&last).map(|c| c.to_string());
    let value = last.pointer("/LL/value").and_then(json_val_str);
    if let Some(code) = &code
        && code != "200"
    {
        bail!(
            "Miniserver rejected '{}' on '{}' (code {}{})",
            action.describe(),
            ctrl.name,
            code,
            value.map(|v| format!(", value {}", v)).unwrap_or_default()
        );
    }
    out.code = code.map(|c| typed(&c));
    out.value = value.map(|v| typed(&v));
    if let Some((dir, t)) = travel {
        out.blind = t.state.map(|s| s.info());
        out.retried = t.retried;
        if !t.ok {
            out.ok = false;
            out.message = Some(t.failure(&ctrl.name, dir));
        } else if t.commands.is_empty() {
            out.message = Some(format!("Already moving {}: nothing sent", dir.as_str()));
        }
    } else if matches!(action, Action::Blind(_)) && blind::is_blind_type(&ctrl.typ) {
        // the answer still says where the blind is; a failed read is no failure
        out.blind = blind::settled_state(&mut io)
            .ok()
            .flatten()
            .map(|s| s.info());
    }
    Ok(())
}

/// Load a scene. Under a profile that denies controls, a scene with a step
/// that does not resolve to an allowed control is refused before anything
/// is sent.
pub fn load_scene(lox: &mut Lox, id: &str) -> Result<Scene> {
    let scene = Scene::load_with_config(id, &lox.cfg)?;
    check_scene(lox, id, &scene)?;
    Ok(scene)
}

fn check_scene(lox: &mut Lox, id: &str, scene: &Scene) -> Result<()> {
    if !lox.profile.as_ref().is_some_and(|p| p.restricts_controls()) {
        return Ok(());
    }
    for step in &scene.steps {
        let uuid = match lox.resolve(&step.control) {
            Ok(u) => u,
            Err(e) => {
                lox.check_query(&step.control, None, None)?;
                return Err(tool_error(
                    "denied_by_profile",
                    format!(
                        "Scene '{}' is refused: its step '{}' does not resolve to a control this MCP profile allows ({:#}).",
                        id, step.control, e
                    ),
                ));
            }
        };
        lox.check_uuid(&uuid)?;
        let base = uuid.split('/').next().unwrap_or(&uuid);
        let found = lox.find_control(base).ok().map(|c| c.name);
        lox.check_query(&step.control, None, found.as_deref())?;
    }
    Ok(())
}

/// Run (or dry-run) one scene step. Failures are recorded, not returned.
pub fn run_step(lox: &mut Lox, step: &SceneStep, dry_run: bool) -> StepResult {
    let mut out = StepResult {
        control: step.control.clone(),
        command: step.cmd.clone(),
        uuid: None,
        ok: false,
        code: None,
        error: None,
    };
    let uuid = match lox.resolve(&step.control) {
        Ok(u) => u,
        Err(e) => {
            out.error = Some(format!("{:#}", e));
            return out;
        }
    };
    out.uuid = Some(uuid.clone());
    if let Err(e) = lox.check_uuid(&uuid) {
        out.error = Some(format!("{:#}", e));
        return out;
    }
    if dry_run {
        out.ok = true;
        return out;
    }
    match lox.send_cmd(&uuid, &step.cmd) {
        Ok(resp) => {
            let code = code_of(&resp);
            out.ok = code.is_none_or(|c| c == 200);
            out.code = code.map(|c| typed(&c.to_string()));
        }
        Err(e) => out.error = Some(format!("{:#}", e)),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions;

    #[test]
    fn parse_all_xml_collects_value_states_and_outputs() {
        let xml = r#"<LL control="dev/sps/io/x/all" value="0.5" Code="200" StatePos="0.3" StateUp="0" n1="Temperatur" v1="21.5" n2="" v2="x"/>"#;
        let (value, states, outputs) = parse_all_xml(xml);
        assert_eq!(value, Some(json!(0.5)));
        assert_eq!(states.get("StatePos"), Some(&json!(0.3)));
        assert_eq!(states.get("StateUp"), Some(&json!(0)));
        assert!(!states.contains_key("control"));
        assert!(!states.contains_key("Code"));
        assert!(!states.contains_key("n1"));
        assert_eq!(outputs.get("Temperatur"), Some(&json!(21.5)));
        assert_eq!(outputs.len(), 1, "empty output names are skipped");
    }

    #[test]
    fn parse_all_xml_reads_output_children() {
        // LightControllerV2 as a Miniserver 17.2 answers `/all`
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<LL control="dev/sps/io/x/all" value="1.000" Code="200">
    <output name="Relais Lichter Büro" nr="1" Type="Switch" value="383"/>
    <output name="Relais Lichter Büro" nr="2" Type="Switch" value="383"/>
    <output name="Spots" nr="3" Type="Dimmer" value="40"/>
    <output name="" nr="4" Type="Switch" value="383"/>
</LL>"#;
        let (value, states, outputs) = parse_all_xml(xml);
        assert_eq!(value, Some(json!(1.0)));
        assert!(
            states.is_empty(),
            "child attributes are not states: {states:?}"
        );
        assert_eq!(outputs.get("Relais Lichter Büro (1)"), Some(&json!(383)));
        assert_eq!(outputs.get("Relais Lichter Büro (2)"), Some(&json!(383)));
        assert_eq!(outputs.get("Spots"), Some(&json!(40)));
        assert_eq!(outputs.len(), 3, "unnamed outputs are skipped");
    }

    #[test]
    fn lighting_circuits_come_from_their_subcontrol_states() {
        // the Pool controller's LoxAPP3.json entry, shortened
        let ctrl = json!({
            "type": "LightControllerV2",
            "states": { "activeMoods": "m-uuid", "moodList": "l-uuid" },
            "subControls": {
                "lc/masterValue": { "name": "Master-Schalter", "type": "Switch",
                                    "states": { "active": "master" } },
                "lc/AI1": { "name": "Rot", "type": "Switch", "states": { "active": "a1" } },
                "lc/AI2": { "name": "Spots", "type": "Dimmer",
                            "states": { "position": "a2", "min": "x" } },
                "lc/AI3": { "name": "Rot", "type": "Switch", "states": { "active": "a3" } }
            }
        });
        let live = live_states(&ctrl).unwrap();
        assert_eq!(
            live.outputs,
            [
                ("Rot (1)".to_string(), "a1".to_string()),
                ("Spots".to_string(), "a2".to_string()),
                ("Rot (3)".to_string(), "a3".to_string()),
            ]
        );
        assert_eq!(
            live.states,
            [("activeMoods".to_string(), "m-uuid".to_string())]
        );
        assert!(live_states(&json!({ "type": "Switch" })).is_none());

        let mut state = ControlState {
            control: ControlRef {
                name: "Pool".into(),
                typ: "LightControllerV2".into(),
                uuid: "lc".into(),
                room: None,
                category: None,
                tool: None,
            },
            value: json!(0),
            blind: None,
            states: BTreeMap::new(),
            outputs: BTreeMap::from([("Rot (1)".to_string(), json!(383))]),
            secured: false,
        };
        let values = std::collections::HashMap::from([
            ("a1".to_string(), json!(0)),
            ("a2".to_string(), json!(40)),
            ("m-uuid".to_string(), json!("[778]")),
        ]);
        apply_live_states(&mut state, &live, &values);
        assert_eq!(state.outputs.get("Rot (1)"), Some(&json!(0)));
        assert_eq!(state.outputs.get("Spots"), Some(&json!(40)));
        assert_eq!(state.outputs.get("Rot (3)"), Some(&Value::Null));
        assert_eq!(state.states.get("activeMoods"), Some(&json!([778])));
    }

    #[test]
    fn live_wiring_reads_streamed_sources_once_and_never_guesses() {
        use crate::logic::{BlockRef, TraceView, WireView, WiringView};
        let block = |title: &str| BlockRef {
            uuid: title.into(),
            title: title.into(),
            typ: String::new(),
            key: None,
            page: None,
            room: None,
            device: None,
        };
        let wire = |key: &str, source: &str| WireView {
            key: key.into(),
            block: block(key),
            also: vec![],
            source: source.into(),
            live: None,
        };
        let mut w = Wiring {
            config: "cached".into(),
            control: None,
            value: None,
            live_error: None,
            wiring: WiringView {
                block: block("light"),
                iname: None,
                params: vec![],
                // the lux sensor; a hardware input nobody streams
                inputs: vec![wire("Lx", "lux-v"), wire("Tr", "hw-input")],
                // a circuit (a subcontrol's state) the Miniserver sent nothing for
                outputs: vec![wire("AQ1", "spots-pos")],
                upstream: Some(vec![TraceView {
                    depth: 1,
                    parent_key: "Lx".into(),
                    block: block("Helligkeit"),
                    cycle: false,
                    source: "lux-v".into(),
                    live: None,
                }]),
                downstream: None,
            },
        };
        let structure = json!({ "controls": {
            "light": { "name": "Licht", "type": "LightControllerV2",
                       "states": { "activeMoods": "moods" },
                       "subControls": { "light/AI1": { "name": "Spots", "type": "Dimmer",
                                                       "states": { "position": "spots-pos" } } } },
            "lux": { "name": "Helligkeit", "type": "InfoOnlyAnalog",
                     "details": { "format": "%.0flx" }, "states": { "value": "lux-v" } }
        }});
        let plan = live_plan(&structure, &w);
        // each streamed source once, the hardware input not at all
        assert_eq!(plan.uuids, ["lux-v", "spots-pos"]);
        let values = std::collections::HashMap::from([("lux-v".to_string(), json!(22000))]);
        apply_live_plan(&mut w, &plan, &values);
        let lx = w.wiring.inputs[0].live.as_ref().unwrap();
        assert_eq!(lx.value, json!(22000));
        assert_eq!(lx.text.as_deref(), Some("22000lx"));
        assert_eq!(lx.control, "Helligkeit");
        assert!(w.wiring.inputs[1].live.is_none());
        let spots = w.wiring.outputs[0].live.as_ref().unwrap();
        assert_eq!(spots.value, Value::Null);
        assert_eq!(spots.control, "Licht / Spots");
        assert_eq!(spots.state, "position");
        let up = &w.wiring.upstream.as_ref().unwrap()[0];
        assert_eq!(up.live.as_ref().unwrap().value, json!(22000));
        // a lighting controller has no main value
        assert!(w.value.is_none());
        let out = serde_json::to_value(&w).unwrap();
        assert_eq!(out["inputs"][0]["live"]["text"], "22000lx");
        assert!(out["inputs"][1].get("live").is_none());
        assert!(out["inputs"][1].get("source").is_none());
    }

    #[test]
    fn typed_values() {
        assert_eq!(typed("1"), json!(1));
        assert_eq!(typed("21.5"), json!(21.5));
        assert_eq!(typed("on"), json!("on"));
        assert_eq!(typed("NaN"), json!("NaN"));
    }

    #[test]
    fn alarm_pin_is_masked() {
        let a = actions::parse_alarm("arm", false, Some("1234".into())).unwrap();
        assert_eq!(visible_commands(&a), vec!["delayedon/1/****"]);
        let b = actions::parse_alarm("disarm", false, Some("0".into())).unwrap();
        assert_eq!(visible_commands(&b), vec!["off/****"]);
    }

    fn ctrl(typ: &str) -> Control {
        Control {
            name: "x".into(),
            uuid: "u".into(),
            typ: typ.into(),
            room: None,
            cat: None,
            is_favorite: false,
            is_secured: false,
            format: None,
            icon: None,
            cat_icon: None,
        }
    }

    #[test]
    fn generic_actions_on_risky_types_need_confirmation() {
        assert!(needs_confirmation(&Action::Off, &ctrl("DoorLock")));
        assert!(needs_confirmation(
            &Action::Raw("open".into()),
            &ctrl("Gate")
        ));
        assert!(needs_confirmation(&Action::Pulse, &ctrl("Alarm")));
        assert!(!needs_confirmation(&Action::On, &ctrl("Switch")));
        let stop = actions::parse_gate("stop").unwrap();
        assert!(!needs_confirmation(&stop, &ctrl("Gate")));
    }

    #[test]
    fn door_opener_push_buttons_need_confirmation() {
        // "Tür öffnen": a Pushbutton in a category with the door-open icon
        let opener = Control {
            cat_icon: Some("IconsFilled/door-open.svg".into()),
            ..ctrl("Pushbutton")
        };
        assert!(needs_confirmation(&Action::Pulse, &opener));
        let keyed = Control {
            icon: Some("IconsFilled/login-key.svg".into()),
            ..ctrl("Pushbutton")
        };
        assert!(needs_confirmation(&Action::Pulse, &keyed));
        let garage = Control {
            cat_icon: Some("IconsFilled/garage-closed-2.svg".into()),
            ..ctrl("Switch")
        };
        assert!(needs_confirmation(&Action::On, &garage));
        let secured = Control {
            is_secured: true,
            ..ctrl("Switch")
        };
        assert!(needs_confirmation(&Action::Off, &secured));
    }

    #[test]
    fn everyday_icons_do_not_need_confirmation() {
        for icon in [
            "IconsFilled/alarm-clock.svg", // "lock" inside "clock"
            "IconsFilled/lightbulb-3.svg",
            "IconsFilled/finger-tapping.svg",
            "IconsFilled/keyboard.svg",
        ] {
            let c = Control {
                cat_icon: Some(icon.into()),
                ..ctrl("Pushbutton")
            };
            assert!(!needs_confirmation(&Action::Pulse, &c), "{icon}");
        }
    }

    #[test]
    fn confirm_list_matches_uuid_alias_name_and_room() {
        let cover = Control {
            name: "Taster Pool Abdeckung Auf".into(),
            uuid: "209765db-028a-3739-ffffed57184a04d2".into(),
            room: Some("Pool".into()),
            ..ctrl("Pushbutton")
        };
        let cfg = |entries: &[&str]| Config {
            confirm: entries.iter().map(|e| e.to_string()).collect(),
            aliases: [("cover".to_string(), cover.uuid.clone())].into(),
            ..Default::default()
        };
        assert!(!on_confirm_list(&cfg(&[]), &cover));
        assert!(on_confirm_list(&cfg(&["pool abdeckung"]), &cover));
        assert!(on_confirm_list(&cfg(&["Pool Abdeckung [Pool]"]), &cover));
        assert!(on_confirm_list(
            &cfg(&["209765DB-028a-3739-ffffed57184a04d2"]),
            &cover
        ));
        assert!(on_confirm_list(&cfg(&["cover"]), &cover));
        assert!(!on_confirm_list(&cfg(&["Pool Abdeckung [Garten]"]), &cover));
        assert!(!on_confirm_list(&cfg(&["Pumpe"]), &cover));
        // a blank entry or a bare room must not match everything
        assert!(!on_confirm_list(&cfg(&["", "  ", "[Pool]"]), &cover));
    }

    #[test]
    fn tool_for_type_maps_common_types() {
        assert_eq!(tool_for_type("Jalousie"), Some("blind"));
        assert_eq!(tool_for_type("LightControllerV2"), Some("light"));
        assert_eq!(tool_for_type("Switch"), Some("switch"));
        assert_eq!(tool_for_type("InfoOnlyAnalog"), None);
    }
}
