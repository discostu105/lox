//! Protocol tests: a real rmcp client talks to `LoxMcp` over an in-memory
//! duplex, against an `httpmock` Miniserver. Every behavior that depends on the
//! lifecycle runs under both MCP 2026-07-28 (`server/discover`, multi-round-trip
//! confirmation) and 2025-11-25 (`initialize`, server-to-client elicitation).

use super::*;
use httpmock::prelude::*;
use rmcp::{
    ClientHandler, ErrorData, RoleClient,
    model::{
        CallToolRequestParams, ClientCapabilities, ClientConfig, ElicitRequestParams, ElicitResult,
        ElicitationAction, Implementation, NumberOrString, ProgressNotificationParam,
        ProgressToken, ProtocolVersion, RequestMetaObject,
    },
    service::{
        ClientLifecycleMode, ClientServiceExt, NotificationContext, RequestContext, RunningService,
    },
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::config::Config;

const LIGHT: &str = "0f1e2d3c-0001-1111-ffff000000000001";
const BLIND: &str = "0f1e2d3c-0002-1111-ffff000000000002";
const DOOR: &str = "0f1e2d3c-0003-1111-ffff000000000003";
const TEMP: &str = "0f1e2d3c-0004-1111-ffff000000000004";
const SWITCH: &str = "0f1e2d3c-0005-1111-ffff000000000005";
const ALARM: &str = "0f1e2d3c-0006-1111-ffff000000000006";
const THERMO: &str = "0f1e2d3c-0007-1111-ffff000000000007";
const OPENER: &str = "0f1e2d3c-0008-1111-ffff000000000008";
const COVER: &str = "0f1e2d3c-000c-1111-ffff00000000000c";

fn structure() -> Value {
    json!({
        "rooms": {
            "r1": { "name": "Wohnzimmer" },
            "r2": { "name": "Küche" },
            "r3": { "name": "Zentral" },
        },
        "cats": {
            "c1": { "name": "Beleuchtung", "image": "IconsFilled/lightbulb-3.svg" },
            "c2": { "name": "Zutritt", "image": "IconsFilled/door-open.svg" },
        },
        "controls": {
            LIGHT: { "name": "Licht Wohnzimmer", "type": "LightControllerV2", "room": "r1", "cat": "c1" },
            BLIND: { "name": "Beschattung Süd", "type": "Jalousie", "room": "r1" },
            DOOR: { "name": "Haustür", "type": "DoorLock", "room": "r1" },
            TEMP: { "name": "Temperatur", "type": "InfoOnlyAnalog", "room": "r2", "details": { "format": "%.1f°" } },
            "0f1e2d3c-0009-1111-ffff000000000009": { "name": "CO2", "type": "InfoOnlyAnalog", "room": "r2", "details": { "format": "%.0fppm" } },
            SWITCH: { "name": "Licht Küche", "type": "Switch", "room": "r2", "cat": "c1" },
            ALARM: { "name": "Alarmanlage", "type": "Alarm", "room": "r1" },
            // a real installation: the thermostat is named like its room, and the
            // front door opener is a plain push-button in an access category
            THERMO: { "name": "Zentral", "type": "IRoomControllerV2", "room": "r3" },
            "0f1e2d3c-000a-1111-ffff00000000000a": { "name": "Jalousie Zentral", "type": "Jalousie", "room": "r3" },
            "0f1e2d3c-000b-1111-ffff00000000000b": { "name": "Spots Küche", "type": "Dimmer", "room": "r2" },
            COVER: { "name": "Pool Abdeckung Auf", "type": "Pushbutton", "room": "r3" },
            OPENER: { "name": "Tür öffnen", "type": "Pushbutton", "room": "r3", "cat": "c2" },
        }
    })
}

async fn miniserver() -> MockServer {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/data/LoxApp3.json");
            then.status(200).json_body(structure());
        })
        .await;
    server
}

/// Mock one command endpoint answering Code 200.
async fn command<'a>(ms: &'a MockServer, uuid: &str, cmd: &str) -> httpmock::Mock<'a> {
    let path = format!("/jdev/sps/io/{}/{}", uuid, cmd);
    let cmd = cmd.to_string();
    ms.mock_async(|when, then| {
        when.method(GET).path(path);
        then.status(200)
            .json_body(json!({ "LL": { "control": cmd, "value": "1", "Code": "200" } }));
    })
    .await
}

/// Mock every command endpoint (to prove nothing was sent).
async fn any_command(ms: &MockServer) -> httpmock::Mock<'_> {
    ms.mock_async(|when, then| {
        when.method(GET).path_includes("/jdev/sps/io/");
        then.status(200)
            .json_body(json!({ "LL": { "Code": "200" } }));
    })
    .await
}

fn config(ms: &MockServer, data_dir: Option<&std::path::Path>) -> Config {
    Config {
        host: ms.base_url(),
        user: "test".into(),
        pass: "test".into(),
        verify_ssl: Some(false),
        data_dir: data_dir.map(|d| d.to_path_buf()).unwrap_or_default(),
        ..Default::default()
    }
}

// ── Test client ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum Lifecycle {
    /// MCP 2026-07-28: `server/discover`, per-request `_meta`, MRTR
    Modern,
    /// MCP 2025-11-25: `initialize` handshake, server-to-client requests
    Legacy,
}

const BOTH: [Lifecycle; 2] = [Lifecycle::Modern, Lifecycle::Legacy];

#[derive(Clone, Copy, PartialEq)]
enum UserAnswer {
    /// The client has no elicitation capability.
    CannotAsk,
    Accept,
    Decline,
}

#[derive(Clone)]
struct TestClient {
    lifecycle: Lifecycle,
    answer: UserAnswer,
    questions: Arc<Mutex<Vec<String>>>,
    progress: Arc<AtomicUsize>,
}

impl TestClient {
    fn new(lifecycle: Lifecycle, answer: UserAnswer) -> Self {
        Self {
            lifecycle,
            answer,
            questions: Arc::default(),
            progress: Arc::default(),
        }
    }
}

impl ClientHandler for TestClient {
    fn get_info(&self) -> ClientConfig {
        let caps = if self.answer == UserAnswer::CannotAsk {
            ClientCapabilities::default()
        } else {
            ClientCapabilities::builder().enable_elicitation().build()
        };
        let mut info = ClientConfig::new(caps, Implementation::new("lox-test", "0"));
        if self.lifecycle == Lifecycle::Legacy {
            info.protocol_version = ProtocolVersion::V_2025_11_25;
        }
        info
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        if let ElicitRequestParams::FormElicitationParams { message, .. } = &request {
            self.questions.lock().unwrap().push(message.clone());
        }
        Ok(match self.answer {
            UserAnswer::Accept => ElicitResult::new(ElicitationAction::Accept)
                .with_content(json!({ "confirm": true })),
            _ => ElicitResult::new(ElicitationAction::Decline),
        })
    }

    async fn on_progress(
        &self,
        _params: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.progress.fetch_add(1, Ordering::SeqCst);
    }
}

type Client = RunningService<RoleClient, TestClient>;

async fn connect(server: LoxMcp, client: TestClient) -> Client {
    let (server_io, client_io) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        if let Ok(running) = server.serve(server_io).await {
            let _ = running.waiting().await;
        }
    });
    let lifecycle = match client.lifecycle {
        Lifecycle::Modern => ClientLifecycleMode::Discover {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        },
        Lifecycle::Legacy => ClientLifecycleMode::Initialize,
    };
    client
        .serve_with_lifecycle(client_io, lifecycle)
        .await
        .expect("client connects")
}

async fn session(ms: &MockServer, opts: ServerOptions, lifecycle: Lifecycle) -> Client {
    connect(
        LoxMcp::with_config(opts, config(ms, None)),
        TestClient::new(lifecycle, UserAnswer::CannotAsk),
    )
    .await
}

/// Call a tool; return (structured content or parsed error envelope, isError).
async fn call(client: &Client, tool: &str, args: Value) -> (Value, bool) {
    call_with(client, CallToolRequestParams::new(tool.to_string()), args).await
}

async fn call_with(client: &Client, params: CallToolRequestParams, args: Value) -> (Value, bool) {
    let params = params.with_arguments(args.as_object().cloned().unwrap_or_default());
    let result = client.call_tool(params).await.expect("tools/call");
    let is_error = result.is_error.unwrap_or(false);
    let value = match &result.structured_content {
        Some(v) => v.clone(),
        None => {
            let text = result
                .content
                .first()
                .and_then(|c| c.as_text())
                .map(|t| t.text.clone())
                .unwrap_or_default();
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        }
    };
    (value, is_error)
}

async fn tool_names(client: &Client) -> Vec<String> {
    client
        .list_all_tools()
        .await
        .expect("tools/list")
        .into_iter()
        .map(|t| t.name.to_string())
        .collect()
}

