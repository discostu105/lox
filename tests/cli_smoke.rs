use assert_cmd::Command;
use predicates::prelude::*;

fn lox() -> Command {
    Command::cargo_bin("loxli").unwrap()
}

// ── Top-level --help and --version ─────────────────────────────────────────

#[test]
fn help_exits_0() {
    lox().arg("--help").assert().success();
}

#[test]
fn version_exits_0() {
    lox().arg("--version").assert().success();
}

// ── Every subcommand --help exits 0 ────────────────────────────────────────
// This catches clap definition bugs (duplicate short flags, missing values,
// conflicting attributes) at the integration-test level.

macro_rules! subcmd_help {
    ($name:ident, $($arg:expr_2021),+) => {
        #[test]
        fn $name() {
            lox()$(.arg($arg))+ .arg("--help").assert().success();
        }
    };
}

// Control commands
subcmd_help!(help_on, "on");
subcmd_help!(help_off, "off");
subcmd_help!(help_blind, "blind");

#[test]
fn blind_help_says_what_each_action_sends() {
    lox()
        .args(["blind", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("full-up"))
        .stdout(predicate::str::contains("FullUp"))
        .stdout(predicate::str::contains("FullDown"))
        .stdout(predicate::str::contains("manualPosition/<n>"));
}
subcmd_help!(help_gate, "gate");
subcmd_help!(help_thermostat, "thermostat");
subcmd_help!(help_alarm, "alarm");
subcmd_help!(help_door, "door");
subcmd_help!(help_intercom, "intercom");
subcmd_help!(help_charger, "charger");
subcmd_help!(help_music, "music");
subcmd_help!(help_lock, "lock");
subcmd_help!(help_unlock, "unlock");
subcmd_help!(help_run, "run");
subcmd_help!(help_send, "send");

// Input subcommands
subcmd_help!(help_input, "input");
subcmd_help!(help_input_set, "input", "set");
subcmd_help!(help_input_pulse, "input", "pulse");

// Light subcommands
subcmd_help!(help_light, "light");
subcmd_help!(help_light_mood, "light", "mood");
subcmd_help!(help_light_moods, "light", "moods");
subcmd_help!(help_light_dim, "light", "dim");
subcmd_help!(help_light_color, "light", "color");

// Inspect commands
subcmd_help!(help_ls, "ls");
subcmd_help!(help_get, "get");
subcmd_help!(help_info, "info");
subcmd_help!(help_watch, "watch");
subcmd_help!(help_stream, "stream");
subcmd_help!(help_if_cmd, "if");
subcmd_help!(help_rooms, "rooms");
subcmd_help!(help_categories, "categories");
subcmd_help!(help_globals, "globals");
subcmd_help!(help_modes, "modes");
subcmd_help!(help_sensors, "sensors");
subcmd_help!(help_energy, "energy");
subcmd_help!(help_weather, "weather");
subcmd_help!(help_stats, "stats");
subcmd_help!(help_history, "history");

// Autopilot subcommands
subcmd_help!(help_autopilot, "autopilot");
subcmd_help!(help_autopilot_ls, "autopilot", "ls");
subcmd_help!(help_autopilot_state, "autopilot", "state");
subcmd_help!(help_autopilot_changed, "autopilot", "changed");

// System commands
subcmd_help!(help_status, "status");
subcmd_help!(help_log, "log");
subcmd_help!(help_time, "time");
subcmd_help!(help_discover, "discover");
subcmd_help!(help_extensions, "extensions");
subcmd_help!(help_update, "update");
subcmd_help!(help_update_check, "update", "check");
subcmd_help!(help_update_install, "update", "install");
subcmd_help!(help_reboot, "reboot");

// Files subcommands
subcmd_help!(help_files, "files");
subcmd_help!(help_files_ls, "files", "ls");
subcmd_help!(help_files_get, "files", "get");

// Otel subcommands
subcmd_help!(help_otel, "otel");
subcmd_help!(help_otel_serve, "otel", "serve");
subcmd_help!(help_otel_push, "otel", "push");

// Configuration commands
subcmd_help!(help_setup, "setup");
subcmd_help!(help_setup_set, "setup", "set");
subcmd_help!(help_setup_show, "setup", "show");
subcmd_help!(help_alias, "alias");
subcmd_help!(help_alias_add, "alias", "add");
subcmd_help!(help_alias_remove, "alias", "remove");
subcmd_help!(help_alias_ls, "alias", "ls");
subcmd_help!(help_scene, "scene");
subcmd_help!(help_scene_ls, "scene", "ls");
subcmd_help!(help_scene_show, "scene", "show");
subcmd_help!(help_scene_new, "scene", "new");
subcmd_help!(help_cache, "cache");
subcmd_help!(help_cache_info, "cache", "info");
subcmd_help!(help_cache_clear, "cache", "clear");
subcmd_help!(help_cache_refresh, "cache", "refresh");
subcmd_help!(help_cache_check, "cache", "check");
subcmd_help!(help_token, "token");
subcmd_help!(help_token_fetch, "token", "fetch");
subcmd_help!(help_token_info, "token", "info");
subcmd_help!(help_token_clear, "token", "clear");
subcmd_help!(help_token_check, "token", "check");
subcmd_help!(help_token_refresh, "token", "refresh");
subcmd_help!(help_token_revoke, "token", "revoke");
subcmd_help!(help_config, "config");
subcmd_help!(help_config_download, "config", "download");
subcmd_help!(help_config_ls, "config", "ls");
subcmd_help!(help_config_extract, "config", "extract");
subcmd_help!(help_config_compress, "config", "compress");
subcmd_help!(help_config_push, "config", "push");
subcmd_help!(help_config_upload, "config", "upload");
subcmd_help!(help_config_users, "config", "users");
subcmd_help!(help_config_devices, "config", "devices");
subcmd_help!(help_config_diff, "config", "diff");
subcmd_help!(help_ctx, "ctx");
subcmd_help!(help_ctx_add, "ctx", "add");
subcmd_help!(help_ctx_use, "ctx", "use");
subcmd_help!(help_ctx_list, "ctx", "list");
subcmd_help!(help_ctx_current, "ctx", "current");
subcmd_help!(help_ctx_remove, "ctx", "remove");
subcmd_help!(help_ctx_rename, "ctx", "rename");
subcmd_help!(help_ctx_init, "ctx", "init");
subcmd_help!(help_ctx_migrate, "ctx", "migrate");
subcmd_help!(help_completions, "completions");
subcmd_help!(help_mcp, "mcp");
subcmd_help!(help_mcp_serve, "mcp", "serve");
subcmd_help!(help_mcp_config, "mcp", "config");
subcmd_help!(help_mcp_tools, "mcp", "tools");

// ── Global flags accepted with subcommands ─────────────────────────────────

#[test]
fn global_json_flag_accepted() {
    lox()
        .args(["--output", "json", "--help"])
        .assert()
        .success();
}

#[test]
fn global_quiet_flag_accepted() {
    lox().args(["-q", "--help"]).assert().success();
}

#[test]
fn global_no_header_flag_accepted() {
    lox().args(["--no-header", "--help"]).assert().success();
}

#[test]
fn help_mentions_loxone() {
    lox()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Loxone"));
}

// ── MCP server over stdio ──────────────────────────────────────────────────

#[test]
fn mcp_serve_handshake_and_tools_list() {
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        "\n",
    );
    let out = lox()
        .args(["mcp", "serve", "--read-only"])
        // no Miniserver needed: listing tools never loads the config
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .write_stdin(input)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let lines: Vec<serde_json::Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("stdout carries JSON-RPC only"))
        .collect();
    assert_eq!(
        lines.len(),
        2,
        "one reply per request, none for notifications"
    );
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-06-18");
    let tools = lines[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "list_controls"));
    assert!(!tools.iter().any(|t| t["name"] == "switch"), "read-only");
}

