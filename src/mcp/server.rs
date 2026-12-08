//! The MCP server: tool definitions (rmcp macros), confirmation of risky
//! actions, and the bridge from async handlers to the blocking Miniserver client.

use anyhow::anyhow;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::{
        router::tool::ToolRouter,
        tool::{InputResponses, RequestState, ToolCallContext, schema_for_output},
        wrapper::Parameters,
    },
    model::{
        CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
        ElicitRequest, ElicitRequestParams, ElicitationSchema, Icon, Implementation, InputRequest,
        InputRequests, InputRequiredResult, ListToolsResult, PaginatedRequestParams,
        ProgressNotificationParam, ProtocolVersion, ResultType, ServerCapabilities, ServerConfig,
    },
    service::{ElicitationError, RequestContext},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::ServerOptions;
use super::config_tools::{self, CliRun, CompileRun};
use super::ops::{self, ActionResult, ControlFilter, SceneRun, invalid, tool_error};
use crate::actions::{self, Action};
use crate::config::Config;
use crate::nfc_learn::{self, LearnIo, LearnedTag};
use crate::usermgmt::{self, UserChange};
use loxone_client::client::{Control, LoxClient};

/// How long a `LoxClient` (and its in-memory structure) is reused before it is
/// rebuilt from config — picks up `loxli cache refresh` and changed credentials.
const CLIENT_TTL: Duration = Duration::from_secs(15 * 60);

/// How long a pending confirmation (MRTR `requestState`) stays valid.
const CONFIRM_TTL: Duration = Duration::from_secs(10 * 60);

/// How long a legacy elicitation waits for the user.
const ELICIT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// `tools/list` never changes while the server runs (SEP-2549 cache hint).
const TOOLS_TTL_MS: u64 = 60 * 60 * 1000;

const INSTRUCTIONS: &str = "\
Controls a Loxone smart home through its Miniserver.
Discover first: list_rooms, then list_controls (filter by room, type or name). \
Each control in list_controls names the tool that operates it.
Address controls by name: a case-insensitive substring match. If a name is ambiguous, \
pass `room` or write it as 'Name [Room]'. UUIDs work too.
Read live values with get_control or list_sensors; get_energy_flow for PV, grid, battery and consumption. To explain why something happened \
(what drives a light, which sensors feed a block), use get_wiring. \
";

const INSTRUCTIONS_ACCESS: &str = "\
For door access at NFC Code Touches: access_check says why a user may or may not open, \
access_log shows who opened when. ";

const INSTRUCTIONS_NFC: &str = "\
To give someone an NFC tag: learn_nfc_tag reads its ID at a Code Touch (tell the user \
first to have the tag or their unlocked phone ready), then assign_nfc_tag pairs it with \
the user. ";

const INSTRUCTIONS_ACTIONS: &str = "\
Every action tool accepts dry_run=true to preview the exact commands without sending them.";

const INSTRUCTIONS_RISKY: &str = "
Doors, gates, the alarm, changes to users (NFC tags, access codes) and controls the \
user listed for confirmation are high-risk: the user is asked to confirm each one. \
If the user declines, do not retry.";

const ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#6dc04b"/><path d="M14 33 32 17l18 16v15a2 2 0 0 1-2 2H38V38H26v12H16a2 2 0 0 1-2-2z" fill="#fff"/></svg>"##;

// ── State ─────────────────────────────────────────────────────────────────────

struct State {
    /// Fixed config (tests); `None` means `Config::load()` on demand.
    cfg: Option<Config>,
    profile: Option<Arc<super::Profile>>,
    lox: Option<(ops::Lox, Instant)>,
}

impl State {
    /// The Miniserver client, created lazily and rebuilt after `CLIENT_TTL`.
    fn client(&mut self) -> anyhow::Result<&mut ops::Lox> {
        let stale = self
            .lox
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() > CLIENT_TTL);
        if stale {
            let cfg = match &self.cfg {
                Some(c) => c.clone(),
                None => Config::load()?,
            };
            self.lox = Some((ops::Lox::new(cfg, self.profile.clone())?, Instant::now()));
        }
        Ok(&mut self.lox.as_mut().expect("client just created").0)
    }
}

/// A risky action waiting for the user's answer (MRTR round trip).
struct Pending {
    /// Binds the answer to the exact control and commands that were shown.
    fingerprint: String,
    created: Instant,
}

// ── Tool parameters ───────────────────────────────────────────────────────────