// ── Lifecycle and listing ─────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn both_lifecycles_connect_and_identify_the_server() {
    for lifecycle in BOTH {
        let ms = miniserver().await;
        let client = session(&ms, ServerOptions::default(), lifecycle).await;
        let info = client.peer_info().expect("server info");
        assert_eq!(
            info.server_info.as_ref().map(|s| s.name.as_str()),
            Some("loxli"),
            "{:?}",
            lifecycle
        );
        let expected = match lifecycle {
            Lifecycle::Modern => ProtocolVersion::V_2026_07_28,
            Lifecycle::Legacy => ProtocolVersion::V_2025_11_25,
        };
        assert_eq!(info.protocol_version, expected);
        assert!(
            info.instructions
                .as_deref()
                .is_some_and(|i| i.contains("list_controls"))
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn default_policy_lists_read_and_action_tools_without_raw() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let names = tool_names(&client).await;
    for t in [
        "list_controls",
        "get_control",
        "switch",
        "blind",
        "light",
        "door",
        "run_scene",
    ] {
        assert!(names.contains(&t.to_string()), "missing {}", t);
    }
    assert!(!names.contains(&"send_command".to_string()));
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "deterministic tool order (2026-07-28)");
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_list_carries_cache_hints_only_for_2026_07_28() {
    let ms = miniserver().await;
    for (lifecycle, expect) in [(Lifecycle::Modern, true), (Lifecycle::Legacy, false)] {
        let client = session(&ms, ServerOptions::default(), lifecycle).await;
        let list = client.list_tools(None).await.expect("tools/list");
        assert_eq!(list.ttl_ms.is_some(), expect, "{:?}", lifecycle);
        assert_eq!(list.cache_scope.is_some(), expect, "{:?}", lifecycle);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_hides_action_tools() {
    let ms = miniserver().await;
    let opts = ServerOptions {
        read_only: true,
        ..Default::default()
    };
    let client = session(&ms, opts, Lifecycle::Modern).await;
    let names = tool_names(&client).await;
    assert!(names.contains(&"get_control".to_string()));
    assert!(
        !names
            .iter()
            .any(|n| n == "switch" || n == "blind" || n == "run_scene")
    );
    let result = client
        .call_tool(CallToolRequestParams::new("switch").with_arguments(Default::default()))
        .await;
    let refused = match result {
        Err(_) => true,
        Ok(r) => r.is_error == Some(true),
    };
    assert!(refused, "hidden tools cannot be called");
}

#[test]
fn allow_raw_adds_send_command() {
    let opts = ServerOptions {
        allow_raw: true,
        ..Default::default()
    };
    let names: Vec<String> = LoxMcp::new(opts)
        .tools()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    assert!(names.contains(&"send_command".to_string()));
}

#[test]
fn every_tool_has_schemas_annotations_and_a_title() {
    let opts = ServerOptions {
        allow_raw: true,
        ..Default::default()
    };
    for t in LoxMcp::new(opts).tools() {
        let v = serde_json::to_value(&t).unwrap();
        let name = t.name.to_string();
        assert!(
            !v["description"].as_str().unwrap_or("").is_empty(),
            "{}",
            name
        );
        assert!(v["title"].is_string(), "{}", name);
        assert_eq!(v["inputSchema"]["type"], "object", "{}", name);
        assert_eq!(v["outputSchema"]["type"], "object", "{}", name);
        assert!(v["annotations"]["readOnlyHint"].is_boolean(), "{}", name);
        let schema = v["inputSchema"].to_string();
        assert!(
            !schema.contains("$ref"),
            "{}: input schema should be inline",
            name
        );
    }
}

#[test]
fn output_schemas_do_not_require_fields_that_may_be_omitted() {
    // Clients validate structuredContent against outputSchema; a field that is
    // skipped when empty/false must not be listed as required.
    let optional = [
        "states",
        "outputs",
        "secured",
        "dry_run",
        "needs_confirmation",
        "confirmed",
        "cancelled",
        "room",
        "category",
        "tool",
        "code",
        "error",
        "description",
        "last_edit",
        "valid_from",
        "valid_until",
        "trust_member",
        "assigned_live",
        "skipped",
        "ext_medium",
        "ext_authority",
    ];
    fn walk(v: &Value, optional: &[&str], tool: &str) {
        if let Some(req) = v.get("required").and_then(|r| r.as_array()) {
            for r in req {
                let name = r.as_str().unwrap_or("");
                // a wiring's inputs/outputs are always there (maybe empty)
                if tool == "get_wiring" && name == "outputs" {
                    continue;
                }
                assert!(
                    !optional.contains(&name),
                    "{}: '{}' is required in the output schema but may be omitted",
                    tool,
                    name
                );
            }
        }
        match v {
            Value::Object(m) => m.values().for_each(|x| walk(x, optional, tool)),
            Value::Array(a) => a.iter().for_each(|x| walk(x, optional, tool)),
            _ => {}
        }
    }
    let opts = ServerOptions {
        allow_raw: true,
        ..Default::default()
    };
    for t in LoxMcp::new(opts).tools() {
        let v = serde_json::to_value(&t).unwrap();
        walk(&v["outputSchema"], &optional, &t.name);
    }
}

#[test]
fn risky_tools_are_marked_destructive() {
    let tools = LoxMcp::new(ServerOptions::default()).tools();
    let destructive = |n: &str| {
        let t = tools.iter().find(|t| t.name == n).unwrap();
        serde_json::to_value(t).unwrap()["annotations"]["destructiveHint"].clone()
    };
    assert_eq!(destructive("door"), true);
    assert_eq!(destructive("gate"), true);
    assert_eq!(destructive("alarm"), true);
    assert_eq!(destructive("blind"), false);
}

// ── Read tools ────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn list_rooms_counts_controls() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "list_rooms", json!({})).await;
    assert!(!err, "{}", out);
    assert_eq!(out["count"], 3);
    let wz = out["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "Wohnzimmer")
        .unwrap();
    assert_eq!(wz["controls"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn list_controls_filters_and_names_tools() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Legacy).await;
    let (out, _) = call(
        &client,
        "list_controls",
        json!({ "room": "wohn", "type": "Jalousie" }),
    )
    .await;
    assert_eq!(out["count"], 1);
    let c = &out["controls"][0];
    assert_eq!(c["name"], "Beschattung Süd");
    assert_eq!(c["tool"], "blind");
    assert_eq!(c["uuid"], BLIND);

    let (out, _) = call(&client, "list_controls", json!({ "name": "licht" })).await;
    assert_eq!(out["count"], 2);
    let (out, _) = call(&client, "list_controls", json!({ "category": "beleucht" })).await;
    assert_eq!(out["count"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn get_control_returns_live_state() {
    let ms = miniserver().await;
    ms.mock_async(|when, then| {
        when.method(GET).path(format!("/dev/sps/io/{}/all", BLIND));
        then.status(200).body(format!(
            r#"<LL control="dev/sps/io/{}/all" value="0.3" Code="200" StatePos="0.3" StateShade="0"/>"#,
            BLIND
        ));
    })
    .await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "get_control", json!({ "name": "Beschattung" })).await;
    assert!(!err, "{}", out);
    assert_eq!(out["value"], 0.3);
    assert_eq!(out["states"]["StatePos"], 0.3);
    assert_eq!(out["room"], "Wohnzimmer");
}

/// Mock a blind's `/all` answer.
async fn blind_state<'a>(ms: &'a MockServer, attrs: &str) -> httpmock::Mock<'a> {
    let body = format!(
        r#"<LL control="dev/sps/io/{}/all" value="0" Code="200" {}/>"#,
        BLIND, attrs
    );
    ms.mock_async(|when, then| {
        when.method(GET).path(format!("/dev/sps/io/{}/all", BLIND));
        then.status(200).body(body);
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn get_control_interprets_a_blind() {
    let ms = miniserver().await;
    blind_state(
        &ms,
        r#"StatePos="0.012" StateUp="0" StateDown="1" StateShade="1""#,
    )
    .await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "get_control", json!({ "name": "Beschattung" })).await;
    assert!(!err, "{}", out);
    assert_eq!(out["position_percent"], 1);
    assert_eq!(out["moving"], "down");
    assert_eq!(out["shade_position_percent"], 100);
    assert_eq!(out["states"]["StateDown"], 1, "raw states stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn blind_down_while_moving_down_sends_nothing() {
    let ms = miniserver().await;
    blind_state(&ms, r#"StatePos="0.4" StateUp="0" StateDown="1""#).await;
    let any = any_command(&ms).await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "down" }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["ok"], true);
    assert_eq!(out["commands"], json!([]));
    assert_eq!(out["moving"], "down");
    assert_eq!(out["position_percent"], 40);
    any.assert_calls_async(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blind_down_at_the_bottom_is_ok() {
    let ms = miniserver().await;
    blind_state(&ms, r#"StatePos="1" StateUp="0" StateDown="0""#).await;
    let down = command(&ms, BLIND, "FullDown").await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "down" }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["ok"], true);
    assert_eq!(out["moving"], Value::Null);
    assert_eq!(out["position_percent"], 100);
    assert!(out.get("retried").is_none(), "{}", out);
    down.assert_calls_async(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blind_that_does_not_move_is_sent_again_and_reported() {
    let ms = miniserver().await;
    blind_state(&ms, r#"StatePos="0" StateUp="0" StateDown="0""#).await;
    let down = command(&ms, BLIND, "FullDown").await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "down" }),
    )
    .await;
    assert!(err, "flagged as an error: {}", out);
    assert_eq!(out["ok"], false);
    assert_eq!(out["retried"], true);
    assert_eq!(out["commands"], json!(["FullDown", "FullDown"]));
    assert!(
        out["message"]
            .as_str()
            .unwrap()
            .contains("did not start moving down"),
        "{}",
        out
    );
    down.assert_calls_async(2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blind_stop_returns_the_state() {
    let ms = miniserver().await;
    blind_state(&ms, r#"StatePos="0.355" StateUp="0" StateDown="0""#).await;
    let stop = command(&ms, BLIND, "stop").await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "stop" }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["commands"], json!(["stop"]));
    assert_eq!(out["position_percent"], 36);
    assert_eq!(out["moving"], Value::Null);
    stop.assert_calls_async(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ambiguous_and_unknown_names_are_tool_errors_with_codes() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "get_control", json!({ "name": "Licht" })).await;
    assert!(err);
    assert_eq!(out["error"], "ambiguous_control");
    let message = out["message"].as_str().unwrap();
    assert!(message.contains("Licht Küche"));
    assert!(message.contains("Pass `room`"), "{message}");
    assert!(!message.contains("--room"), "CLI wording: {message}");

    let (out, err) = call(&client, "get_control", json!({ "name": "Sauna" })).await;
    assert!(err);
    assert_eq!(out["error"], "control_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exact_name_wins_over_names_containing_it() {
    // "Zentral" is also inside "Jalousie Zentral"; the thermostat is still addressable
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    for args in [
        json!({ "name": "Zentral", "action": "temp", "value": 21.5, "dry_run": true }),
        json!({ "name": "zentral", "room": "Zentral", "action": "temp", "value": 21.5, "dry_run": true }),
    ] {
        let (out, err) = call(&client, "thermostat", args).await;
        assert!(!err, "{}", out);
        assert_eq!(out["control"]["uuid"], THERMO);
    }
    // a partial name is still ambiguous
    let (out, err) = call(&client, "get_control", json!({ "name": "Zentr" })).await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "ambiguous_control");
}

#[tokio::test(flavor = "multi_thread")]
async fn dim_on_a_lighting_controller_is_refused() {
    // a LightControllerV2 ignores a bare level but answers 200: don't report success
    let ms = miniserver().await;
    let m = any_command(&ms).await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "light",
        json!({ "name": "Licht Wohnzimmer", "action": "dim", "value": 40 }),
    )
    .await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "invalid_arguments");
    assert!(out["message"].as_str().unwrap().contains("mood"), "{}", out);
    m.assert_calls_async(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn list_sensors_reads_values() {
    let ms = miniserver().await;
    ms.mock_async(|when, then| {
        when.method(GET).path(format!("/dev/sps/io/{}/all", TEMP));
        then.status(200).body(r#"<LL value="21.5" Code="200"/>"#);
    })
    .await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "list_sensors", json!({ "kind": "temperature" })).await;
    assert!(!err, "{}", out);
    assert_eq!(out["count"], 1);
    assert_eq!(out["sensors"][0]["value"], 21.5);

    // an invalid enum value is a tool error the model can read, not a protocol error
    let (out, err) = call(&client, "list_sensors", json!({ "kind": "humidity" })).await;
    assert!(err, "{}", out);
}

const EFM: &str = "0f1e2d3c-00e0-1111-ffff0000000000e0";
const GRID_METER: &str = "0f1e2d3c-00e1-1111-ffff0000000000e1";
const PV_METER: &str = "0f1e2d3c-00e2-1111-ffff0000000000e2";
const BATT_METER: &str = "0f1e2d3c-00e3-1111-ffff0000000000e3";

/// A Miniserver with an energy flow monitor (grid, PV, battery; no load node).
async fn energy_miniserver() -> MockServer {
    let server = MockServer::start_async().await;
    let mut s = structure();
    let node = |t: &str, title: &str, ctrl: &str, st: &str| json!({ "nodeType": t, "title": title, "ctrlUuid": ctrl, "actualEfmState": st });
    s["controls"][EFM] = json!({
        "name": "Energiefluss", "type": "EFM", "room": "r3",
        "details": { "actualFormat": "%.3fkW", "nodes": [
            node("Grid", "Netz", GRID_METER, "s-grid"),
            node("Production", "PV", PV_METER, "s-pv"),
            node("Storage", "Speicher", BATT_METER, "s-batt"),
        ] },
    });
    for (u, name, typ) in [
        (GRID_METER, "Netz", "bidirectional"),
        (PV_METER, "PV", "unidirectional"),
        (BATT_METER, "Speicher", "storage"),
    ] {
        s["controls"][u] = json!({
            "name": name, "type": "Meter", "room": "r3",
            "details": { "type": typ, "actualFormat": "%.3fkW" },
        });
    }
    server
        .mock_async(|when, then| {
            when.method(GET).path("/data/LoxApp3.json");
            then.status(200).json_body(s);
        })
        .await;
    for (u, body) in [
        (
            EFM,
            r#"<LL value="-1.000" Code="200">
                <output name="Gpwr" nr="1" value="-1.000"/>
                <output name="Ppwr" nr="2" value="3.000"/>
                <output name="Spwr" nr="4" value="-0.500"/>
                <SpecialState uuid="s-grid" nr="1" value="-1.000"/>
                <SpecialState uuid="s-pv" nr="2" value="3.000"/>
                <SpecialState uuid="s-batt" nr="3" value="-0.500"/></LL>"#,
        ),
        (GRID_METER, r#"<LL value="-1.000" Code="200"/>"#),
        (PV_METER, r#"<LL value="3.000" Code="200"/>"#),
        (
            BATT_METER,
            r#"<LL value="-0.500" Code="200"><output name="Slvl" nr="16" value="85.000"/></LL>"#,
        ),
    ] {
        server
            .mock_async(|when, then| {
                when.method(GET).path(format!("/dev/sps/io/{}/all", u));
                then.status(200).body(body);
            })
            .await;
    }
    server
}

#[tokio::test(flavor = "multi_thread")]
async fn energy_flow_breaks_down_the_efm() {
    let ms = energy_miniserver().await;
    let opts = ServerOptions {
        read_only: true,
        ..Default::default()
    };
    let client = session(&ms, opts, Lifecycle::Modern).await;
    assert!(
        tool_names(&client)
            .await
            .contains(&"get_energy_flow".to_string())
    );
    let (out, err) = call(&client, "get_energy_flow", json!({})).await;
    assert!(!err, "{}", out);
    assert_eq!(out["monitor"]["name"], "Energiefluss");
    assert_eq!(out["unit"], "kW");
    assert_eq!(out["production"], 3.0);
    assert_eq!(out["grid"], -1.0);
    assert_eq!(out["grid_direction"], "exporting");
    assert_eq!(out["battery"], 0.5, "+ charging");
    assert_eq!(out["battery_direction"], "charging");
    assert_eq!(out["battery_soc"], 85.0);
    // no load node: production + grid − charging
    assert_eq!(out["consumption"], 1.5);
    assert_eq!(out["nodes"].as_array().unwrap().len(), 3);
    assert!(out.get("top_meters").is_none());

    let (out, err) = call(&client, "get_energy_flow", json!({ "top": 2 })).await;
    assert!(!err, "{}", out);
    let top = out["top_meters"].as_array().unwrap();
    assert_eq!(top.len(), 2);
    assert_eq!(top[0]["name"], "PV");
    assert_eq!(top[0]["rank"], 1);
    assert_eq!(top[1]["name"], "Speicher");
}

#[tokio::test(flavor = "multi_thread")]
async fn energy_flow_without_meters_is_a_tool_error() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "get_energy_flow", json!({})).await;
    assert!(err, "{}", out);
    assert!(out.to_string().contains("no energy flow"), "{}", out);
}

#[tokio::test(flavor = "multi_thread")]
async fn system_status_parses_values() {
    let ms = miniserver().await;
    for (path, value) in [
        ("/dev/cfg/version", "15.2.10.14"),
        ("/dev/sps/state", "5"),
        ("/dev/sys/heap", "12000/32000kB"),
    ] {
        ms.mock_async(|when, then| {
            when.method(GET).path(path);
            then.status(200).body(format!(
                r#"<LL control="{}" value="{}" Code="200"/>"#,
                path, value
            ));
        })
        .await;
    }
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "system_status", json!({})).await;
    assert!(!err, "{}", out);
    assert_eq!(out["firmware"], "15.2.10.14");
    assert_eq!(out["plc_running"], true);
    assert_eq!(out["heap_total_kb"], 32000.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_miniserver_is_a_tool_error() {
    // tools/list needs no Miniserver; a tool call reports the problem as a tool error
    let cfg = Config {
        host: "http://127.0.0.1:9".into(),
        ..Default::default()
    };
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), cfg),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    assert!(!tool_names(&client).await.is_empty());
    let (out, err) = call(&client, "list_rooms", json!({})).await;
    assert!(err, "{}", out);
    assert_eq!(out["ok"], false);
}

// ── Action tools ──────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn switch_sends_command() {
    for lifecycle in BOTH {
        let ms = miniserver().await;
        let m = command(&ms, SWITCH, "on").await;
        let client = session(&ms, ServerOptions::default(), lifecycle).await;
        let (out, err) = call(
            &client,
            "switch",
            json!({ "name": "Licht Küche", "state": "on" }),
        )
        .await;
        assert!(!err, "{:?}: {}", lifecycle, out);
        m.assert_async().await;
        assert_eq!(out["ok"], true);
        assert_eq!(out["code"], 200);
        assert_eq!(out["cli"], "loxli on \"Licht Küche\" -r \"Küche\"");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn room_disambiguates() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "switch",
        json!({ "name": "Licht", "room": "Küche", "state": "on", "dry_run": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["control"]["uuid"], SWITCH);
}

#[tokio::test(flavor = "multi_thread")]
async fn blind_position_dry_run_sends_nothing() {
    let ms = miniserver().await;
    let m = any_command(&ms).await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "position", "value": 40, "dry_run": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["dry_run"], true);
    assert_eq!(out["commands"], json!(["manualPosition/40.0000"]));
    m.assert_calls_async(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn global_dry_run_forces_dry_run() {
    let ms = miniserver().await;
    let m = any_command(&ms).await;
    let opts = ServerOptions {
        dry_run: true,
        ..Default::default()
    };
    let client = session(&ms, opts, Lifecycle::Modern).await;
    let (out, _) = call(
        &client,
        "switch",
        json!({ "name": "Licht Küche", "state": "off" }),
    )
    .await;
    assert_eq!(out["dry_run"], true);
    m.assert_calls_async(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_arguments_are_tool_errors() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "position" }),
    )
    .await;
    assert!(err);
    assert_eq!(out["error"], "invalid_arguments");

    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "position", "value": 140 }),
    )
    .await;
    assert!(err);
    assert!(out["message"].as_str().unwrap().contains("0-100"));

    // arguments that don't fit the schema get the same envelope as other errors
    let (out, err) = call(&client, "switch", json!({ "state": "on" })).await;
    assert!(err, "missing name");
    assert_eq!(out["error"], "invalid_arguments", "{}", out);
    assert!(
        out["message"].as_str().unwrap().contains("`name`"),
        "{}",
        out
    );
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Beschattung", "action": "fly" }),
    )
    .await;
    assert!(err);
    assert_eq!(out["error"], "invalid_arguments", "{}", out);
    let message = out["message"].as_str().unwrap();
    assert!(
        message.starts_with("Invalid arguments: unknown variant `fly`"),
        "{message}"
    );

    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Licht Küche", "action": "up" }),
    )
    .await;
    assert!(err);
    assert!(out["message"].as_str().unwrap().contains("not a Jalousie"));
}

#[tokio::test(flavor = "multi_thread")]
async fn light_mood_and_dim() {
    let ms = miniserver().await;
    let m = command(&ms, LIGHT, "changeTo/778").await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "light",
        json!({ "name": "Licht Wohnzimmer", "action": "mood", "value": "off" }),
    )
    .await;
    assert!(!err, "{}", out);
    m.assert_async().await;

    let (out, err) = call(
        &client,
        "light",
        json!({ "name": "Spots Küche", "action": "dim", "value": 30, "dry_run": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["commands"], json!(["30"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn miniserver_error_code_is_a_tool_error() {
    let ms = miniserver().await;
    ms.mock_async(|when, then| {
        when.method(GET)
            .path(format!("/jdev/sps/io/{}/pulse", SWITCH));
        then.status(200)
            .json_body(json!({ "LL": { "value": "0", "Code": "500" } }));
    })
    .await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "switch",
        json!({ "name": "Licht Küche", "state": "pulse" }),
    )
    .await;
    assert!(err);
    assert!(out["message"].as_str().unwrap().contains("code 500"));
}

#[tokio::test(flavor = "multi_thread")]
async fn send_command_passes_raw_command() {
    let ms = miniserver().await;
    let m = command(&ms, BLIND, "FullUp").await;
    let opts = ServerOptions {
        allow_raw: true,
        ..Default::default()
    };
    let client = session(&ms, opts, Lifecycle::Modern).await;
    let (out, err) = call(
        &client,
        "send_command",
        json!({ "name": "Beschattung", "command": "FullUp" }),
    )
    .await;
    assert!(!err, "{}", out);
    m.assert_async().await;
}

// ── Confirmation of risky actions ─────────────────────────────────────────────

async fn confirm_session(
    ms: &MockServer,
    lifecycle: Lifecycle,
    answer: UserAnswer,
) -> (Client, TestClient) {
    let tc = TestClient::new(lifecycle, answer);
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(ms, None)),
        tc.clone(),
    )
    .await;
    (client, tc)
}

#[tokio::test(flavor = "multi_thread")]
async fn risky_action_runs_after_the_user_confirms() {
    for lifecycle in BOTH {
        let ms = miniserver().await;
        let m = command(&ms, DOOR, "open").await;
        let (client, tc) = confirm_session(&ms, lifecycle, UserAnswer::Accept).await;
        let (out, err) = call(
            &client,
            "door",
            json!({ "name": "Haustür", "action": "open" }),
        )
        .await;
        assert!(!err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["confirmed"], true);
        m.assert_async().await;
        let questions = tc.questions.lock().unwrap().clone();
        assert_eq!(questions.len(), 1, "asked exactly once");
        assert!(questions[0].contains("Haustür"), "{}", questions[0]);
        assert!(questions[0].contains("loxli door"), "{}", questions[0]);
    }
}

/// A session whose config lists the pool cover under `confirm:`.
async fn confirm_list_session(ms: &MockServer, opts: ServerOptions, tc: TestClient) -> Client {
    let cfg = Config {
        confirm: vec!["pool abdeckung [Zentral]".into()],
        ..config(ms, None)
    };
    connect(LoxMcp::with_config(opts, cfg), tc).await
}

#[tokio::test(flavor = "multi_thread")]
async fn controls_on_the_confirm_list_need_confirmation() {
    let pulse = json!({ "name": "Pool Abdeckung Auf", "state": "pulse" });
    // not listed: an ordinary push-button, sent straight away
    let ms = miniserver().await;
    let m = command(&ms, COVER, "pulse").await;
    let (client, _) = confirm_session(&ms, Lifecycle::Modern, UserAnswer::CannotAsk).await;
    let (out, err) = call(&client, "switch", pulse.clone()).await;
    assert!(!err, "{}", out);
    m.assert_calls_async(1).await;

    for lifecycle in BOTH {
        // listed, and the client cannot ask: refused, nothing sent
        let ms = miniserver().await;
        let m = any_command(&ms).await;
        let tc = TestClient::new(lifecycle, UserAnswer::CannotAsk);
        let client = confirm_list_session(&ms, ServerOptions::default(), tc).await;
        let (out, err) = call(&client, "switch", pulse.clone()).await;
        assert!(err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["error"], "action_not_allowed");
        assert!(
            out["message"].as_str().unwrap().contains("confirm:"),
            "{}",
            out
        );
        let mut dry = pulse.clone();
        dry["dry_run"] = json!(true);
        let (out, err) = call(&client, "switch", dry).await;
        assert!(!err, "{}", out);
        assert_eq!(out["needs_confirmation"], true);
        m.assert_calls_async(0).await;

        // listed, and the user confirms: sent once
        let ms = miniserver().await;
        let m = command(&ms, COVER, "pulse").await;
        let tc = TestClient::new(lifecycle, UserAnswer::Accept);
        let client = confirm_list_session(&ms, ServerOptions::default(), tc.clone()).await;
        let (out, err) = call(&client, "switch", pulse.clone()).await;
        assert!(!err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["confirmed"], true);
        m.assert_calls_async(1).await;
        assert_eq!(tc.questions.lock().unwrap().len(), 1);
    }

    // --allow-risky covers the list too
    let ms = miniserver().await;
    let m = command(&ms, COVER, "pulse").await;
    let opts = ServerOptions {
        allow_risky: true,
        ..Default::default()
    };
    let tc = TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk);
    let client = confirm_list_session(&ms, opts, tc).await;
    let (out, err) = call(&client, "switch", pulse).await;
    assert!(!err, "{}", out);
    m.assert_calls_async(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn declined_risky_action_sends_nothing() {
    for lifecycle in BOTH {
        let ms = miniserver().await;
        let m = any_command(&ms).await;
        let (client, _) = confirm_session(&ms, lifecycle, UserAnswer::Decline).await;
        let (out, err) = call(
            &client,
            "alarm",
            json!({ "name": "Alarm", "action": "disarm", "code": "4711" }),
        )
        .await;
        assert!(err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["error"], "declined_by_user");
        m.assert_calls_async(0).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn risky_action_is_refused_when_the_client_cannot_ask() {
    for lifecycle in BOTH {
        let ms = miniserver().await;
        let m = any_command(&ms).await;
        let (client, _) = confirm_session(&ms, lifecycle, UserAnswer::CannotAsk).await;
        let (out, err) = call(
            &client,
            "door",
            json!({ "name": "Haustür", "action": "unlock" }),
        )
        .await;
        assert!(err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["error"], "action_not_allowed");
        assert!(out["message"].as_str().unwrap().contains("--allow-risky"));
        m.assert_calls_async(0).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn generic_actions_on_risky_controls_need_confirmation_too() {
    // `switch off` on a door lock would unlock it: same gate as the door tool
    let ms = miniserver().await;
    let m = any_command(&ms).await;
    let (client, _) = confirm_session(&ms, Lifecycle::Modern, UserAnswer::CannotAsk).await;
    let (out, err) = call(
        &client,
        "switch",
        json!({ "name": "Haustür", "state": "off" }),
    )
    .await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "action_not_allowed");
    m.assert_calls_async(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn door_opener_push_buttons_need_confirmation() {
    // "Tür öffnen" is a Pushbutton, but its category icon says door
    for lifecycle in BOTH {
        let ms = miniserver().await;
        let m = any_command(&ms).await;
        let (client, _) = confirm_session(&ms, lifecycle, UserAnswer::CannotAsk).await;
        let (out, err) = call(
            &client,
            "switch",
            json!({ "name": "Tür öffnen", "state": "pulse" }),
        )
        .await;
        assert!(err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["error"], "action_not_allowed");
        m.assert_calls_async(0).await;

        // and once the user confirms, it is sent (2026-07-28: the retry carries requestState)
        let ms = miniserver().await;
        let m = command(&ms, OPENER, "pulse").await;
        let (client, tc) = confirm_session(&ms, lifecycle, UserAnswer::Accept).await;
        let (out, err) = call(
            &client,
            "switch",
            json!({ "name": "Tür öffnen", "state": "pulse" }),
        )
        .await;
        assert!(!err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["confirmed"], true);
        m.assert_calls_async(1).await;
        assert_eq!(tc.questions.lock().unwrap().len(), 1);
    }
    // an ordinary switch is not gated
    let ms = miniserver().await;
    let m = command(&ms, SWITCH, "pulse").await;
    let (client, _) = confirm_session(&ms, Lifecycle::Modern, UserAnswer::CannotAsk).await;
    let (out, err) = call(
        &client,
        "switch",
        json!({ "name": "Licht Küche", "state": "pulse" }),
    )
    .await;
    assert!(!err, "{}", out);
    m.assert_calls_async(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn allow_risky_skips_the_confirmation() {
    let ms = miniserver().await;
    let m = command(&ms, DOOR, "open").await;
    let tc = TestClient::new(Lifecycle::Modern, UserAnswer::Decline);
    let opts = ServerOptions {
        allow_risky: true,
        ..Default::default()
    };
    let client = connect(LoxMcp::with_config(opts, config(&ms, None)), tc.clone()).await;
    let (out, err) = call(
        &client,
        "door",
        json!({ "name": "Haustür", "action": "open" }),
    )
    .await;
    assert!(!err, "{}", out);
    m.assert_async().await;
    assert!(tc.questions.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn dry_run_of_a_risky_action_reports_the_confirmation() {
    let ms = miniserver().await;
    let m = any_command(&ms).await;
    let (client, tc) = confirm_session(&ms, Lifecycle::Modern, UserAnswer::Accept).await;
    let (out, err) = call(
        &client,
        "door",
        json!({ "name": "Haustür", "action": "open", "dry_run": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["needs_confirmation"], true);
    assert!(
        tc.questions.lock().unwrap().is_empty(),
        "dry runs never ask"
    );
    m.assert_calls_async(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn alarm_quit_is_not_risky_and_pins_are_masked() {
    let ms = miniserver().await;
    let m = command(&ms, ALARM, "quit").await;
    let (client, tc) = confirm_session(&ms, Lifecycle::Modern, UserAnswer::Accept).await;
    let (out, err) = call(
        &client,
        "alarm",
        json!({ "name": "Alarm", "action": "quit" }),
    )
    .await;
    assert!(!err, "{}", out);
    m.assert_async().await;
    assert!(tc.questions.lock().unwrap().is_empty());

    let (out, _) = call(
        &client,
        "alarm",
        json!({ "name": "Alarm", "action": "disarm", "code": "4711", "dry_run": true }),
    )
    .await;
    assert!(!out.to_string().contains("4711"), "{}", out);
}

#[tokio::test(flavor = "multi_thread")]
async fn forged_request_state_is_rejected() {
    // A retry with a requestState the server never issued must not run the action.
    let ms = miniserver().await;
    let m = any_command(&ms).await;
    let (client, _) = confirm_session(&ms, Lifecycle::Modern, UserAnswer::Accept).await;
    let mut responses = rmcp::model::InputResponses::new();
    responses.insert(
        "confirm".to_string(),
        json!({ "action": "accept", "content": { "confirm": true } }),
    );
    let params = CallToolRequestParams::new("door")
        .with_input_responses(responses)
        .with_request_state("not-issued-by-the-server");
    let (out, err) = call_with(
        &client,
        params,
        json!({ "name": "Haustür", "action": "open" }),
    )
    .await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "confirmation_expired");
    m.assert_calls_async(0).await;
}

// ── Scenes: progress and cancellation ─────────────────────────────────────────

fn write_scene(dir: &std::path::Path, name: &str, yaml: &str) {
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(dir.join(format!("scenes/{}.yaml", name)), yaml).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn scenes_are_listed_and_run_with_progress() {
    let ms = miniserver().await;
    let on = command(&ms, SWITCH, "on").await;
    let down = command(&ms, BLIND, "FullDown").await;
    let dir = tempfile::tempdir().unwrap();
    write_scene(
        dir.path(),
        "abend",
        "name: Abend\ndescription: Evening\nsteps:\n  - control: Licht Küche\n    cmd: \"on\"\n  - control: Beschattung\n    cmd: FullDown\n  - control: Sauna\n    cmd: \"on\"\n",
    );
    let tc = TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk);
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        tc.clone(),
    )
    .await;

    let (out, err) = call(&client, "list_scenes", json!({})).await;
    assert!(!err, "{}", out);
    assert_eq!(out["scenes"][0]["scene"], "abend");
    assert_eq!(out["scenes"][0]["steps"], 3);

    let mut params = CallToolRequestParams::new("run_scene");
    params.meta = Some(RequestMetaObject::with_progress_token(ProgressToken(
        NumberOrString::Number(7),
    )));
    let (out, err) = call_with(&client, params, json!({ "scene": "abend" })).await;
    assert!(!err, "{}", out);
    on.assert_async().await;
    down.assert_async().await;
    assert_eq!(out["ok"], false, "the unknown control step fails");
    assert_eq!(out["steps"][2]["ok"], false);
    // notifications may trail the response slightly
    for _ in 0..100 {
        if tc.progress.load(Ordering::SeqCst) == 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        tc.progress.load(Ordering::SeqCst),
        3,
        "one progress notification per step"
    );

    let (_, err) = call(&client, "run_scene", json!({ "scene": "nope" })).await;
    assert!(err);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_scene_stops_the_remaining_steps() {
    let ms = miniserver().await;
    let on = command(&ms, SWITCH, "on").await;
    let down = command(&ms, BLIND, "FullDown").await;
    let dir = tempfile::tempdir().unwrap();
    write_scene(
        dir.path(),
        "slow",
        "steps:\n  - control: Licht Küche\n    cmd: \"on\"\n    delay_ms: 3000\n  - control: Beschattung\n    cmd: FullDown\n",
    );
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    let request = rmcp::model::ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(
        CallToolRequestParams::new("run_scene")
            .with_arguments(json!({ "scene": "slow" }).as_object().cloned().unwrap()),
    ));
    let handle = client
        .peer()
        .send_cancellable_request(request, Default::default())
        .await
        .expect("request sent");
    // wait until the first step went out, then cancel during the 3 s delay
    for _ in 0..100 {
        if on.calls_async().await == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    on.assert_async().await;
    handle
        .cancel(Some("user stopped it".into()))
        .await
        .expect("cancel");
    // without the cancellation the second step would go out after 3 s
    tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
    down.assert_calls_async(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn modern_confirmation_is_a_multi_round_trip_bound_to_the_action() {
    let ms = miniserver().await;
    let m = any_command(&ms).await;
    let (client, tc) = confirm_session(&ms, Lifecycle::Modern, UserAnswer::Accept).await;
    let args = |action: &str| {
        json!({ "name": "Haustür", "action": action })
            .as_object()
            .cloned()
            .unwrap()
    };

    // round 1: the server answers input_required with an elicitation and a requestState
    let first = client
        .call_tool_once(CallToolRequestParams::new("door").with_arguments(args("open")))
        .await
        .expect("tools/call");
    let rmcp::model::CallToolResponse::InputRequired(input) = first else {
        panic!("expected input_required, got {:?}", first);
    };
    let state = input.request_state.clone().expect("requestState");
    assert!(
        input
            .input_requests
            .as_ref()
            .is_some_and(|r| r.contains_key("confirm"))
    );
    assert!(
        tc.questions.lock().unwrap().is_empty(),
        "no server-to-client request"
    );

    // round 2 with the answer, but for a different action: rejected, nothing sent
    let mut responses = rmcp::model::InputResponses::new();
    responses.insert(
        "confirm".to_string(),
        json!({ "action": "accept", "content": { "confirm": true } }),
    );
    let retry = CallToolRequestParams::new("door")
        .with_arguments(args("unlock"))
        .with_input_responses(responses.clone())
        .with_request_state(state.clone());
    let (out, err) = call_with(
        &client,
        retry,
        json!({ "name": "Haustür", "action": "unlock" }),
    )
    .await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "confirmation_mismatch");

    // the requestState is single-use: replaying it for the original action fails too
    let replay = CallToolRequestParams::new("door")
        .with_input_responses(responses)
        .with_request_state(state);
    let (out, err) = call_with(
        &client,
        replay,
        json!({ "name": "Haustür", "action": "open" }),
    )
    .await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "confirmation_expired");
    m.assert_calls_async(0).await;
}

// ── Wiring ────────────────────────────────────────────────────────────────────

/// A tiny `.Loxone` program: Präsenz → Licht Wohnzimmer (MoveOn 900) → AQ1
/// → output ref → a Tree dimmer.
fn wiring_config(dir: &std::path::Path) {
    let xml = format!(
        "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<ControlList Version=\"1\">\r\n\
<C Type=\"Document\" V=\"175\" U=\"2e000000-0000-0000-ffff000000000001\" Title=\"Test\">\r\n\
<C Type=\"PlaceCaption\" V=\"175\" U=\"2e000000-0000-0000-ffff000000000003\" Title=\"Rooms\">\r\n\
<C Type=\"Place\" V=\"175\" U=\"2e000000-0000-0000-ffff0000000000a1\" Title=\"Wohnzimmer\"/>\r\n</C>\r\n\
<C Type=\"LoxLIVE\" V=\"175\" U=\"2e000000-0000-0000-ffff000000000004\" Title=\"MS\">\r\n\
<C Type=\"LoxTree\" V=\"175\" U=\"2e000000-0000-0000-ffff000000000007\" Title=\"Tree\">\r\n\
<C Type=\"TreeDevice\" V=\"175\" U=\"2e000000-0000-0000-ffff000000000009\" Title=\"Dimmer Tree\">\r\n\
<C Type=\"TreeAactor\" V=\"175\" U=\"2e000000-0000-0000-ffff0000000000d1\" Title=\"Spots\">\r\n\
<Co K=\"AI\" U=\"2e000000-0000-0000-ffff0000000000d2\"><In Input=\"2e000000-0000-0000-ffff0000000000c3\"/></Co>\r\n\
<IoData Pr=\"2e000000-0000-0000-ffff0000000000a1\"/>\r\n</C>\r\n</C>\r\n</C>\r\n</C>\r\n\
<C Type=\"Program\" V=\"175\" U=\"2e000000-0000-0000-ffff000000000002\" Title=\"MS\">\r\n\
<C Type=\"Page\" V=\"175\" U=\"2e000000-0000-0001-ffff000000000000\" Title=\"Wohnzimmer\">\r\n\
<C Type=\"PresenceDetector\" V=\"175\" U=\"2e000000-0000-0000-ffff0000000000b1\" Title=\"Präsenz\">\r\n\
<Co K=\"Q\" U=\"2e000000-0000-0000-ffff0000000000b2\"/>\r\n\
<IoData Pr=\"2e000000-0000-0000-ffff0000000000a1\"/>\r\n</C>\r\n\
<C Type=\"LightController2\" V=\"175\" U=\"{LIGHT}\" Title=\"Licht Wohnzimmer\">\r\n\
<Co K=\"Mv\" U=\"2e000000-0000-0000-ffff0000000000e1\"><In Input=\"2e000000-0000-0000-ffff0000000000b2\"/></Co>\r\n\
<Co K=\"MoveOn\" Def=\"900\" U=\"2e000000-0000-0000-ffff0000000000e2\"/>\r\n\
<Co K=\"AQ1\" U=\"2e000000-0000-0000-ffff0000000000e3\"/>\r\n\
<IoData Pr=\"2e000000-0000-0000-ffff0000000000a1\"/>\r\n</C>\r\n\
<C Type=\"OutputRef\" V=\"175\" U=\"2e000000-0000-0000-ffff0000000000c1\" Title=\"Spots\" Ref=\"2e000000-0000-0000-ffff0000000000d1\">\r\n\
<Co K=\"AI\" U=\"2e000000-0000-0000-ffff0000000000c2\"><In Input=\"2e000000-0000-0000-ffff0000000000e3\"/></Co>\r\n\
<Co K=\"AQ\" U=\"2e000000-0000-0000-ffff0000000000c3\"/>\r\n</C>\r\n\
</C>\r\n</C>\r\n</C>\r\n</ControlList>\r\n"
    );
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("config.Loxone"), xml).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn get_wiring_explains_a_control_from_the_config() {
    let ms = miniserver().await;
    let dir = tempfile::tempdir().unwrap();
    wiring_config(dir.path());
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    // the app name resolves to the block; params, inputs and outputs
    let (out, err) = call(&client, "get_wiring", json!({ "name": "Licht Wohnzimmer" })).await;
    assert!(!err, "{}", out);
    assert_eq!(out["config"], "cached");
    assert_eq!(out["block"]["uuid"], LIGHT);
    assert_eq!(out["block"]["page"], "Wohnzimmer");
    assert_eq!(out["control"]["tool"], "light");
    assert_eq!(out["params"][0]["key"], "MoveOn");
    assert!(
        out["params"][0]["text"]
            .as_str()
            .unwrap()
            .contains("15 min"),
        "{}",
        out
    );
    assert_eq!(out["inputs"][0]["key"], "Mv");
    assert_eq!(out["inputs"][0]["block"]["title"], "Präsenz");
    // the output ref is folded away: AQ1 drives the dimmer on the Tree device
    assert_eq!(out["outputs"][0]["block"]["title"], "Spots");
    assert_eq!(out["outputs"][0]["block"]["device"], "Dimmer Tree");
    // blocks that are no app control resolve by their config title
    let (out, err) = call(
        &client,
        "get_wiring",
        json!({ "name": "Präsenz", "trace": "down", "depth": 3 }),
    )
    .await;
    assert!(!err, "{}", out);
    assert!(out.get("control").is_none());
    let down = out["downstream"].as_array().unwrap();
    assert_eq!(down[0]["block"]["title"], "Licht Wohnzimmer");
    assert_eq!(down[1]["depth"], 2);
    assert_eq!(down[1]["block"]["title"], "Spots");
}

#[tokio::test(flavor = "multi_thread")]
async fn live_wiring_without_a_streamed_source_opens_no_websocket() {
    let ms = miniserver().await;
    let dir = tempfile::tempdir().unwrap();
    wiring_config(dir.path());
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    // the test structure streams none of the wire sources: nothing to read,
    // no value guessed, no error
    let (out, err) = call(
        &client,
        "get_wiring",
        json!({ "name": "Licht Wohnzimmer", "live": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["inputs"][0]["block"]["title"], "Präsenz");
    assert!(out["inputs"][0].get("live").is_none(), "{}", out);
    assert!(out.get("live_error").is_none(), "{}", out);
    assert!(out.get("value").is_none(), "{}", out);
}

#[tokio::test(flavor = "multi_thread")]
async fn live_wiring_keeps_the_config_when_the_websocket_fails() {
    // the presence detector is an app control streaming its Q connector
    let mut s = structure();
    s["controls"]["2e000000-0000-0000-ffff0000000000b1"] = json!({
        "name": "Präsenz", "type": "PresenceDetector", "room": "r1",
        "states": { "active": "2e000000-0000-0000-ffff0000000000b2" }
    });
    let ms = MockServer::start_async().await;
    ms.mock_async(|when, then| {
        when.method(GET).path("/data/LoxApp3.json");
        then.status(200).json_body(s);
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    wiring_config(dir.path());
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    // the mock speaks no WebSocket: the wiring comes back without values
    let (out, err) = call(
        &client,
        "get_wiring",
        json!({ "name": "Licht Wohnzimmer", "live": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["inputs"][0]["block"]["title"], "Präsenz");
    assert!(out["inputs"][0].get("live").is_none(), "{}", out);
    assert!(out["live_error"].is_string(), "{}", out);
    // without `live` nothing is read
    let (out, err) = call(&client, "get_wiring", json!({ "name": "Licht Wohnzimmer" })).await;
    assert!(!err, "{}", out);
    assert!(out.get("live_error").is_none(), "{}", out);
}

#[tokio::test(flavor = "multi_thread")]
async fn get_wiring_without_a_config_says_how_to_get_one() {
    let ms = miniserver().await;
    let dir = tempfile::tempdir().unwrap();
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    let (out, err) = call(&client, "get_wiring", json!({ "name": "Licht Wohnzimmer" })).await;
    assert!(err);
    assert_eq!(out["error"], "config_unavailable");
    assert!(out["message"].as_str().unwrap().contains("download=true"));
}

// ── Users and access ──────────────────────────────────────────────────────────

const ALICE: &str = "1a2b3c4d-0001-0001-ffff000000000001";
const BOB: &str = "1a2b3c4d-0001-0002-ffff000000000002";
const FAMILY: &str = "1a2b3c4d-0002-0001-ffff000000000001";
const FULL_ACCESS: &str = "1a2b3c4d-0002-0002-ffff000000000002";
const TOUCH: &str = "0f1e2d3c-000d-1111-ffff00000000000d";
const ALWAYS: &str = "1a2b3c4d-0004-0001-ffff000000000001";
const LEARN_RESULT: &str = crate::nfc_learn::tests::RESULT;

/// A user-management answer: JSON in a string in the LL envelope.
fn ll(control: &str, value: Value) -> Value {
    json!({ "LL": { "control": control, "value": value.to_string(), "Code": "200" } })
}

/// A Miniserver with an NFC Code Touch, alice (NFC tag, direct access right)
/// and bob (only in the full-access group).
async fn access_miniserver() -> MockServer {
    let server = MockServer::start_async().await;
    let mut s = structure();
    s["controls"][TOUCH] = json!({
        "name": "Code Touch Eingang", "type": "NfcCodeTouch", "room": "r3",
        "states": { "nfcLearnResult": LEARN_RESULT }
    });
    server
        .mock_async(|when, then| {
            when.method(GET).path("/data/LoxApp3.json");
            then.status(200).json_body(s);
        })
        .await;
    let users = json!([
        { "name": "alice", "uuid": ALICE, "isAdmin": false, "userState": 0 },
        { "name": "bob", "uuid": BOB, "isAdmin": true, "userState": 0 },
    ]);
    server
        .mock_async(|when, then| {
            when.method(GET).path("/jdev/sps/getuserlist2");
            then.status(200)
                .json_body(ll("dev/sps/getuserlist2", users));
        })
        .await;
    let alice = json!({
        "name": "alice", "uuid": ALICE, "desc": "", "lastEdit": 562000000, "userState": 0,
        "isAdmin": false, "trustMember": "",
        "usergroups": [{ "name": "Family", "uuid": FAMILY, "trustMember": "" }],
        "nfcNumTags": 1, "nfcTags": [{ "name": "alice phone", "id": "01 02 03 04 05 06 07 08 EC" }],
        "numKeyCodes": 0, "keycodes": []
    });
    let bob = json!({
        "name": "bob", "uuid": BOB, "desc": "", "lastEdit": 562000100, "userState": 0,
        "isAdmin": true, "trustMember": "",
        "usergroups": [{ "name": "Full access", "uuid": FULL_ACCESS, "trustMember": "" }],
        "nfcNumTags": 0, "nfcTags": [], "numKeyCodes": 1, "keycodes": [{}]
    });
    for (uuid, user) in [(ALICE, alice), (BOB, bob)] {
        let path = format!("/jdev/sps/getuser/{}", uuid);
        let control = format!("dev/sps/getuser/{}", uuid);
        server
            .mock_async(|when, then| {
                when.method(GET).path(path);
                then.status(200).json_body(ll(&control, user));
            })
            .await;
    }
    let groups = json!([
        { "name": "Family", "description": "", "uuid": FAMILY, "type": 0, "userRights": 129 },
        { "name": "Full access", "description": "", "uuid": FULL_ACCESS, "type": 4, "userRights": -1 },
    ]);
    server
        .mock_async(|when, then| {
            when.method(GET).path("/jdev/sps/getgrouplist");
            then.status(200)
                .json_body(ll("dev/sps/getgrouplist", groups));
        })
        .await;
    // firmware 16 answers with a list in braces and no envelope
    let perms = format!(
        r#"{{[{{"name":"alice","uuid":"{}","type":"User"}}]}}"#,
        ALICE
    );
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/jdev/sps/getcontrolpermissions/{}", TOUCH));
            then.status(200).body(perms);
        })
        .await;
    let log = concat!(
        r#"{"ts":1790000000,"output":-1,"type":8}/"#,
        r#"{"ts":1790000004,"output":1,"type":3,"user":"alice","description":"alice phone"}/"#,
        r#"{"ts":1790000060,"output":1,"type":6,"user":"bob"}/"#,
    );
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/dev/fsget/log/{}.txt", TOUCH));
            then.status(200).body(log);
        })
        .await;
    server
}

/// The program file: alice's access right on the Code Touch, the groups.
fn access_config(dir: &std::path::Path) {
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<ControlList Version="1">
<C Type="Document" V="178" U="2e000000-0000-0000-ffff000000000001" Title="Test">
<C Type="UserCaption" U="2e000000-0000-0000-ffff000000000002" Title="Users">
<C Type="User" V="178" U="{ALICE}" Title="alice" NFCArr="{tag}" NFCNArr="alice phone" LastEdit="562000000">
<PH NUM="1"><PRM REF="{TOUCH}" TIM="{ALWAYS}"/></PH>
</C>
<C Type="User" V="178" U="{BOB}" Title="bob" CodeArr="x" LastEdit="562000100"/>
</C>
<C Type="UserGroupCaption" U="2e000000-0000-0000-ffff000000000003" Title="Groups">
<C Type="UserGroup" V="178" U="{FAMILY}" Title="Family" Rights="129" User="{ALICE}" UserGroups=""/>
<C Type="UserGroup" V="178" U="{FULL_ACCESS}" Title="Full access" Rights="-1" UgType="4" User="{BOB}" UserGroups=""/>
</C>
<C Type="SwitchingTimer" V="178" U="{ALWAYS}" Title="Always" FIX="1"/>
<C Type="NfcCodeTouch" V="178" U="{TOUCH}" Title="Code Touch Eingang"/>
</C>
</ControlList>
"#,
        tag = "ab".repeat(32)
    );
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("config.Loxone"), xml).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn user_tools_list_and_show_users_even_read_only() {
    let ms = access_miniserver().await;
    let opts = ServerOptions {
        read_only: true,
        ..Default::default()
    };
    let client = session(&ms, opts, Lifecycle::Modern).await;
    let names = tool_names(&client).await;
    for t in ["list_users", "get_user", "access_log", "access_check"] {
        assert!(names.contains(&t.to_string()), "missing {}", t);
    }
    let (out, err) = call(&client, "list_users", json!({})).await;
    assert!(!err, "{}", out);
    assert_eq!(out["count"], 2);
    assert_eq!(out["users"][1]["name"], "bob");
    assert_eq!(out["users"][1]["is_admin"], true);
    let (out, err) = call(&client, "get_user", json!({ "name": "ALI" })).await;
    assert!(!err, "{}", out);
    assert_eq!(out["uuid"], ALICE);
    assert_eq!(out["groups"][0]["name"], "Family");
    assert_eq!(out["nfc_tags"][0]["name"], "alice phone");
    let (out, err) = call(&client, "get_user", json!({ "name": "carol" })).await;
    assert!(err);
    assert_eq!(out["error"], "user_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn access_log_reads_the_code_touch_log() {
    let ms = access_miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Legacy).await;
    let (out, err) = call(
        &client,
        "access_log",
        json!({ "code_touch": "eingang", "limit": 2 }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["code_touch_uuid"], TOUCH);
    assert_eq!(
        (out["count"].as_u64(), out["total"].as_u64()),
        (Some(2), Some(3))
    );
    let e = &out["entries"];
    assert_eq!(e[0]["result"], "granted");
    assert_eq!(e[0]["method"], "NFC tag");
    assert_eq!(e[0]["description"], "alice phone");
    assert_eq!(e[1]["method"], "app");
    let (out, err) = call(&client, "access_log", json!({ "code_touch": "Licht" })).await;
    assert!(err);
    assert_eq!(out["error"], "control_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn access_check_explains_the_verdict() {
    let ms = access_miniserver().await;
    let dir = tempfile::tempdir().unwrap();
    access_config(dir.path());
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    let (out, err) = call(
        &client,
        "access_check",
        json!({ "user": "alice", "cached": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["config"], "cached");
    let c = &out["checks"][0];
    assert_eq!(c["code_touch"], "Code Touch Eingang");
    assert_eq!(c["verdict"], "granted");
    assert_eq!(c["rights"][0]["via"], "direct");
    assert_eq!(c["rights"][0]["schedule"], "Always");
    assert_eq!(c["assigned_live"], true);
    assert!(c["hints"][0].as_str().unwrap().contains("unlocked"));
    // only the full-access group: not verified
    let (out, err) = call(
        &client,
        "access_check",
        json!({ "user": "bob", "code_touch": TOUCH, "cached": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["checks"][0]["verdict"], "unknown-full-access");
    assert_eq!(out["checks"][0]["assigned_live"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn access_check_without_a_cached_config_says_how_to_get_one() {
    let ms = access_miniserver().await;
    let dir = tempfile::tempdir().unwrap();
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    let (out, err) = call(
        &client,
        "access_check",
        json!({ "user": "alice", "cached": true }),
    )
    .await;
    assert!(err);
    assert_eq!(out["error"], "config_unavailable");
    assert!(out["message"].as_str().unwrap().contains("cached=false"));
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_user_management_says_which_right_is_missing() {
    let ms = MockServer::start_async().await;
    ms.mock_async(|when, then| {
        when.method(GET).path("/jdev/sps/getuserlist2");
        then.status(200).json_body(json!({
            "LL": { "control": "dev/sps/getuserlist2", "value": "", "Code": "403" }
        }));
    })
    .await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let (out, err) = call(&client, "list_users", json!({})).await;
    assert!(err);
    assert_eq!(out["error"], "forbidden");
    assert!(
        out["message"]
            .as_str()
            .unwrap()
            .contains("right to manage users"),
        "{}",
        out
    );
}

// ── User management changes ──────────────────────────────────────────────────

const USER_TOOLS: [&str; 4] = [
    "learn_nfc_tag",
    "assign_nfc_tag",
    "remove_nfc_tag",
    "set_access_code",
];

#[tokio::test(flavor = "multi_thread")]
async fn user_changes_are_action_tools_hidden_read_only() {
    let ms = access_miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let names = tool_names(&client).await;
    for t in USER_TOOLS {
        assert!(names.contains(&t.to_string()), "missing {}", t);
    }
    let opts = ServerOptions {
        read_only: true,
        ..Default::default()
    };
    let client = session(&ms, opts, Lifecycle::Modern).await;
    let names = tool_names(&client).await;
    for t in USER_TOOLS {
        assert!(!names.contains(&t.to_string()), "{} with --read-only", t);
    }
    let tools = LoxMcp::new(ServerOptions::default()).tools();
    for t in USER_TOOLS {
        let tool = tools.iter().find(|x| x.name == t).unwrap();
        let v = serde_json::to_value(tool).unwrap();
        assert_eq!(v["annotations"]["destructiveHint"], true, "{}", t);
    }
}

/// Mock one user-management change; the path as it goes over the wire.
async fn change<'a>(ms: &'a MockServer, path: String, code: &str) -> httpmock::Mock<'a> {
    let body =
        json!({ "LL": { "control": path.trim_start_matches("/j"), "value": "", "Code": code } });
    ms.mock_async(|when, then| {
        when.method(GET).path(path);
        then.status(200).json_body(body);
    })
    .await
}

async fn user_session(
    ms: &MockServer,
    lifecycle: Lifecycle,
    answer: UserAnswer,
) -> (Client, TestClient) {
    let tc = TestClient::new(lifecycle, answer);
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(ms, None)),
        tc.clone(),
    )
    .await;
    (client, tc)
}

#[tokio::test(flavor = "multi_thread")]
async fn assign_nfc_tag_pairs_after_the_user_confirms() {
    let args = json!({ "user": "bob", "id": "aa bb cc dd ee ff 11", "name": "bob card" });
    let path = format!(
        "/jdev/sps/addusernfc/{}/AA%20BB%20CC%20DD%20EE%20FF%2011/bob%20card",
        BOB
    );
    for lifecycle in BOTH {
        let ms = access_miniserver().await;
        let m = change(&ms, path.clone(), "200").await;
        let (client, tc) = user_session(&ms, lifecycle, UserAnswer::Accept).await;
        let (out, err) = call(&client, "assign_nfc_tag", args.clone()).await;
        assert!(!err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["confirmed"], true);
        assert_eq!(out["tag"]["id"], "AA BB CC DD EE FF 11");
        assert!(
            out["note"]
                .as_str()
                .unwrap()
                .contains("Loxone Config saves")
        );
        m.assert_calls_async(1).await;
        let questions = tc.questions.lock().unwrap().clone();
        assert_eq!(questions.len(), 1);
        assert!(questions[0].contains("bob card"), "{}", questions[0]);
        assert!(
            questions[0].contains("loxli user nfc add bob"),
            "{}",
            questions[0]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn user_changes_without_a_yes_send_nothing() {
    let args = json!({ "user": "bob", "id": "AABBCCDD", "name": "bob card" });
    for (answer, error) in [
        (UserAnswer::Decline, "declined_by_user"),
        (UserAnswer::CannotAsk, "action_not_allowed"),
    ] {
        for lifecycle in BOTH {
            let ms = access_miniserver().await;
            let m = ms
                .mock_async(|when, then| {
                    when.method(GET).path_includes("usernfc");
                    then.status(200);
                })
                .await;
            let (client, _) = user_session(&ms, lifecycle, answer).await;
            let (out, err) = call(&client, "assign_nfc_tag", args.clone()).await;
            assert!(err, "{:?}: {}", lifecycle, out);
            assert_eq!(out["error"], error);
            let (out, err) = call(
                &client,
                "remove_nfc_tag",
                json!({ "user": "alice", "tag": "alice phone" }),
            )
            .await;
            assert!(err, "{:?}: {}", lifecycle, out);
            assert_eq!(out["error"], error);
            m.assert_calls_async(0).await;
        }
    }
    // dry run: the request, nothing sent, nobody asked
    let ms = access_miniserver().await;
    let (client, tc) = user_session(&ms, Lifecycle::Modern, UserAnswer::Accept).await;
    let mut dry = args.clone();
    dry["dry_run"] = json!(true);
    let (out, err) = call(&client, "assign_nfc_tag", dry).await;
    assert!(!err, "{}", out);
    assert_eq!(out["dry_run"], true);
    assert!(out["requests"][0].as_str().unwrap().contains("addusernfc"));
    assert!(tc.questions.lock().unwrap().is_empty());
    // a tag alice has already, in another spelling: refused before asking
    let (out, err) = call(
        &client,
        "assign_nfc_tag",
        json!({ "user": "alice", "id": "0102030405060708ec", "name": "again" }),
    )
    .await;
    assert!(err, "{}", out);
    assert!(
        out["message"].as_str().unwrap().contains("already"),
        "{}",
        out
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_nfc_tag_finds_the_tag_by_name() {
    let ms = access_miniserver().await;
    let path = format!(
        "/jdev/sps/removeusernfc/{}/01%2002%2003%2004%2005%2006%2007%2008%20EC",
        ALICE
    );
    let m = change(&ms, path, "200").await;
    let (client, _) = user_session(&ms, Lifecycle::Legacy, UserAnswer::Accept).await;
    let (out, err) = call(
        &client,
        "remove_nfc_tag",
        json!({ "user": "alice", "tag": "Alice Phone" }),
    )
    .await;
    assert!(!err, "{}", out);
    assert_eq!(out["tag"]["name"], "alice phone");
    m.assert_calls_async(1).await;
    let (out, err) = call(
        &client,
        "remove_nfc_tag",
        json!({ "user": "bob", "tag": "x" }),
    )
    .await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "tag_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_access_code_never_shows_the_code() {
    let code = "73519";
    let path = format!("/jdev/sps/updateuseraccesscode/{}/{}", BOB, code);
    for (answer, error) in [("200", None), ("201", None), ("409", Some("code_in_use"))] {
        let ms = access_miniserver().await;
        let m = change(&ms, path.clone(), answer).await;
        let (client, tc) = user_session(&ms, Lifecycle::Modern, UserAnswer::Accept).await;
        let (out, err) = call(
            &client,
            "set_access_code",
            json!({ "user": "bob", "code": code }),
        )
        .await;
        assert_eq!(err, error.is_some(), "{}: {}", answer, out);
        if let Some(e) = error {
            assert_eq!(out["error"], e);
        } else {
            // bob has a code: the new one replaces it
            assert!(!out["warnings"].as_array().unwrap().is_empty(), "{}", out);
        }
        assert!(
            !out.to_string().contains(code),
            "{}: the code leaks: {}",
            answer,
            out
        );
        let questions = tc.questions.lock().unwrap().clone();
        assert!(!questions[0].contains(code), "{}", questions[0]);
        m.assert_calls_async(1).await;
    }
    // dry run and a malformed code: nothing sent, nothing echoed
    let ms = access_miniserver().await;
    let m = ms
        .mock_async(|when, then| {
            when.method(GET).path_includes("updateuseraccesscode");
            then.status(200);
        })
        .await;
    let (client, _) = user_session(&ms, Lifecycle::Modern, UserAnswer::Accept).await;
    let (out, err) = call(
        &client,
        "set_access_code",
        json!({ "user": "bob", "code": code, "dry_run": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert!(
        out["requests"][0].as_str().unwrap().ends_with("/****"),
        "{}",
        out
    );
    assert!(!out.to_string().contains(code));
    let (out, err) = call(
        &client,
        "set_access_code",
        json!({ "user": "bob", "code": "12a45" }),
    )
    .await;
    assert!(err);
    assert_eq!(out["error"], "invalid_arguments");
    assert!(!out.to_string().contains("12a45"), "{}", out);
    m.assert_calls_async(0).await;
}

/// A server whose NFC learn sessions run on `io`; counts the sessions.
fn learn_server(
    ms: &MockServer,
    io: &crate::nfc_learn::tests::FakeIo,
) -> (LoxMcp, Arc<AtomicUsize>) {
    let io = io.clone();
    let opened = Arc::new(AtomicUsize::new(0));
    let count = opened.clone();
    let connector: super::server::LearnConnector = Arc::new(move |_cfg| {
        count.fetch_add(1, Ordering::SeqCst);
        let io = io.clone();
        Box::pin(async move { Ok(Box::new(io) as Box<dyn crate::nfc_learn::LearnIo>) })
    });
    let server =
        LoxMcp::with_config(ServerOptions::default(), config(ms, None)).with_learn_io(connector);
    (server, opened)
}

#[tokio::test(flavor = "multi_thread")]
async fn learn_nfc_tag_reads_a_tag_and_ends_learn_mode() {
    use crate::nfc_learn::tests::{FakeIo, reply, text_state};
    let known = format!(
        r#"{{"id":"01 02 03 04 05 06 07 08 EC","name":"alice phone","userUuid":"{}","deviceUuid":0}}"#,
        ALICE
    );
    for lifecycle in BOTH {
        let ms = access_miniserver().await;
        let io = FakeIo::new(
            vec![text_state(
                LEARN_RESULT,
                r#"{"id":"0A 0B 0C 0D","name":0,"userUuid":0}"#,
            )],
            vec![
                reply(&format!("jdev/sps/io/{}/nfc/startlearn", TOUCH), "200"),
                text_state(LEARN_RESULT, &known),
            ],
        );
        let (server, opened) = learn_server(&ms, &io);
        let tc = TestClient::new(lifecycle, UserAnswer::Accept);
        let client = connect(server, tc.clone()).await;
        let (out, err) = call(&client, "learn_nfc_tag", json!({ "code_touch": "eingang" })).await;
        assert!(!err, "{:?}: {}", lifecycle, out);
        assert_eq!(out["id"], "01 02 03 04 05 06 07 08 EC");
        assert_eq!(out["known"], true);
        assert_eq!(out["user"], "alice");
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        let sent = io.sent.lock().unwrap().clone();
        assert_eq!(
            sent,
            vec![
                format!("jdev/sps/io/{}/nfc/startlearn", TOUCH),
                format!("jdev/sps/io/{}/nfc/stoplearn", TOUCH),
            ]
        );
        let questions = tc.questions.lock().unwrap().clone();
        assert!(
            questions[0].contains("hold the NFC tag"),
            "{}",
            questions[0]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn learn_nfc_tag_starts_nothing_without_a_yes() {
    let ms = access_miniserver().await;
    let io = crate::nfc_learn::tests::FakeIo::new(vec![], vec![]);
    for answer in [UserAnswer::Decline, UserAnswer::CannotAsk] {
        let (server, opened) = learn_server(&ms, &io);
        let client = connect(server, TestClient::new(Lifecycle::Modern, answer)).await;
        let (out, err) = call(&client, "learn_nfc_tag", json!({ "code_touch": "eingang" })).await;
        assert!(err, "{}", out);
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }
    let (server, opened) = learn_server(&ms, &io);
    let client = connect(
        server,
        TestClient::new(Lifecycle::Modern, UserAnswer::Accept),
    )
    .await;
    let (out, err) = call(
        &client,
        "learn_nfc_tag",
        json!({ "code_touch": "eingang", "dry_run": true }),
    )
    .await;
    assert!(!err, "{}", out);
    assert!(
        out["would_send"][0]
            .as_str()
            .unwrap()
            .ends_with("nfc/startlearn"),
        "{}",
        out
    );
    let (out, err) = call(
        &client,
        "learn_nfc_tag",
        json!({ "code_touch": "eingang", "timeout_secs": 0 }),
    )
    .await;
    assert!(err);
    assert_eq!(out["error"], "invalid_arguments");
    assert_eq!(opened.load(Ordering::SeqCst), 0);
    assert!(io.sent.lock().unwrap().is_empty());
}

// ── Config-as-code tools ──────────────────────────────────────────────────────

/// A stand-in for the loxli binary: prints its arguments and working directory
/// as JSON, a note on stderr, and exits 1 for `lint`.
#[cfg(unix)]
fn fake_lox(dir: &std::path::Path) -> super::config_tools::Runner {
    use std::os::unix::fs::PermissionsExt;
    let exe = dir.join("fake-lox");
    std::fs::write(
        &exe,
        "#!/bin/sh\nprintf '{\"args\":\"%s\",\"pwd\":\"%s\"}' \"$*\" \"$PWD\"\necho note >&2\n\
         case \" $* \" in *\" lint \"*) exit 1;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    super::config_tools::Runner::with_exe(exe)
}

/// A project directory: lox.toml, a lock, and the base it names.
fn logic_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lox.toml"),
        "base = \"base.Loxone\"\nmodule = \"pages\"\nlock = \"p.lock.json\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("p.lock.json"), "{}\n").unwrap();
    std::fs::write(dir.path().join("base.Loxone"), "").unwrap();
    dir
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn logic_tools_run_the_cli_in_the_project() {
    let ms = miniserver().await;
    let bin = tempfile::tempdir().unwrap();
    let project = logic_project();
    let root = project.path().canonicalize().unwrap();
    let p = root.display().to_string();
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, None))
            .with_runner(fake_lox(bin.path())),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;

    let (out, err) = call(&client, "logic_check", json!({ "project": p })).await;
    assert!(!err, "{}", out);
    assert_eq!(out["json"]["args"], "logic check --json");
    assert_eq!(out["json"]["pwd"], p);
    assert_eq!(out["ok"], true);
    assert_eq!(out["messages"], "note\n");
    assert_eq!(out["cli"], "loxli logic check --json");

    // Findings are a result, not a tool error.
    let (out, err) = call(&client, "logic_lint", json!({ "project": p })).await;
    assert!(!err, "{}", out);
    assert_eq!(
        (out["ok"].clone(), out["exit_code"].clone()),
        (json!(false), json!(1))
    );

    // Drift checks the project's base by default.
    let (out, _) = call(&client, "logic_drift", json!({ "project": p })).await;
    let args = out["json"]["args"].as_str().unwrap();
    assert!(
        args.starts_with("logic drift ") && args.ends_with("base.Loxone"),
        "{args}"
    );

    let (out, _) = call(&client, "logic_types", json!({ "search": "hysteresis" })).await;
    assert_eq!(
        out["json"]["args"],
        "logic types --search hysteresis --json"
    );

    let (out, _) = call(
        &client,
        "logic_diff",
        json!({ "project": p, "old": "a.Loxone", "new": "b.Loxone" }),
    )
    .await;
    assert_eq!(
        out["json"]["args"],
        "logic diff --exit-code --json a.Loxone b.Loxone"
    );

    // The push stops after staging: no --force, and --dry-run to make sure.
    let (out, _) = call(&client, "config_push_dry_run", json!({ "project": p })).await;
    let args = out["json"]["args"].as_str().unwrap();
    assert_eq!(args, "-o json --dry-run config push .");
    assert!(!args.contains("--force"));

    let (out, _) = call(&client, "config_sync", json!({ "project": p })).await;
    assert_eq!(out["json"]["args"], "-o json config sync .");

    let (out, _) = call(&client, "logic_coverage", json!({ "project": p })).await;
    assert_eq!(out["json"]["args"], "logic coverage --json");
    let (out, _) = call(
        &client,
        "logic_test",
        json!({ "project": p, "filter": "x" }),
    )
    .await;
    let args = out["json"]["args"].as_str().unwrap();
    assert!(
        args.starts_with("logic test ") && args.contains("x"),
        "{args}"
    );
    let (out, err) = call(
        &client,
        "logic_decompile",
        json!({ "project": p, "config": "a.Loxone" }),
    )
    .await;
    assert!(!err, "{}", out);
    let args = out["json"]["args"].as_str().unwrap();
    assert!(
        args.starts_with("logic decompile ") && args.contains("a.Loxone"),
        "{args}"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn logic_compile_writes_only_to_a_scratch_directory() {
    let ms = miniserver().await;
    let bin = tempfile::tempdir().unwrap();
    let project = logic_project();
    let p = project.path().display().to_string();
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, None))
            .with_runner(fake_lox(bin.path())),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    let (out, err) = call(&client, "logic_compile", json!({ "project": p })).await;
    assert!(!err, "{}", out);
    let args = out["compile"]["json"]["args"].as_str().unwrap();
    let words: Vec<&str> = args.split(' ').collect();
    assert_eq!(&words[..3], ["logic", "compile", "."]);
    let flag = |f: &str| words[words.iter().position(|w| *w == f).unwrap() + 1];
    let (out_file, lock) = (flag("--out"), flag("--lock"));
    assert!(!out_file.starts_with(&p) && !lock.starts_with(&p), "{args}");
    assert_eq!(
        std::fs::read_to_string(lock).unwrap(),
        "{}\n",
        "a copy of the lock"
    );
    // The fake wrote no config: nothing to diff.
    assert!(
        out.get("out").is_none() && out.get("changes").is_none(),
        "{}",
        out
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn logic_tools_need_a_project() {
    let ms = miniserver().await;
    let empty = tempfile::tempdir().unwrap();
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let p = empty.path().display().to_string();
    let (out, err) = call(&client, "logic_drift", json!({ "project": p })).await;
    assert!(err);
    assert_eq!(out["error"], "invalid_arguments");
    assert!(
        out["message"].as_str().unwrap().contains("No lox.toml"),
        "{}",
        out
    );
    let (out, err) = call(
        &client,
        "logic_check",
        json!({ "project": "/nonexistent/x" }),
    )
    .await;
    assert!(err);
    assert_eq!(out["error"], "invalid_arguments");
}

#[tokio::test(flavor = "multi_thread")]
async fn hw_status_compares_the_bus_with_the_program() {
    let ms = miniserver().await;
    ms.mock_async(|when, then| {
        when.method(GET).path("/data/status");
        then.status(200).body(
            "<Status><Miniserver Name=\"MS\" MAC=\"504F94000001\" Offline=\"false\">\
             <TreeBranch Name=\"Tree\" Serial=\"B0000001\">\
             <TreeDevice Name=\"Touch\" Serial=\"B0000002\" Online=\"false\"/>\
             <TreeDevice Name=\"Extra\" Serial=\"B0000009\" Online=\"true\"/>\
             </TreeBranch></Miniserver></Status>",
        );
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(
        cache.join("config.Loxone"),
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<ControlList Version=\"1\">\r\n\
         <C Type=\"Document\" V=\"175\" U=\"00000001-0000-0000-ffff000000000001\" Title=\"T\">\r\n\
         <C Type=\"LoxLIVE\" V=\"175\" U=\"00000002-0000-0000-ffff000000000001\" Title=\"MS\" Serial=\"504F94000001\">\r\n\
         <C Type=\"LoxTree\" V=\"175\" U=\"00000003-0000-0000-ffff000000000001\" Title=\"Tree\" Serial=\"B0000001\">\r\n\
         <C Type=\"TreeDevice\" V=\"175\" U=\"00000004-0000-0000-ffff000000000001\" Title=\"Touch\" Serial=\"B0000002\"/>\r\n\
         </C>\r\n</C>\r\n</C>\r\n</ControlList>\r\n",
    )
    .unwrap();
    let client = connect(
        LoxMcp::with_config(ServerOptions::default(), config(&ms, Some(dir.path()))),
        TestClient::new(Lifecycle::Modern, UserAnswer::CannotAsk),
    )
    .await;
    let (out, err) = call(&client, "hw_status", json!({ "problems": true })).await;
    assert!(!err, "{}", out);
    assert_eq!(out["config"], "cached");
    let statuses: Vec<&str> = out["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["not-in-program", "offline"]);
    assert_eq!(out["counts"]["ok"], 2);
}

// ── Profiles ──────────────────────────────────────────────────────────────────

/// Server options with the profile `name`, resolved against `defined` (YAML
/// of the config's `mcp_profiles`).
fn with_profile(name: &str, defined: &str, allow_raw: bool) -> ServerOptions {
    let defined = serde_yaml::from_str(defined).unwrap_or_default();
    ServerOptions {
        allow_raw,
        profile: Some(Arc::new(Profile::resolve(name, &defined).unwrap())),
        ..Default::default()
    }
}

fn names(list: &Value) -> Vec<String> {
    list["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn every_tool_has_a_profile_category() {
    let opts = ServerOptions {
        allow_raw: true,
        ..Default::default()
    };
    let mut tools: Vec<String> = LoxMcp::new(opts)
        .tools()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    tools.sort();
    let mut categorized: Vec<String> = profile::TOOL_CATEGORIES
        .iter()
        .map(|(t, _)| t.to_string())
        .collect();
    categorized.sort();
    assert_eq!(tools, categorized);
}

#[test]
fn builtin_profile_removes_access_tools_from_the_list() {
    let all: Vec<String> = LoxMcp::new(ServerOptions {
        allow_raw: true,
        ..Default::default()
    })
    .tools()
    .into_iter()
    .map(|t| t.name.to_string())
    .collect();
    let opts = with_profile(profile::NO_ACCESS_CONTROL, "", true);
    let kept: Vec<String> = LoxMcp::new(opts)
        .tools()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    for t in [
        "door",
        "gate",
        "alarm",
        "learn_nfc_tag",
        "assign_nfc_tag",
        "remove_nfc_tag",
        "set_access_code",
        "list_users",
        "get_user",
        "access_log",
        "access_check",
    ] {
        assert!(all.contains(&t.to_string()), "{} exists", t);
        assert!(!kept.contains(&t.to_string()), "{} is hidden", t);
    }
    for t in [
        "switch",
        "light",
        "blind",
        "list_controls",
        "run_scene",
        "send_command",
    ] {
        assert!(kept.contains(&t.to_string()), "{} stays", t);
    }
    // --read-only still applies on top of a profile
    let read_only = ServerOptions {
        read_only: true,
        ..with_profile(profile::NO_ACCESS_CONTROL, "", false)
    };
    assert!(
        !LoxMcp::new(read_only)
            .tools()
            .iter()
            .any(|t| t.name == "switch")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn builtin_profile_hides_tools_and_controls_over_the_protocol() {
    for lifecycle in BOTH {
        let ms = miniserver().await;
        let opts = with_profile(profile::NO_ACCESS_CONTROL, "", false);
        let client = session(&ms, opts, lifecycle).await;
        let tools = tool_names(&client).await;
        assert!(!tools.contains(&"door".to_string()), "{:?}", lifecycle);
        let result = client
            .call_tool(
                CallToolRequestParams::new("door").with_arguments(
                    json!({ "name": "Haustür", "action": "open" })
                        .as_object()
                        .cloned()
                        .unwrap(),
                ),
            )
            .await;
        assert!(
            result.is_err() || result.unwrap().is_error == Some(true),
            "a hidden tool cannot be called"
        );

        let (out, err) = call(&client, "list_controls", json!({})).await;
        assert!(!err, "{}", out);
        let listed = names(&out);
        assert!(listed.contains(&"Licht Wohnzimmer".to_string()));
        for hidden in ["Haustür", "Alarmanlage", "Tür öffnen"] {
            assert!(!listed.contains(&hidden.to_string()), "{} listed", hidden);
        }
        let (out, _) = call(&client, "list_controls", json!({ "type": "DoorLock" })).await;
        assert_eq!(out["count"], 0);
        let (out, _) = call(&client, "list_rooms", json!({})).await;
        let wohnzimmer = out["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "Wohnzimmer")
            .unwrap()
            .clone();
        assert_eq!(wohnzimmer["controls"], 2, "light and blind: {}", out);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn denied_controls_are_refused_through_generic_tools() {
    let ms = miniserver().await;
    let sent = any_command(&ms).await;
    let dir = tempfile::tempdir().unwrap();
    write_scene(
        dir.path(),
        "heimkommen",
        "steps:\n  - control: Licht Küche\n    cmd: \"on\"\n  - control: Tür öffnen\n    cmd: pulse\n",
    );
    write_scene(
        dir.path(),
        "per-uuid",
        &format!("steps:\n  - control: {}\n    cmd: open\n", DOOR),
    );
    write_scene(
        dir.path(),
        "abend",
        "steps:\n  - control: Licht Küche\n    cmd: \"on\"\n",
    );
    let cfg = Config {
        aliases: [("haustuer".to_string(), DOOR.to_string())].into(),
        ..config(&ms, Some(dir.path()))
    };
    let opts = with_profile(profile::NO_ACCESS_CONTROL, "", true);
    let client = connect(
        LoxMcp::with_config(opts, cfg),
        TestClient::new(Lifecycle::Modern, UserAnswer::Accept),
    )
    .await;

    let refused = [
        ("send_command", json!({ "name": DOOR, "command": "open" })),
        (
            "send_command",
            json!({ "name": "haustuer", "command": "open" }),
        ),
        (
            "send_command",
            json!({ "name": "Haustür", "command": "open" }),
        ),
        (
            "send_command",
            json!({ "name": "Alarmanlage", "command": "off" }),
        ),
        (
            "send_command",
            json!({ "name": format!("{}/masterValue", DOOR), "command": "on" }),
        ),
        ("switch", json!({ "name": "Tür öffnen", "state": "pulse" })),
        (
            "switch",
            json!({ "name": "Tür öffnen", "state": "pulse", "dry_run": true }),
        ),
        ("switch", json!({ "name": OPENER, "state": "on" })),
        ("get_control", json!({ "name": "Haustür" })),
        ("run_scene", json!({ "scene": "heimkommen" })),
        ("run_scene", json!({ "scene": "per-uuid" })),
    ];
    for (tool, args) in refused {
        let (out, err) = call(&client, tool, args.clone()).await;
        assert!(err, "{} {}: {}", tool, args, out);
        assert_eq!(
            out["error"], "denied_by_profile",
            "{} {}: {}",
            tool, args, out
        );
    }
    sent.assert_calls_async(0).await;

    let (out, err) = call(&client, "list_scenes", json!({})).await;
    assert!(!err, "{}", out);
    let scenes: Vec<&str> = out["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["scene"].as_str().unwrap())
        .collect();
    assert_eq!(
        scenes,
        ["abend"],
        "scenes that touch a denied control are hidden"
    );

    // allowed controls still work through the same tools
    let (out, err) = call(
        &client,
        "send_command",
        json!({ "name": "Licht Küche", "command": "on" }),
    )
    .await;
    assert!(!err, "{}", out);
    let (out, err) = call(&client, "run_scene", json!({ "scene": "abend" })).await;
    assert!(!err, "{}", out);
    sent.assert_calls_async(2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn custom_profile_denies_by_room_name_and_type() {
    let ms = miniserver().await;
    let sent = any_command(&ms).await;
    let defined = r#"
family:
  tools:
    deny: [config]
  controls:
    deny_rooms: [küche]
    deny: ["Beschattung [Wohnzimmer]"]
    deny_types: [IRoomControllerV2]
"#;
    let client = session(
        &ms,
        with_profile("family", defined, false),
        Lifecycle::Modern,
    )
    .await;
    let tools = tool_names(&client).await;
    assert!(!tools.contains(&"get_wiring".to_string()));
    assert!(
        tools.contains(&"door".to_string()),
        "access tools stay: {:?}",
        tools
    );

    let (out, _) = call(&client, "list_controls", json!({})).await;
    let listed = names(&out);
    for hidden in [
        "Licht Küche",
        "Spots Küche",
        "Temperatur",
        "Beschattung Süd",
        "Zentral",
    ] {
        assert!(!listed.contains(&hidden.to_string()), "{} listed", hidden);
    }
    assert!(listed.contains(&"Jalousie Zentral".to_string()));
    let (out, _) = call(&client, "list_rooms", json!({})).await;
    assert!(
        !out["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "Küche"),
        "{}",
        out
    );
    let (out, _) = call(&client, "list_sensors", json!({ "room": "Küche" })).await;
    assert_eq!(out["count"], 0, "{}", out);

    for (tool, args) in [
        ("switch", json!({ "name": "Licht Küche", "state": "on" })),
        (
            "blind",
            json!({ "name": "Beschattung", "room": "Wohnzimmer", "action": "down" }),
        ),
        (
            "thermostat",
            json!({ "name": "Zentral", "action": "temp", "value": 22 }),
        ),
    ] {
        let (out, err) = call(&client, tool, args.clone()).await;
        assert!(err, "{} {}: {}", tool, args, out);
        assert_eq!(out["error"], "denied_by_profile", "{}", out);
    }
    // "Zentral" names the denied thermostat: it must not fall through to
    // "Jalousie Zentral", the one allowed control left that contains it
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Zentral", "action": "down" }),
    )
    .await;
    assert!(err, "{}", out);
    assert_eq!(out["error"], "denied_by_profile", "{}", out);
    sent.assert_calls_async(0).await;
    let (out, err) = call(
        &client,
        "blind",
        json!({ "name": "Jalousie Zentral", "action": "down" }),
    )
    .await;
    assert!(!err, "{}", out);
    sent.assert_calls_async(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn confirm_list_still_asks_inside_a_profile() {
    let pulse = json!({ "name": "Pool Abdeckung Auf", "state": "pulse" });
    for (answer, expect_sent) in [(UserAnswer::CannotAsk, 0), (UserAnswer::Accept, 1)] {
        let ms = miniserver().await;
        let m = any_command(&ms).await;
        let tc = TestClient::new(Lifecycle::Legacy, answer);
        let opts = with_profile(profile::NO_ACCESS_CONTROL, "", false);
        let client = confirm_list_session(&ms, opts, tc.clone()).await;
        let (out, err) = call(&client, "switch", pulse.clone()).await;
        if expect_sent == 0 {
            assert!(err, "{}", out);
            assert_eq!(out["error"], "action_not_allowed");
        } else {
            assert!(!err, "{}", out);
            assert_eq!(out["confirmed"], true);
            assert_eq!(tc.questions.lock().unwrap().len(), 1);
        }
        m.assert_calls_async(expect_sent).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_profile_nothing_is_hidden() {
    let ms = miniserver().await;
    let client = session(&ms, ServerOptions::default(), Lifecycle::Modern).await;
    let tools = tool_names(&client).await;
    for t in [
        "door",
        "gate",
        "alarm",
        "learn_nfc_tag",
        "list_users",
        "get_wiring",
    ] {
        assert!(tools.contains(&t.to_string()), "{}", t);
    }
    let (out, _) = call(&client, "list_controls", json!({})).await;
    assert_eq!(
        out["count"],
        structure()["controls"].as_object().unwrap().len()
    );
    let info = client.peer_info().unwrap();
    let text = info.instructions.as_deref().unwrap_or("");
    assert!(
        text.contains("learn_nfc_tag") && !text.contains("profile"),
        "{}",
        text
    );
}