#[test]
fn mcp_serve_speaks_2026_07_28_discover_lifecycle() {
    let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"smoke","version":"0"}}"#;
    let input = format!(
        "{}\n{}\n",
        format_args!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{{{}}}}}"#,
            meta
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{{{}}}}}"#,
            meta
        ),
    );
    let out = lox()
        .args(["mcp", "serve"])
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .write_stdin(input)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let replies: Vec<serde_json::Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("stdout carries JSON-RPC only"))
        .collect();
    let by_id = |id: i64| replies.iter().find(|r| r["id"] == id).expect("reply");
    let discover = &by_id(1)["result"];
    assert!(
        discover["supportedVersions"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("2026-07-28"))
    );
    let list = &by_id(2)["result"];
    assert_eq!(list["resultType"], "complete");
    assert!(list["ttlMs"].as_u64().is_some(), "SEP-2549 cache hint");
    assert!(
        list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "door")
    );
}

#[test]
fn mcp_tool_call_without_config_reports_error() {
    // 2026-07-28 is stateless: a tools/call carrying its own _meta needs no handshake
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_rooms","arguments":{},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"smoke","version":"0"}}}}"#,
        "\n",
    );
    lox()
        .args(["mcp", "serve"])
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .write_stdin(input)
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""isError":true"#))
        .stdout(predicate::str::contains("config_not_found"));
}