/// The control an action applies to.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Target {
    /// Control name: case-insensitive substring, 'Name [Room]', alias, or UUID
    pub name: String,
    /// Room name (substring) to disambiguate the control
    #[serde(default)]
    pub room: Option<String>,
    /// Resolve the control and return the commands without sending them
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ControlQuery {
    /// Control name: case-insensitive substring, 'Name [Room]', alias, or UUID
    pub name: String,
    /// Room name (substring) to disambiguate the control
    #[serde(default)]
    pub room: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ControlsFilter {
    /// Filter by control name (substring)
    #[serde(default)]
    pub name: Option<String>,
    /// Filter by room (substring)
    #[serde(default)]
    pub room: Option<String>,
    /// Filter by Loxone type, e.g. Jalousie, LightControllerV2, Switch
    #[serde(default, rename = "type")]
    pub typ: Option<String>,
    /// Filter by category (substring)
    #[serde(default)]
    pub category: Option<String>,
    /// Only favorites
    #[serde(default)]
    pub favorites_only: bool,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum SensorKind {
    #[default]
    All,
    Temperature,
    DoorWindow,
    Motion,
    Smoke,
    Energy,
}

impl SensorKind {
    fn as_str(self) -> &'static str {
        match self {
            SensorKind::All => "all",
            SensorKind::Temperature => "temperature",
            SensorKind::DoorWindow => "door-window",
            SensorKind::Motion => "motion",
            SensorKind::Smoke => "smoke",
            SensorKind::Energy => "energy",
        }
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SensorQuery {
    /// all (default, every sensor except energy meters), temperature, door-window, motion, smoke, or energy
    #[serde(default)]
    pub kind: SensorKind,
    /// Filter by room (substring)
    #[serde(default)]
    pub room: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct EnergyQuery {
    /// Also rank this many meters by current power, highest first
    #[serde(default)]
    pub top: Option<usize>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum TraceDirection {
    Up,
    Down,
    Both,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WiringQuery {
    /// Control or logic block name: case-insensitive substring, 'Name [Room]', alias, or UUID
    pub name: String,
    /// Room name (substring) to disambiguate
    #[serde(default)]
    pub room: Option<String>,
    /// Follow the wires transitively: up (to the sensors), down (to the actuators) or both. Omit for one hop.
    #[serde(default)]
    pub trace: Option<TraceDirection>,
    /// Hops to follow with `trace` (1–8, default 4)
    #[serde(default)]
    pub depth: Option<usize>,
    /// Also list parameters left at their default value
    #[serde(default)]
    pub all_params: bool,
    /// Download the current config from the Miniserver first (read-only FTP, a few seconds)
    #[serde(default)]
    pub download: bool,
    /// Also read the current value on each wire whose source is a state the app streams, and the control's own value (`22000lx`); one WebSocket state read
    #[serde(default)]
    pub live: bool,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ProjectQuery {
    /// Lox Logic project directory (holds lox.toml), relative to the server's working directory. Default: that directory
    #[serde(default)]
    pub project: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct TypesQuery {
    /// One block type, e.g. PulseAt: its purpose, documentation page and ports
    #[serde(default, rename = "type")]
    pub typ: Option<String>,
    /// List the types whose name or purpose mentions this text
    #[serde(default)]
    pub search: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DecompileQuery {
    /// A .Loxone config, relative to the project directory
    pub config: String,
    /// Lox Logic project directory, relative to the server's working directory. Default: that directory
    #[serde(default)]
    pub project: Option<String>,
    /// Only the blocks Lox Logic manages and what they touch, with every parameter
    #[serde(default)]
    pub managed_only: bool,
    /// Also show parameters left at their default
    #[serde(default)]
    pub all_params: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DiffQuery {
    /// The older .Loxone config, relative to the project directory
    pub old: String,
    /// The newer .Loxone config, relative to the project directory
    pub new: String,
    /// Lox Logic project directory, relative to the server's working directory. Default: that directory
    #[serde(default)]
    pub project: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DriftQuery {
    /// Lox Logic project directory, relative to the server's working directory. Default: that directory
    #[serde(default)]
    pub project: Option<String>,
    /// The .Loxone config to check, relative to the project directory. Default: the project's base
    #[serde(default)]
    pub config: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct TestQuery {
    /// Lox Logic project directory, relative to the server's working directory. Default: that directory
    #[serde(default)]
    pub project: Option<String>,
    /// Run only the tests whose name contains this text
    #[serde(default)]
    pub filter: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct HwQuery {
    /// Download the current config from the Miniserver first (read-only FTP, a few seconds)
    #[serde(default)]
    pub download: bool,
    /// Only the devices with a problem
    #[serde(default)]
    pub problems: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UserQuery {
    /// User name (exact, or a unique part of it) or UUID
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AccessLogQuery {
    /// NFC Code Touch: name (or a unique part of it), alias or UUID
    pub code_touch: String,
    /// Number of newest entries to return (default 50, 0 = all)
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AccessCheckQuery {
    /// User name (exact, or a unique part of it) or UUID
    pub user: String,
    /// NFC Code Touch: name, alias or UUID. Omit to check every Code Touch.
    #[serde(default)]
    pub code_touch: Option<String>,
    /// Read the access rights from the cached config instead of downloading the newest one from the Miniserver (read-only FTP, a few seconds). Faster, but may miss recent changes.
    #[serde(default)]
    pub cached: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum SwitchState {
    On,
    Off,
    Pulse,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SwitchParams {
    #[serde(flatten)]
    pub target: Target,
    /// on, off, or pulse (push-button)
    pub state: SwitchState,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum BlindAction {
    Up,
    Down,
    Stop,
    Shade,
    Position,
    Slats,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BlindParams {
    #[serde(flatten)]
    pub target: Target,
    /// up/down (full travel to the end position), stop, shade (automatic shading), position (needs value), slats (needs value)
    pub action: BlindAction,
    /// Required for position and slats (0-100, 100 = closed)
    #[serde(default)]
    #[schemars(range(min = 0, max = 100))]
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum LightAction {
    Mood,
    Dim,
    Color,
}

/// A number or a string.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
#[schemars(inline)]
pub enum Scalar {
    Number(f64),
    Text(String),
}

impl Scalar {
    fn text(&self) -> String {
        match self {
            Scalar::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{}", *n as i64),
            Scalar::Number(n) => n.to_string(),
            Scalar::Text(s) => s.trim().to_string(),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LightParams {
    #[serde(flatten)]
    pub target: Target,
    /// mood (lighting controller), dim (dimmer, 0-100), or color (color picker)
    pub action: LightAction,
    /// mood: plus | minus | off | <mood id>; dim: 0-100; color: #RRGGBB | hsv(h,s,v) | temp(brightness,kelvin)
    pub value: Scalar,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum ThermostatAction {
    Temp,
    Mode,
    Override,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ThermostatParams {
    #[serde(flatten)]
    pub target: Target,
    /// temp (comfort °C), mode (operating mode), or override (°C for `minutes`)
    pub action: ThermostatAction,
    /// °C for temp/override, mode name for mode
    pub value: Scalar,
    /// Override duration in minutes (default 60)
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub minutes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum GateAction {
    Open,
    Close,
    Stop,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GateParams {
    #[serde(flatten)]
    pub target: Target,
    /// open and close need the user's confirmation
    pub action: GateAction,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum AlarmAction {
    Arm,
    ArmHome,
    Disarm,
    Quit,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AlarmParams {
    #[serde(flatten)]
    pub target: Target,
    /// arm, arm-home and disarm need the user's confirmation; quit acknowledges an alarm
    pub action: AlarmAction,
    /// Arm without motion detectors
    #[serde(default)]
    pub no_motion: bool,
    /// Alarm PIN, if the alarm requires one
    #[serde(default)]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum DoorAction {
    Lock,
    Unlock,
    Open,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DoorParams {
    #[serde(flatten)]
    pub target: Target,
    /// Every door action needs the user's confirmation
    pub action: DoorAction,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SceneParams {
    /// Scene ID from list_scenes
    pub scene: String,
    /// List the resolved steps without sending anything
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendParams {
    #[serde(flatten)]
    pub target: Target,
    /// Raw Loxone command, e.g. 'on', 'FullUp', 'setComfortTemperature/21'
    pub command: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LearnParams {
    /// NFC Code Touch: name (or a unique part of it), alias or UUID
    pub code_touch: String,
    /// Seconds to wait for a tag after the user confirms (default 60, at most 300)
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Resolve the Code Touch and return the commands without starting learn mode
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AssignNfcParams {
    /// User name (exact, or a unique part of it) or UUID
    pub user: String,
    /// Tag ID as learn_nfc_tag returned it (hex bytes, spaces optional)
    pub id: String,
    /// Name for the tag, e.g. 'alice phone'
    pub name: String,
    /// Check the change and return the request without sending it
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RemoveNfcParams {
    /// User name (exact, or a unique part of it) or UUID
    pub user: String,
    /// The tag: its ID or its name
    pub tag: String,
    /// Check the change and return the request without sending it
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AccessCodeParams {
    /// User name (exact, or a unique part of it) or UUID
    pub user: String,
    /// The new code: 2 to 8 digits. Never repeated in results or errors.
    pub code: String,
    /// Check the change and return the request (code masked) without sending it
    #[serde(default)]
    pub dry_run: bool,
}

/// The form the user fills in to confirm a high-risk action.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Confirm {
    /// Check to carry out the action
    pub confirm: bool,
}

rmcp::elicit_safe!(Confirm);

// ── Server ────────────────────────────────────────────────────────────────────

/// The outcome of asking the user to confirm a risky action.
enum Confirmation {
    Confirmed,
    Declined,
    /// The client cannot ask the user (no elicitation support).
    Unsupported,
    /// MRTR: hand this back to the client; it retries with the answer.
    Ask(InputRequiredResult),
}

type ToolResponse = Result<CallToolResponse, ErrorData>;

fn respond<T: Serialize>(result: anyhow::Result<T>) -> ToolResponse {
    match result {
        Ok(v) => {
            let value = serde_json::to_value(v)
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            Ok(CallToolResult::structured(value).into())
        }
        Err(e) => fail(e),
    }
}

/// rmcp reports arguments that don't fit the input schema (unknown enum value,
/// missing field) as a plain-text tool error with this prefix.
const ARGUMENT_ERROR_PREFIX: &str = "failed to deserialize parameters:";

/// The message of rmcp's argument error, if this response is one.
fn argument_error(response: &CallToolResponse) -> Option<String> {
    let CallToolResponse::Complete(result) = response else {
        return None;
    };
    if result.is_error != Some(true) {
        return None;
    }
    let text = &result.content.first()?.as_text()?.text;
    let detail = text.strip_prefix(ARGUMENT_ERROR_PREFIX)?.trim();
    Some(format!("Invalid arguments: {}", detail))
}

/// A tool error the model sees: the CLI's JSON error envelope as text.
fn fail(e: anyhow::Error) -> ToolResponse {
    let envelope = ops::error_envelope(&e);
    let text = serde_json::to_string_pretty(&envelope).unwrap_or_else(|_| envelope.to_string());
    Ok(CallToolResult::error(vec![ContentBlock::text(text)]).into())
}

fn modern(ctx: &RequestContext<RoleServer>) -> bool {
    ctx.protocol_version()
        .is_some_and(|v| v.as_str() >= ProtocolVersion::V_2026_07_28.as_str())
}

/// Opens the session an NFC learn runs on: the Miniserver's WebSocket, or a
/// script in tests.
pub type LearnConnector = Arc<
    dyn Fn(Config) -> futures_util::future::BoxFuture<'static, anyhow::Result<Box<dyn LearnIo>>>
        + Send
        + Sync,
>;

fn websocket_learn() -> LearnConnector {
    Arc::new(|cfg| {
        Box::pin(async move {
            let session = loxone_client::stream::Session::open(
                &cfg.connection(),
                loxone_client::stream::CONNECT_TIMEOUT,
            )
            .await?;
            Ok(Box::new(session) as Box<dyn LearnIo>)
        })
    })
}

#[derive(Clone)]
pub struct LoxMcp {
    opts: ServerOptions,
    state: Arc<Mutex<State>>,
    pending: Arc<Mutex<HashMap<String, Pending>>>,
    learn_io: LearnConnector,
    live: super::live::Live,
    /// Runs `loxli logic` and `loxli config` for the config-as-code tools.
    runner: config_tools::Runner,
    tool_router: ToolRouter<Self>,
}

/// Tools that change something; hidden with `--read-only`.
const ACTION_TOOLS: &[&str] = &[
    "switch",
    "blind",
    "light",
    "thermostat",
    "gate",
    "alarm",
    "door",
    "run_scene",
    "send_command",
    "learn_nfc_tag",
    "assign_nfc_tag",
    "remove_nfc_tag",
    "set_access_code",
];

impl LoxMcp {
    pub fn new(opts: ServerOptions) -> Self {
        Self::build(opts, None)
    }

    #[cfg(test)]
    pub fn with_config(opts: ServerOptions, cfg: Config) -> Self {
        Self::build(opts, Some(cfg))
    }

    /// Run the config-as-code tools with this binary instead.
    #[cfg(test)]
    pub fn with_runner(mut self, runner: config_tools::Runner) -> Self {
        self.runner = runner;
        self
    }

    /// Learn NFC tags on `connector`'s sessions instead of the WebSocket.
    #[cfg(test)]
    pub fn with_learn_io(mut self, connector: LearnConnector) -> Self {
        self.learn_io = connector;
        self
    }

    fn build(opts: ServerOptions, cfg: Option<Config>) -> Self {
        let mut tool_router = Self::tool_router();
        if opts.read_only {
            for t in ACTION_TOOLS {
                tool_router.remove_route(t);
            }
        } else if !opts.allow_raw {
            tool_router.remove_route("send_command");
        }
        if let Some(profile) = &opts.profile {
            let denied: Vec<String> = tool_router
                .list_all()
                .into_iter()
                .map(|t| t.name.to_string())
                .filter(|t| !profile.allows_tool(t))
                .collect();
            for t in denied {
                tool_router.remove_route(&t);
            }
        }
        Self {
            state: Arc::new(Mutex::new(State {
                cfg,
                profile: opts.profile.clone(),
                lox: None,
            })),
            opts,
            pending: Arc::new(Mutex::new(HashMap::new())),
            learn_io: websocket_learn(),
            live: super::live::Live::new(),
            runner: config_tools::Runner::current(),
            tool_router,
        }
    }

    /// The tool definitions this server exposes, in `tools/list` order.
    pub fn tools(&self) -> Vec<rmcp::model::Tool> {
        self.tool_router.list_all()
    }

    fn has_tool(&self, name: &str) -> bool {
        self.tool_router.has_route(name)
    }

    /// The server instructions, without the parts about tools this server
    /// does not expose.
    fn instructions(&self) -> String {
        let mut text = INSTRUCTIONS.to_string();
        if self.has_tool("access_check") {
            text.push_str(INSTRUCTIONS_ACCESS);
        }
        if self.has_tool("learn_nfc_tag") {
            text.push_str(INSTRUCTIONS_NFC);
        }
        text.push_str(INSTRUCTIONS_ACTIONS);
        text.push_str(INSTRUCTIONS_RISKY);
        if let Some(p) = &self.opts.profile {
            text.push_str(&format!(
                "\nThis server runs with the MCP profile '{}': some tools and controls are not \
                 available. If the user asks for one, say so. Do not try other tools to get around it.",
                p.name
            ));
        }
        text
    }

    /// Run blocking Miniserver work on tokio's blocking pool.
    async fn blocking<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut ops::Lox) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            f(state.client()?)
        })
        .await
        .map_err(|e| anyhow!("internal error: {}", e))?
    }

    /// Resolve, gate, confirm and send one action.
    async fn act(
        &self,
        target: Target,
        action: anyhow::Result<Action>,
        ctx: RequestContext<RoleServer>,
        request_state: Option<String>,
        input_responses: Option<rmcp::model::InputResponses>,
    ) -> ToolResponse {
        let action = match action {
            Ok(a) => a,
            Err(e) => return fail(invalid(format!("{:#}", e))),
        };
        let Target {
            name,
            room,
            dry_run,
        } = target;
        let dry_run = dry_run || self.opts.dry_run;
        let resolve_action = action.clone();
        let (ctrl, listed) = match self
            .blocking(move |lox| {
                let ctrl = ops::resolve_for_action(lox, &name, room.as_deref(), &resolve_action)?;
                let listed = ops::on_confirm_list(&lox.cfg, &ctrl);
                Ok((ctrl, listed))
            })
            .await
        {
            Ok(c) => c,
            Err(e) => return fail(e),
        };

        let mut out = ops::planned(&ctrl, &action);
        let needs_confirmation =
            (ops::needs_confirmation(&action, &ctrl) || listed) && !self.opts.allow_risky;
        if dry_run {
            out.dry_run = true;
            out.needs_confirmation = needs_confirmation;
            return respond(Ok(out));
        }
        if needs_confirmation {
            match self
                .confirm(&ctx, &ctrl, &action, request_state, input_responses)
                .await
            {
                Ok(Confirmation::Confirmed) => out.confirmed = true,
                Ok(Confirmation::Ask(input)) => return Ok(input.into()),
                Ok(Confirmation::Declined) => {
                    return fail(tool_error(
                        "declined_by_user",
                        format!(
                            "The user declined '{}' on '{}'. Do not retry unless they ask again.",
                            action.describe(),
                            ctrl.name
                        ),
                    ));
                }
                Ok(Confirmation::Unsupported) => {
                    return fail(tool_error(
                        "action_not_allowed",
                        format!(
                            "Refused: '{}' on '{}' needs the user's confirmation (doors, gates, alarm, \
                             and controls on the `confirm:` list in the loxli config) and this MCP client cannot ask the user to confirm it. The user can run it \
                             themselves ({}) or restart the server with `loxli mcp serve --allow-risky`.",
                            action.describe(),
                            ctrl.name,
                            out.cli
                        ),
                    ));
                }
                Err(e) => return fail(e),
            }
        }
        let sent = self
            .blocking(move |lox| {
                ops::send(lox, &ctrl, &action, &mut out)?;
                Ok(out)
            })
            .await;
        match sent {
            // sent, but it did not work (a blind that does not move): the
            // result says why, flagged as an error so the model does not miss it
            Ok(out) if !out.ok => {
                let value = serde_json::to_value(out)
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                Ok(CallToolResult::structured_error(value).into())
            }
            sent => respond(sent),
        }
    }

    /// Ask the user to confirm a risky action.
    ///
    /// Protocol 2026-07-28 uses a multi-round-trip request: the first call
    /// returns `input_required` with an elicitation, the client retries with the
    /// answer and our `requestState`. Older sessions get a regular server-to-client
    /// elicitation request. Either way the question goes to the human, not the model.
    async fn confirm(
        &self,
        ctx: &RequestContext<RoleServer>,
        ctrl: &Control,
        action: &Action,
        request_state: Option<String>,
        input_responses: Option<rmcp::model::InputResponses>,
    ) -> anyhow::Result<Confirmation> {
        let fingerprint = format!("{}|{}", ctrl.uuid, action.commands().join("|"));
        let message = format!(
            "{} — {}{}: {}?\n\nEquivalent command: {}",
            match action {
                Action::Door(_) => "Door lock",
                Action::Gate(_) => "Gate",
                Action::Alarm { .. } => "Alarm",
                _ => "High-risk action",
            },
            ctrl.name,
            ctrl.room
                .as_deref()
                .map(|r| format!(" ({})", r))
                .unwrap_or_default(),
            action.describe(),
            action.to_cli(&ctrl.name, ctrl.room.as_deref()),
        );
        self.ask(ctx, fingerprint, message, request_state, input_responses)
            .await
    }

    /// Ask the user to confirm `message`; `fingerprint` binds a multi-round-trip
    /// answer to exactly what was asked.
    async fn ask(
        &self,
        ctx: &RequestContext<RoleServer>,
        fingerprint: String,
        message: String,
        request_state: Option<String>,
        input_responses: Option<rmcp::model::InputResponses>,
    ) -> anyhow::Result<Confirmation> {
        if modern(ctx) {
            if let Some(state) = request_state {
                let pending = self
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&state);
                let Some(pending) = pending.filter(|p| p.created.elapsed() < CONFIRM_TTL) else {
                    return Err(tool_error(
                        "confirmation_expired",
                        "The confirmation expired or is unknown. Call the tool again.",
                    ));
                };
                if pending.fingerprint != fingerprint {
                    return Err(tool_error(
                        "confirmation_mismatch",
                        "The confirmation was given for a different action. Call the tool again.",
                    ));
                }
                let answer = input_responses
                    .as_ref()
                    .and_then(|r| r.get("confirm"))
                    .cloned()
                    .unwrap_or(Value::Null);
                let accepted = answer["action"] == "accept" && answer["content"]["confirm"] == true;
                return Ok(if accepted {
                    Confirmation::Confirmed
                } else {
                    Confirmation::Declined
                });
            }
            let can_elicit = ctx
                .client_capabilities()
                .is_some_and(|c| c.elicitation.is_some());
            if !can_elicit {
                return Ok(Confirmation::Unsupported);
            }
            let schema = ElicitationSchema::from_type::<Confirm>()
                .map_err(|e| anyhow!("confirmation schema: {}", e))?;
            let mut requests = InputRequests::new();
            requests.insert(
                "confirm".to_string(),
                InputRequest::Elicitation(ElicitRequest::new(
                    ElicitRequestParams::FormElicitationParams {
                        meta: None,
                        message,
                        requested_schema: schema,
                    },
                )),
            );
            let nonce = uuid::Uuid::new_v4().to_string();
            {
                let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
                pending.retain(|_, p| p.created.elapsed() < CONFIRM_TTL);
                pending.insert(
                    nonce.clone(),
                    Pending {
                        fingerprint,
                        created: Instant::now(),
                    },
                );
            }
            return Ok(Confirmation::Ask(InputRequiredResult::new(
                Some(requests),
                Some(nonce),
            )));
        }

        match ctx
            .peer
            .elicit_with_timeout::<Confirm>(message, Some(ELICIT_TIMEOUT))
            .await
        {
            Ok(Some(Confirm { confirm: true })) => Ok(Confirmation::Confirmed),
            Ok(_)
            | Err(ElicitationError::UserDeclined)
            | Err(ElicitationError::UserCancelled)
            | Err(ElicitationError::NoContent) => Ok(Confirmation::Declined),
            Err(ElicitationError::CapabilityNotSupported) => Ok(Confirmation::Unsupported),
            Err(e) => Err(anyhow!("confirmation failed: {}", e)),
        }
    }
}

impl LoxMcp {
    /// Confirm a user-management change or a learn session unless
    /// `--allow-risky`. `None`: go ahead; `Some`: the response to return
    /// (the question, a refusal).
    async fn confirm_change(
        &self,
        ctx: &RequestContext<RoleServer>,
        fingerprint: String,
        question: String,
        cli: &str,
        request_state: Option<String>,
        input_responses: Option<rmcp::model::InputResponses>,
    ) -> Option<ToolResponse> {
        if self.opts.allow_risky {
            return None;
        }
        let message = format!("{}\n\nEquivalent command: {}", question, cli);
        match self
            .ask(ctx, fingerprint, message, request_state, input_responses)
            .await
        {
            Ok(Confirmation::Confirmed) => None,
            Ok(Confirmation::Ask(input)) => Some(Ok(input.into())),
            Ok(Confirmation::Declined) => Some(fail(tool_error(
                "declined_by_user",
                format!(
                    "The user declined: {} Do not retry unless they ask again.",
                    question
                ),
            ))),
            Ok(Confirmation::Unsupported) => Some(fail(tool_error(
                "action_not_allowed",
                format!(
                    "Refused: changes to users and NFC learning need the user's confirmation, \
                     and this MCP client cannot ask the user to confirm. The user can run it \
                     themselves ({}) or restart the server with `loxli mcp serve --allow-risky`.",
                    cli
                ),
            ))),
            Err(e) => Some(fail(e)),
        }
    }

    /// Plan, confirm and carry out a change to a user. `code` is the secret of
    /// set_access_code: it is bound to the confirmation by hash only.
    async fn change_user<F>(
        &self,
        plan: F,
        code: Option<String>,
        dry_run: bool,
        ctx: RequestContext<RoleServer>,
        request_state: Option<String>,
        input_responses: Option<rmcp::model::InputResponses>,
    ) -> ToolResponse
    where
        F: FnOnce(&mut LoxClient) -> anyhow::Result<UserChange> + Send + 'static,
    {
        let mut change = match self.blocking(move |lox| plan(lox)).await {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        if dry_run || self.opts.dry_run {
            change.dry_run = true;
            return respond(Ok(change));
        }
        let mut fingerprint = change.requests.join("|");
        if let Some(code) = &code {
            use sha2::Digest;
            fingerprint.push('|');
            fingerprint.push_str(&hex::encode(sha2::Sha256::digest(code.as_bytes())));
        }
        if let Some(response) = self
            .confirm_change(
                &ctx,
                fingerprint,
                change.question(),
                &change.cli(),
                request_state,
                input_responses,
            )
            .await
        {
            return response;
        }
        change.confirmed = !self.opts.allow_risky;
        respond(
            self.blocking(move |lox| {
                usermgmt::apply(lox, &mut change, code.as_deref())?;
                Ok(change)
            })
            .await,
        )
    }
}

#[tool_router]
impl LoxMcp {
    // ── Read tools ────────────────────────────────────────────────────────────

    #[tool(
        title = "List rooms",
        description = "List all rooms of the Loxone installation with the number of controls in each.",
        output_schema = schema_for_output::<ops::RoomList>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_rooms(&self) -> ToolResponse {
        respond(self.blocking(ops::list_rooms).await)
    }

    #[tool(
        title = "List controls",
        description = "List controls (lights, blinds, switches, sensors, …) with type, room, category and UUID. Filters are case-insensitive substrings and can be combined. Each control names the `tool` that operates it.",
        output_schema = schema_for_output::<ops::ControlList>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_controls(&self, Parameters(f): Parameters<ControlsFilter>) -> ToolResponse {
        let mut list = match self
            .blocking(move |lox| {
                ops::list_controls(
                    lox,
                    &ControlFilter {
                        name: f.name.as_deref(),
                        room: f.room.as_deref(),
                        typ: f.typ.as_deref(),
                        category: f.category.as_deref(),
                        favorites_only: f.favorites_only,
                    },
                )
            })
            .await
        {
            Ok(l) => l,
            Err(e) => return fail(e),
        };
        // under a profile, name only the tools this server offers
        if self.opts.profile.is_some() {
            for c in &mut list.controls {
                if c.tool.as_deref().is_some_and(|t| !self.has_tool(t)) {
                    c.tool = None;
                }
            }
        }
        respond(Ok(list))
    }

    #[tool(
        title = "Get control state",
        description = "Read the live state of one control: main value, raw state attributes and named outputs. For a blind: position_percent (0 = fully up/open, 100 = fully down/closed; while moving, where it is now) and moving (\"up\", \"down\", or null when standing still). A blind is only at an end position when moving is null and position_percent is 0 or 100.",
        output_schema = schema_for_output::<ops::ControlState>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_control(&self, Parameters(q): Parameters<ControlQuery>) -> ToolResponse {
        let read = self
            .blocking(move |lox| {
                let state = ops::get_control(lox, &q.name, q.room.as_deref())?;
                let live = ops::live_states(&lox.get_structure()?["controls"][&state.control.uuid]);
                Ok((state, live, lox.cfg.clone()))
            })
            .await;
        let (mut state, live, cfg) = match read {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        if let Some(live) = live {
            let wait = std::time::Duration::from_secs(10);
            match self
                .live
                .values(cfg.connection(), &live.uuids(), wait)
                .await
            {
                Ok(values) => ops::apply_live_states(&mut state, &live, &values),
                Err(e) => return fail(e),
            }
        }
        respond(Ok(state))
    }

    #[tool(
        title = "List sensor readings",
        description = "Current readings of sensors: temperature, door/window contacts, motion/presence, smoke, or energy meters.",
        output_schema = schema_for_output::<ops::SensorList>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_sensors(&self, Parameters(q): Parameters<SensorQuery>) -> ToolResponse {
        respond(
            self.blocking(move |lox| ops::list_sensors(lox, q.kind.as_str(), q.room.as_deref()))
                .await,
        )
    }

    #[tool(
        title = "Energy flow",
        description = "The house's energy flow now: production (PV), consumption, grid import/export, battery charge/discharge and state of charge, per energy flow monitor node. With `top`, also the meters ranked by current power.",
        output_schema = schema_for_output::<ops::EnergyFlow>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_energy_flow(&self, Parameters(q): Parameters<EnergyQuery>) -> ToolResponse {
        respond(self.blocking(move |lox| ops::energy_flow(lox, q.top)).await)
    }

    #[tool(
        title = "List light moods",
        description = "List the moods (scenes) of a lighting controller with their numeric IDs, for use with the `light` tool (action=mood).",
        output_schema = schema_for_output::<ops::MoodList>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_light_moods(&self, Parameters(q): Parameters<ControlQuery>) -> ToolResponse {
        let resolved = self
            .blocking(move |lox| {
                let (ctrl, mood_list) =
                    crate::inventory::resolve_mood_list(lox, &q.name, q.room.as_deref())?;
                Ok((ctrl, mood_list, lox.cfg.clone()))
            })
            .await;
        let (ctrl, mood_list, cfg) = match resolved {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        let moods = crate::inventory::fetch_mood_list_json(&cfg.connection(), &mood_list)
            .await
            .and_then(|json| actions::parse_mood_list(&json));
        respond(moods.map(|moods| {
            ops::MoodList {
                control: ops::ControlRef::from(&ctrl),
                moods: moods
                    .into_iter()
                    .map(|m| ops::Mood {
                        id: m.id,
                        name: m.name,
                    })
                    .collect(),
            }
        }))
    }

    #[tool(
        title = "List scenes",
        description = "List the user's loxli scenes (named multi-step command sequences) for `run_scene`.",
        output_schema = schema_for_output::<ops::SceneList>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_scenes(&self) -> ToolResponse {
        respond(self.blocking(ops::list_scenes).await)
    }

    #[tool(
        title = "Miniserver status",
        description = "Miniserver firmware version, PLC state and memory usage.",
        output_schema = schema_for_output::<ops::SystemStatus>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn system_status(&self) -> ToolResponse {
        respond(self.blocking(|lox| ops::system_status(lox)).await)
    }

    #[tool(
        title = "Get wiring",
        description = "Why does a control behave the way it does? Shows the Loxone Config logic around a control or logic block: what feeds its inputs and outputs, and its non-default parameters. `trace` follows the path up to the sensors or down to the actuators. `live` adds the current value on each wire where one is streamed. Read-only.",
        output_schema = schema_for_output::<ops::Wiring>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_wiring(&self, Parameters(q): Parameters<WiringQuery>) -> ToolResponse {
        let trace = q.trace.map(|t| match t {
            TraceDirection::Up => ops::Trace::Up,
            TraceDirection::Down => ops::Trace::Down,
            TraceDirection::Both => ops::Trace::Both,
        });
        let live = q.live;
        let read = self
            .blocking(move |lox| {
                let wiring = ops::get_wiring(
                    lox,
                    &q.name,
                    q.room.as_deref(),
                    trace,
                    q.depth.unwrap_or(4),
                    q.all_params,
                    q.download,
                )?;
                let plan = match live {
                    true => Some(ops::live_plan(lox.get_structure()?, &wiring)),
                    false => None,
                };
                Ok((wiring, plan, lox.cfg.clone()))
            })
            .await;
        let (mut wiring, plan, cfg) = match read {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        if let Some(plan) = plan.filter(|p| !p.uuids.is_empty()) {
            let wait = std::time::Duration::from_secs(10);
            match self.live.values(cfg.connection(), &plan.uuids, wait).await {
                Ok(values) => ops::apply_live_plan(&mut wiring, &plan, &values),
                Err(e) => wiring.live_error = Some(format!("{e:#}")),
            }
        }
        respond(Ok(wiring))
    }

    #[tool(
        title = "Hardware status",
        description = "Compare the devices the Miniserver reports (Tree, Air, extensions, network and 1-Wire devices) with the hardware in the Loxone Config program. Status per device: serial-changed (replaced: same name, other serial), missing (in the program, not reported), not-in-program, offline, ok. Read-only.",
        output_schema = schema_for_output::<ops::HwReport>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hw_status(&self, Parameters(q): Parameters<HwQuery>) -> ToolResponse {
        respond(
            self.blocking(move |lox| ops::hw_status(lox, q.download, q.problems))
                .await,
        )
    }

    #[tool(
        title = "Check a Lox Logic module",
        description = "Config as code: check the project's Lox Logic module for errors (syntax, references, block types, ports, wire directions), as `loxli logic check --json`. No base config needed. Read-only.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_check(&self, Parameters(q): Parameters<ProjectQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        respond(self.runner.logic(&dir, &["check", "--json"]).await)
    }

    #[tool(
        title = "Lox Logic block types",
        description = "The block types Lox Logic can create. Without arguments one line per type; `search` filters by name or purpose; `type` gives one type's purpose, documentation page and ports (direction, unit, range, default). Read-only.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_types(&self, Parameters(q): Parameters<TypesQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(None) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        let mut args = vec!["types"];
        if let Some(t) = q.typ.as_deref() {
            args.push(t);
        } else if let Some(s) = q.search.as_deref() {
            args.extend(["--search", s]);
        }
        args.push("--json");
        respond(self.runner.logic(&dir, &args).await)
    }

    #[tool(
        title = "Lox Logic coverage",
        description = "How much of the project's config the module manages: objects per type as managed, extern or untouched, whether Lox Logic can manage each type, and the blocks it could adopt next. Read-only.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_coverage(&self, Parameters(q): Parameters<ProjectQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        respond(self.runner.logic(&dir, &["coverage", "--json"]).await)
    }

    #[tool(
        title = "Decompile a config",
        description = "Print a .Loxone config as Lox Logic, one `page` section per page, for reading. `managed_only` shows only the blocks the module manages. Read-only.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_decompile(&self, Parameters(q): Parameters<DecompileQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        let mut args = vec!["decompile"];
        if q.managed_only {
            args.push("--managed-only");
        }
        if q.all_params {
            args.push("--all-params");
        }
        args.push(&q.config);
        respond(self.runner.logic(&dir, &args).await)
    }

    #[tool(
        title = "Diff two configs",
        description = "What changed between two .Loxone configs: objects, parameters, rooms, categories, schedules, wires, users and access rights (codes as hashes). As `loxli logic diff --json`; exit code 1 when they differ. Read-only.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_diff(&self, Parameters(q): Parameters<DiffQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        respond(
            self.runner
                .logic(&dir, &["diff", "--exit-code", "--json", &q.old, &q.new])
                .await,
        )
    }

    #[tool(
        title = "Drift check",
        description = "Did a config change since the project's last compile (saved from Loxone Config or the app)? Exit code 0 in sync, 1 on drift. Checks the project's base unless `config` names another file, such as a fresh download. Read-only.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_drift(&self, Parameters(q): Parameters<DriftQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        let config = match q.config {
            Some(c) => c,
            None => match config_tools::load_project(&dir) {
                Ok(p) => p.base.display().to_string(),
                Err(e) => return fail(e),
            },
        };
        respond(self.runner.logic(&dir, &["drift", &config]).await)
    }

    #[tool(
        title = "Lint a Lox Logic module",
        description = "Unused and dead parts of the project's module: unused externs and constants, values outside a port's range, blocks whose outputs feed nothing, Touch Pure Flex commands that reach no block, users whose tag opens no door. Exit code 1 on findings. Read-only.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_lint(&self, Parameters(q): Parameters<ProjectQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        respond(self.runner.logic(&dir, &["lint", "."]).await)
    }

    #[tool(
        title = "Compile into a scratch file",
        description = "Compile the project's module into its base, writing the config and a copy of the lockfile to a scratch directory: the project stays as it is. Returns the compile's report, the scratch config's path (`out`) and the diff from the base to it. Nothing goes to the Miniserver.",
        output_schema = schema_for_output::<CompileRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_compile(&self, Parameters(q): Parameters<ProjectQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        respond(self.runner.compile(&dir).await)
    }

    #[tool(
        title = "Run the module's tests",
        description = "Run the test scenarios of the project's module in the built-in simulator. The module is compiled in memory and nothing is written. Exit code 1 when a test fails.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn logic_test(&self, Parameters(q): Parameters<TestQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        let mut args = vec!["test", "."];
        if let Some(f) = q.filter.as_deref() {
            args.extend(["--filter", f]);
        }
        respond(self.runner.logic(&dir, &args).await)
    }

    #[tool(
        title = "Sync check",
        description = "Do the project and the Miniserver agree, as right after a verified push? Checks that the live config is the base, the module compiles to the base without changing the lockfile, and the Automatic Designer's rules did not change since the last push. As `loxli config sync`; exit code 1 when a check fails. Downloads the config (read-only FTP).",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn config_sync(&self, Parameters(q): Parameters<ProjectQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        let args = ["-o", "json", "config", "sync", "."].map(String::from);
        respond(self.runner.run(&dir, &args).await)
    }

    #[tool(
        title = "Push dry run",
        description = "Prepare a push of the project without uploading: download the live config, check for drift, custom changes, user changes and rules changed in the app, compile against it and stage the upload ZIP. Returns what the push would change and why it would refuse. The upload itself is for the user to run (`loxli config push --force`); this tool never uploads. Keeps the downloads and the staged ZIP in the project's backups/ folder.",
        output_schema = schema_for_output::<CliRun>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn config_push_dry_run(&self, Parameters(q): Parameters<ProjectQuery>) -> ToolResponse {
        let dir = match config_tools::project_dir(q.project.as_deref()) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        // No --force: the push ends after staging. --dry-run makes sure.
        let args = ["-o", "json", "--dry-run", "config", "push", "."].map(String::from);
        respond(self.runner.run(&dir, &args).await)
    }

    #[tool(
        title = "List users",
        description = "List the Miniserver's users with their state (enabled, disabled, enabled until/from …) and admin flag. Needs a connection user with the right to manage users.",
        output_schema = schema_for_output::<ops::UserList>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_users(&self) -> ToolResponse {
        respond(self.blocking(|lox| ops::list_users(lox)).await)
    }

    #[tool(
        title = "Get user",
        description = "One user's details: state and validity, groups, NFC tags (name and ID) and the number of access codes (the codes themselves are stored hashed).",
        output_schema = schema_for_output::<crate::usermgmt::User>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_user(&self, Parameters(q): Parameters<UserQuery>) -> ToolResponse {
        respond(self.blocking(move |lox| ops::get_user(lox, &q.name)).await)
    }

    #[tool(
        title = "Access log",
        description = "Access log of an NFC Code Touch: who opened when with which NFC tag, code or the app, and denied attempts. Returns the newest entries, oldest first, in local time.",
        output_schema = schema_for_output::<crate::usermgmt::AccessLog>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn access_log(&self, Parameters(q): Parameters<AccessLogQuery>) -> ToolResponse {
        respond(
            self.blocking(move |lox| {
                let (uuid, _) = crate::usermgmt::find_code_touch(lox, &q.code_touch, &[])?;
                lox.check_uuid(&uuid)?;
                crate::usermgmt::read_access_log(lox, &q.code_touch, q.limit.unwrap_or(50))
            })
            .await,
        )
    }

    #[tool(
        title = "Check door access",
        description = "Why may (or may not) a user open an NFC Code Touch? Checks the live user against the access rights in the Loxone Config program. Verdict per Code Touch: granted, no-access-right, no-credential, user-disabled or unknown-full-access. Warnings flag where the program file and the live state disagree.",
        output_schema = schema_for_output::<crate::usermgmt::AccessReport>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn access_check(&self, Parameters(q): Parameters<AccessCheckQuery>) -> ToolResponse {
        respond(
            self.blocking(move |lox| {
                ops::access_check(lox, &q.user, q.code_touch.as_deref(), q.cached)
            })
            .await,
        )
    }

    // ── Action tools ──────────────────────────────────────────────────────────

    #[tool(
        name = "switch",
        title = "Switch on/off",
        description = "Turn a control on or off, or send a pulse (push-button). Works for switches, lighting controllers and most digital controls.",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    async fn switch(
        &self,
        Parameters(p): Parameters<SwitchParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let action = match p.state {
            SwitchState::On => Action::On,
            SwitchState::Off => Action::Off,
            SwitchState::Pulse => Action::Pulse,
        };
        self.act(p.target, Ok(action), ctx, state, responses).await
    }

    #[tool(
        title = "Move blinds",
        description = "Move a blind/shade (Jalousie). 'up'/'down' travel all the way to the end position (FullUp/FullDown); a blind moving the other way is stopped first, and the result is checked: the blind must start moving within about 2 s, else the command is sent again (retried=true), and ok=false with a message if it still does not move. Do not call up/down again while it moves that way: that could stop it. 'stop' stops it. Position and slats are 0-100 where 100 is fully closed/down. 'shade' starts automatic shading. The result has position_percent (0 = up/open, 100 = down/closed) and moving (\"up\"/\"down\" or null); travel takes up to a minute, so 'moving: down' means it is on its way, not there yet.",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn blind(
        &self,
        Parameters(p): Parameters<BlindParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let action = match (p.action, p.value) {
            (BlindAction::Up, _) => actions::parse_blind("up", None),
            (BlindAction::Down, _) => actions::parse_blind("down", None),
            (BlindAction::Stop, _) => actions::parse_blind("stop", None),
            (BlindAction::Shade, _) => actions::parse_blind("shade", None),
            (BlindAction::Position, v) => actions::parse_blind("pos", v),
            (BlindAction::Slats, Some(v)) => actions::parse_blind("shade", Some(v)),
            (BlindAction::Slats, None) => Err(anyhow!("slats requires a value 0-100")),
        };
        self.act(p.target, action, ctx, state, responses).await
    }

    #[tool(
        title = "Control lights",
        description = "Change a light: switch a lighting controller's mood (plus, minus, off, or a mood ID from list_light_moods), dim a dimmer (0-100), or set a color (#RRGGBB, hsv(h,s,v), or temp(brightness,kelvin)) on a color picker.",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    async fn light(
        &self,
        Parameters(p): Parameters<LightParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let value = p.value.text();
        let action = match p.action {
            LightAction::Mood => actions::parse_mood(&value),
            LightAction::Dim => value
                .parse::<f64>()
                .map_err(|_| anyhow!("dim value must be a number 0-100, got '{}'", value))
                .and_then(actions::parse_dim),
            LightAction::Color => actions::parse_color(&value),
        };
        self.act(p.target, action, ctx, state, responses).await
    }

    #[tool(
        title = "Set room climate",
        description = "Set a room controller: comfort temperature (temp, °C), operating mode (mode: auto, auto-heat, auto-cool, manual, manual-heat, manual-cool), or a temporary override temperature (override, °C, for `minutes`, default 60).",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn thermostat(
        &self,
        Parameters(p): Parameters<ThermostatParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let act = match p.action {
            ThermostatAction::Temp => "temp",
            ThermostatAction::Mode => "mode",
            ThermostatAction::Override => "override",
        };
        let value = p.value.text();
        let action = actions::parse_thermostat(act, Some(&value), p.minutes);
        self.act(p.target, action, ctx, state, responses).await
    }

    #[tool(
        title = "Operate gate",
        description = "Open, close or stop a gate or garage door. open and close are high-risk: the user is asked to confirm.",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn gate(
        &self,
        Parameters(p): Parameters<GateParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let act = match p.action {
            GateAction::Open => "open",
            GateAction::Close => "close",
            GateAction::Stop => "stop",
        };
        self.act(p.target, actions::parse_gate(act), ctx, state, responses)
            .await
    }

    #[tool(
        title = "Operate alarm",
        description = "Arm, arm in home mode, disarm, or acknowledge (quit) the burglar alarm. All but quit are high-risk: the user is asked to confirm.",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn alarm(
        &self,
        Parameters(p): Parameters<AlarmParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let act = match p.action {
            AlarmAction::Arm => "arm",
            AlarmAction::ArmHome => "arm-home",
            AlarmAction::Disarm => "disarm",
            AlarmAction::Quit => "quit",
        };
        let action = actions::parse_alarm(act, p.no_motion, p.code);
        self.act(p.target, action, ctx, state, responses).await
    }

    #[tool(
        title = "Operate door lock",
        description = "Lock, unlock or open a door lock. High-risk: the user is asked to confirm.",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn door(
        &self,
        Parameters(p): Parameters<DoorParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let act = match p.action {
            DoorAction::Lock => "lock",
            DoorAction::Unlock => "unlock",
            DoorAction::Open => "open",
        };
        self.act(p.target, actions::parse_door(act), ctx, state, responses)
            .await
    }

    #[tool(
        title = "Run scene",
        description = "Run one of the user's loxli scenes (see list_scenes). Steps run in order with their configured delays; progress is reported per step and the run stops when the request is cancelled.",
        output_schema = schema_for_output::<SceneRun>(),
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    async fn run_scene(
        &self,
        Parameters(p): Parameters<SceneParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResponse {
        let dry_run = p.dry_run || self.opts.dry_run;
        let id = p.scene.clone();
        let scene = match self.blocking(move |lox| ops::load_scene(lox, &id)).await {
            Ok(s) => s,
            Err(e) => return fail(e),
        };
        let total = scene.steps.len();
        let progress_token = ctx.meta.get_progress_token();
        let mut run = SceneRun {
            ok: true,
            scene: p.scene,
            name: scene.name.clone(),
            dry_run,
            cancelled: false,
            steps: Vec::with_capacity(total),
        };
        for (i, step) in scene.steps.into_iter().enumerate() {
            if ctx.ct.is_cancelled() {
                run.cancelled = true;
                break;
            }
            let delay = Duration::from_millis(step.delay_ms);
            let label = format!("{} → {}", step.control, step.cmd);
            let result = match self
                .blocking(move |lox| Ok(ops::run_step(lox, &step, dry_run)))
                .await
            {
                Ok(r) => r,
                Err(e) => return fail(e),
            };
            run.ok &= result.ok;
            run.steps.push(result);
            if let Some(token) = &progress_token {
                let _ = ctx
                    .peer
                    .notify_progress(
                        ProgressNotificationParam::new(token.clone(), (i + 1) as f64)
                            .with_total(total as f64)
                            .with_message(label),
                    )
                    .await;
            }
            if !dry_run && !delay.is_zero() && i + 1 < total {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = ctx.ct.cancelled() => {
                        run.cancelled = true;
                        break;
                    }
                }
            }
        }
        if run.cancelled {
            run.ok = false;
        }
        respond(Ok(run))
    }

    #[tool(
        title = "Send raw command",
        description = "Send a raw Loxone command string to a control (/jdev/sps/io/{uuid}/{command}), e.g. 'on', 'FullUp', 'setComfortTemperature/21'. Prefer the typed tools.",
        output_schema = schema_for_output::<ActionResult>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn send_command(
        &self,
        Parameters(p): Parameters<SendParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let action = if p.command.trim().is_empty() {
            Err(anyhow!("command must not be empty"))
        } else {
            Ok(Action::Raw(p.command))
        };
        self.act(p.target, action, ctx, state, responses).await
    }

    // ── User management ───────────────────────────────────────────────────────

    #[tool(
        title = "Learn NFC tag",
        description = "Read an NFC tag's ID at an NFC Code Touch. Before calling, tell the user to have the tag or unlocked phone ready to hold to the reader. It waits timeout_secs (default 60). Returns the ID and, for a known tag, its name and user. A tag that is already paired opens the door instead. Pair it with assign_nfc_tag. A secured Code Touch needs LOX_VISU_PASSWORD or visu_password_file. Never ask the user for it. High-risk: the user is asked to confirm.",
        output_schema = schema_for_output::<LearnedTag>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn learn_nfc_tag(
        &self,
        Parameters(p): Parameters<LearnParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let secs = p.timeout_secs.unwrap_or(60);
        if secs == 0 || secs > nfc_learn::MAX_TIMEOUT.as_secs() {
            return fail(invalid("timeout_secs must be between 1 and 300"));
        }
        let timeout = Duration::from_secs(secs);
        let query = p.code_touch.clone();
        let (mut target, cfg) = match self
            .blocking(move |lox| {
                let target = nfc_learn::target(lox, &query)?;
                lox.check_uuid(&target.uuid)?;
                Ok((target, lox.cfg.clone()))
            })
            .await
        {
            Ok(t) => t,
            Err(e) => return fail(e),
        };
        if p.dry_run || self.opts.dry_run {
            return respond(Ok(LearnedTag::planned(&target, timeout)));
        }
        // a secured Code Touch: the visualization password from the
        // environment or the config's file only, never from the client
        if target.secured {
            match crate::visu::from_settings(None, &cfg) {
                Ok(pw) => target.visu_password = pw,
                Err(e) => return fail(e),
            }
            if let Some(e) = target.needs_password() {
                return fail(e);
            }
        }
        let question = format!(
            "Learn an NFC tag at {}? After confirming, hold the NFC tag or the unlocked \
             phone to the reader within {} s.",
            target.name, secs
        );
        let cli = format!("loxli access learn \"{}\"", target.name);
        if let Some(response) = self
            .confirm_change(
                &ctx,
                format!("learn|{}", target.uuid),
                question,
                &cli,
                state,
                responses,
            )
            .await
        {
            return response;
        }
        if let Some(token) = ctx.meta.get_progress_token() {
            let _ = ctx
                .peer
                .notify_progress(
                    ProgressNotificationParam::new(token, 0.0).with_message(format!(
                        "Hold the NFC tag or the unlocked phone to {} now",
                        target.name
                    )),
                )
                .await;
        }
        let learned = async {
            let mut io = (self.learn_io)(cfg).await?;
            nfc_learn::learn(io.as_mut(), &target, timeout, ctx.ct.cancelled()).await
        }
        .await;
        let learned = match learned {
            Ok(l) => l,
            Err(e) => return fail(e),
        };
        // names for the IDs; the tag is read even when the list is not
        let users = self
            .blocking(|lox| Ok(usermgmt::user_list(lox).unwrap_or_default()))
            .await
            .unwrap_or_default();
        respond(Ok(LearnedTag::new(&target, learned, &users)))
    }

    #[tool(
        title = "Assign NFC tag",
        description = "Pair an NFC tag (ID from learn_nfc_tag) with a user under a name. Refuses a tag the user has already. The change may live only in the Miniserver's custom changes until Loxone Config saves the program. High-risk: the user is asked to confirm.",
        output_schema = schema_for_output::<UserChange>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn assign_nfc_tag(
        &self,
        Parameters(p): Parameters<AssignNfcParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let AssignNfcParams {
            user,
            id,
            name,
            dry_run,
        } = p;
        let plan = move |lox: &mut LoxClient| {
            let u = usermgmt::resolve_user(lox, &user)?;
            usermgmt::plan_add_nfc(&u, &id, &name)
        };
        self.change_user(plan, None, dry_run, ctx, state, responses)
            .await
    }

    #[tool(
        title = "Remove NFC tag",
        description = "Remove one of a user's NFC tags, by ID or name. The change may live only in the Miniserver's custom changes until Loxone Config saves the program. High-risk: the user is asked to confirm.",
        output_schema = schema_for_output::<UserChange>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn remove_nfc_tag(
        &self,
        Parameters(p): Parameters<RemoveNfcParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let RemoveNfcParams { user, tag, dry_run } = p;
        let plan = move |lox: &mut LoxClient| {
            let u = usermgmt::resolve_user(lox, &user)?;
            usermgmt::plan_remove_nfc(&u, &tag)
        };
        self.change_user(plan, None, dry_run, ctx, state, responses)
            .await
    }

    #[tool(
        title = "Set access code",
        description = "Set a user's access code for NFC Code Touch keypads (2-8 digits), replacing the current one. The code never appears in results or errors. Fails with code_in_use when another user has it. The change may live only in the Miniserver's custom changes until Loxone Config saves the program. High-risk: the user is asked to confirm.",
        output_schema = schema_for_output::<UserChange>(),
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    async fn set_access_code(
        &self,
        Parameters(p): Parameters<AccessCodeParams>,
        ctx: RequestContext<RoleServer>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
    ) -> ToolResponse {
        let AccessCodeParams {
            user,
            code,
            dry_run,
        } = p;
        let code = code.trim().to_string();
        if let Err(e) = usermgmt::validate_access_code(&code) {
            return fail(invalid(e));
        }
        let plan = move |lox: &mut LoxClient| {
            let u = usermgmt::resolve_user(lox, &user)?;
            Ok(usermgmt::plan_set_code(&u))
        };
        self.change_user(plan, Some(code), dry_run, ctx, state, responses)
            .await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for LoxMcp {
    fn get_info(&self) -> ServerConfig {
        use base64::Engine;
        let icon = format!(
            "data:image/svg+xml;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(ICON_SVG)
        );
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new("loxli", env!("CARGO_PKG_VERSION"))
                    .with_title("Loxone (loxli)")
                    .with_description("Control and inspect a Loxone smart home Miniserver")
                    .with_icons(vec![
                        Icon::new(icon)
                            .with_mime_type("image/svg+xml")
                            .with_sizes(vec!["any".to_string()]),
                    ])
                    .with_website_url("https://github.com/discostu105/loxli"),
            )
            .with_instructions(self.instructions())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> ToolResponse {
        let tcc = ToolCallContext::new(self, request, context);
        let response = self.tool_router.call(tcc).await?;
        // schema errors get the same envelope as every other tool error
        match argument_error(&response) {
            Some(message) => fail(invalid(message)),
            None => Ok(response),
        }
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        // SEP-2549: the list is fixed for the server's lifetime, so it may be cached.
        let hints = modern(&context);
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools: self.tool_router.list_all(),
            meta: None,
            next_cursor: None,
            ttl_ms: hints.then_some(TOOLS_TTL_MS),
            cache_scope: hints.then_some(CacheScope::Public),
        })
    }
}