#[test]
fn mcp_logic_tools_run_the_real_cli() {
    // The example project: check passes, and a compile writes nothing into
    // the project.
    let project = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/crates/loxone-config/examples/project"
    );
    // Built with serde_json: a Windows path has backslashes to escape.
    let call = |id: u32, tool: &str| {
        serde_json::json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": { "project": project },
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                    "io.modelcontextprotocol/clientInfo": { "name": "smoke", "version": "0" }
                }
            }
        })
        .to_string()
    };
    let input = format!("{}\n{}\n", call(1, "logic_check"), call(2, "logic_compile"));
    let before = std::fs::read(format!("{project}/pool.lock.json")).unwrap();
    let out = lox()
        .args(["mcp", "serve", "--read-only"])
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .write_stdin(input)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let replies: Vec<serde_json::Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("stdout carries JSON-RPC only"))
        .collect();
    let result = |id: u32| {
        replies.iter().find(|r| r["id"] == id).expect("reply")["result"]["structuredContent"]
            .clone()
    };
    let check = result(1);
    assert_eq!(check["ok"], true, "{check}");
    assert!(check["json"].is_object(), "{check}");
    let compile = result(2);
    assert_eq!(compile["compile"]["ok"], true, "{compile}");
    let out_file = compile["out"].as_str().unwrap();
    assert!(!out_file.starts_with(project));
    assert!(std::path::Path::new(out_file).exists());
    assert!(compile["changes"]["json"].is_object(), "{compile}");
    assert_eq!(
        std::fs::read(format!("{project}/pool.lock.json")).unwrap(),
        before,
        "the project's lock stays as it is"
    );
}

#[test]
fn mcp_read_only_conflicts_with_allow_risky() {
    lox()
        .args(["mcp", "serve", "--read-only", "--allow-risky"])
        .assert()
        .failure();
}

#[test]
fn mcp_config_prints_json_snippet() {
    let out = lox()
        .args([
            "--ctx",
            "home",
            "-o",
            "json",
            "mcp",
            "config",
            "--allow-risky",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let args = v["mcpServers"]["loxone"]["args"].as_array().unwrap();
    assert_eq!(
        args,
        &vec![
            serde_json::json!("--ctx"),
            serde_json::json!("home"),
            serde_json::json!("mcp"),
            serde_json::json!("serve"),
            serde_json::json!("--allow-risky"),
        ]
    );
}

// ── Closed stdout (#116) ────────────────────────────────────────────────────

/// `loxli … | head -1`: when the reader goes away, loxli stops quietly instead of
/// panicking with "failed printing to stdout: Broken pipe".
#[cfg(unix)]
#[test]
fn closed_stdout_exits_quietly() {
    use std::process::Stdio;
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("loxli"))
        .args(["completions", "bash"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Close the read end before loxli writes its ~160 KB, more than a pipe holds.
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{:?}: {stderr}", out.status);
    assert!(!stderr.contains("panicked"), "{stderr}");
}

// ── config compress ────────────────────────────────────────────────────────

/// `loxli config compress` works offline: writes a LoxCC next to the input
/// (magic, payload size, XML length, CRC-32) and reports it in JSON.
#[test]
fn config_compress_writes_loxcc() {
    let dir = tempfile::tempdir().unwrap();
    let xml = "<C Type=\"Memory\" Title=\"Küche\"/>\n".repeat(2000);
    let input = dir.path().join("house.Loxone");
    std::fs::write(&input, &xml).unwrap();

    let out = lox()
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .args(["-o", "json", "config", "compress"])
        .arg(&input)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let output = dir.path().join("house.LoxCC");
    assert_eq!(report["output"], output.display().to_string());
    assert_eq!(report["xml_bytes"], xml.len());

    let blob = std::fs::read(&output).unwrap();
    let field = |i: usize| u32::from_le_bytes(blob[i * 4..i * 4 + 4].try_into().unwrap());
    assert_eq!(field(0), 0xaabbccee);
    assert_eq!(field(1) as usize, blob.len() - 16);
    assert_eq!(field(2) as usize, xml.len());
    assert_eq!(report["output_bytes"], blob.len());
}

/// `--template`: the upload ZIP keeps the download's other entries and
/// extracts (`loxli config extract`) to exactly the compressed XML.
#[test]
fn config_compress_template_stages_upload_zip() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    std::fs::write(path("old.Loxone"), "<C Title=\"old\"/>").unwrap();
    lox()
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .args(["-q", "config", "compress"])
        .arg(path("old.Loxone"))
        .assert()
        .success();

    let mut zip = zip::ZipWriter::new(std::fs::File::create(path("download.zip")).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("sps0.LoxCC", options).unwrap();
    zip.write_all(&std::fs::read(path("old.LoxCC")).unwrap())
        .unwrap();
    zip.start_file("Music.json", options).unwrap();
    zip.write_all(b"{}").unwrap();
    zip.finish().unwrap();

    let xml = "<C Type=\"Memory\" Title=\"Küche\"/>\n".repeat(2000);
    std::fs::write(path("new.Loxone"), &xml).unwrap();
    lox()
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .args(["config", "compress"])
        .arg(path("new.Loxone"))
        .arg("--template")
        .arg(path("download.zip"))
        .assert()
        .success()
        .stdout(predicate::str::contains("extracts byte-identically"));

    lox()
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .args(["config", "extract"])
        .arg(path("new.zip"))
        .arg("--save-as")
        .arg(path("roundtrip.Loxone"))
        .assert()
        .success();
    assert_eq!(
        std::fs::read(path("roundtrip.Loxone")).unwrap(),
        xml.as_bytes()
    );
    let mut staged = zip::ZipArchive::new(std::fs::File::open(path("new.zip")).unwrap()).unwrap();
    assert_eq!(staged.len(), 2);
    assert!(staged.by_name("Music.json").is_ok(), "Music.json kept");
}

#[test]
fn config_compress_refuses_a_zip() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("backup.zip");
    std::fs::write(&input, b"PK\x03\x04rest of a zip").unwrap();
    lox()
        .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
        .args(["config", "compress"])
        .arg(&input)
        .assert()
        .failure()
        .stderr(predicate::str::contains("already compressed"));
}

/// The Miniserver starts from whatever lands in `sps_new.zip`: `config upload`
/// refuses anything but a config ZIP, before it loads settings or connects.
#[test]
fn config_upload_refuses_what_is_not_a_config_zip() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.Loxone"), "<C Type=\"Memory\"/>\n").unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(dir.path().join("other.zip")).unwrap());
    zip.start_file("Music.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"{}").unwrap();
    zip.finish().unwrap();

    for file in ["config.Loxone", "other.zip"] {
        lox()
            .env("LOX_CONFIG", "/nonexistent/lox-config.yaml")
            .args(["config", "upload", "--force"])
            .arg(dir.path().join(file))
            .assert()
            .failure()
            .stderr(predicate::str::contains("is not a config ZIP"));
    }
}

// ── autopilot ls reads the rules from a config file ────────────────────────

#[test]
fn autopilot_ls_from_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rules.Loxone");
    let apc = r#"{"name":"Morning","active":true,"invalid":false}"#.replace('"', "&quot;");
    std::fs::write(
        &path,
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<ControlList Version=\"1\">\r\n\
             <C Type=\"Document\" V=\"175\" U=\"2e000000-0000-0004-ffff000000000000\" Title=\"Test\">\r\n\
             <C Type=\"AutopilotRule\" V=\"175\" U=\"2e000000-0000-0004-ffff000000000001\" Title=\"Morning\" APC=\"{apc}\"/>\r\n\
             <C Type=\"AutopilotRule\" V=\"175\" U=\"2e000000-0000-0004-ffff000000000002\" Title=\"Broken\" APC=\"{{\"/>\r\n\
             </C>\r\n</ControlList>\r\n"
        ),
    )
    .unwrap();
    let out = lox()
        .args(["autopilot", "ls", "-o", "json", "--file"])
        .arg(&path)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let rules = v["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0]["name"], "Morning");
    assert_eq!(rules[0]["active"], true);
    assert_eq!(rules[0]["apc_valid"], true);
    assert_eq!(rules[1]["apc_valid"], false);
    lox()
        .args(["autopilot", "ls", "--file"])
        .arg(&path)
        .assert()
        .success()
        .stdout(predicate::str::contains("Broken").and(predicate::str::contains("2 rules")));
}

#[cfg(feature = "web")]
subcmd_help!(help_web_serve, "web", "serve");

/// Anyone on the network could open an unprotected web UI.
#[cfg(feature = "web")]
#[test]
fn web_serve_needs_a_password_beyond_localhost() {
    lox()
        .env_remove("LOX_WEB_PASSWORD")
        .args(["web", "serve", "--listen", "0.0.0.0:0"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("LOX_WEB_PASSWORD"));
}
