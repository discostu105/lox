use anyhow::{Result, bail};
use clap::Subcommand;
use loxone_client::system::code_of;
use reqwest::blocking::Client;
use serde_json::Value;
use std::thread;
use std::time::Duration;

use crate::actions::{self, Action, ThermoCmd};
use crate::blind;
use crate::commands::RunContext;
use crate::config::Config;
use crate::inventory::{fetch_mood_list_json, resolve_mood_list};
use crate::scene::Scene;
use crate::util::{bar, encode_path_value, json_val_str, xml_attr};
use loxone_client::client::{LoxClient, USER_AGENT};

/// Print a command's answer. A `Code` other than 200 is an error: the
/// Miniserver refused the command, and the exit code must say so.
fn print_resp(resp: &Value, json: bool, quiet: bool, name: &str, cmd: &str) -> Result<()> {
    if let Some(code) = code_of(resp).filter(|code| *code != 200) {
        return Err(crate::usermgmt::LlCodeError {
            code: code.to_string(),
            control: format!("{} → {}", name, cmd),
        }
        .into());
    }
    if json {
        println!("{}", serde_json::to_string_pretty(resp).unwrap());
    } else if !quiet {
        let val = resp
            .pointer("/LL/value")
            .and_then(json_val_str)
            .unwrap_or_else(|| "?".to_string());
        println!("✓  {} → {} = {}", name, cmd, val);
    }
    Ok(())
}

/// The answer to setting a value: `✓  name = value`, or an error with the
/// Miniserver's code.
fn report_set(resp: &Value, name: &str, quiet: bool) -> Result<()> {
    let val = resp
        .pointer("/LL/value")
        .and_then(json_val_str)
        .unwrap_or_else(|| "?".to_string());
    match code_of(resp) {
        Some(200) => {
            if !quiet {
                println!("✓  {} = {}", name, val);
            }
            Ok(())
        }
        code => bail!(
            "Error {}: {}",
            code.map_or("?".to_string(), |c| c.to_string()),
            val
        ),
    }
}

/// Print a dry-run envelope showing what would be executed.
fn print_dry_run(
    json: bool,
    quiet: bool,
    uuid: &str,
    command: &str,
    control_name: &str,
    room: Option<&str>,
) {
    if json {
        let mut obj = serde_json::json!({
            "ok": true,
            "dry_run": true,
            "would_execute": {
                "uuid": uuid,
                "command": command,
                "control": control_name,
            }
        });
        if let Some(r) = room {
            obj["would_execute"]["room"] = serde_json::Value::String(r.to_string());
        }
        println!("{}", serde_json::to_string_pretty(&obj).unwrap());
    } else if !quiet {
        println!("[dry-run] {} → {} (uuid: {})", control_name, command, uuid);
    }
}

/// Execute a command or print dry-run info. Returns the response (or None for dry-run).
#[allow(clippy::too_many_arguments)]
fn send_or_dry_run(
    lox: &LoxClient,
    uuid: &str,
    cmd: &str,
    control_name: &str,
    room: Option<&str>,
    dry_run: bool,
    json: bool,
    quiet: bool,
) -> Result<Option<Value>> {
    if dry_run {
        print_dry_run(json, quiet, uuid, cmd, control_name, room);
        Ok(None)
    } else {
        Ok(Some(lox.send_cmd(uuid, cmd)?))
    }
}

pub fn cmd_on(
    ctx: &RunContext,
    name_or_uuid: Option<String>,
    room: Option<String>,
    all_in_room: Option<String>,
) -> Result<()> {
    switch(ctx, "on", name_or_uuid, room, all_in_room)
}

pub fn cmd_off(
    ctx: &RunContext,
    name_or_uuid: Option<String>,
    room: Option<String>,
    all_in_room: Option<String>,
) -> Result<()> {
    switch(ctx, "off", name_or_uuid, room, all_in_room)
}

/// `lox on` and `lox off`: one control, or every control of a room.
fn switch(
    ctx: &RunContext,
    cmd: &str,
    name_or_uuid: Option<String>,
    room: Option<String>,
    all_in_room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    if let Some(room_name) = all_in_room {
        let controls = lox.resolve_all_in_room(&room_name, None)?;
        let mut failed = 0;
        for ctrl in &controls {
            if ctx.dry_run {
                print_dry_run(
                    ctx.json,
                    ctx.quiet,
                    &ctrl.uuid,
                    cmd,
                    &ctrl.name,
                    ctrl.room.as_deref(),
                );
                continue;
            }
            // One control that fails does not stop the others
            let sent = lox
                .send_cmd(&ctrl.uuid, cmd)
                .map_err(anyhow::Error::from)
                .and_then(|resp| print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, cmd));
            if let Err(e) = sent {
                eprintln!("  {} — {:#}", ctrl.name, e);
                failed += 1;
            }
        }
        if failed > 0 {
            bail!(
                "{} of {} controls in {} did not switch {}",
                failed,
                controls.len(),
                room_name,
                cmd
            );
        }
    } else {
        let name = name_or_uuid
            .ok_or_else(|| anyhow::anyhow!("Provide a control name or --all-in-room"))?;
        let uuid = lox.resolve_with_room(&name, room.as_deref())?;
        if ctx.dry_run {
            let ctrl = lox.find_control(&uuid).ok();
            let room = ctrl.as_ref().and_then(|c| c.room.as_deref());
            print_dry_run(ctx.json, ctx.quiet, &uuid, cmd, &name, room);
        } else {
            let resp = lox.send_cmd(&uuid, cmd)?;
            print_resp(&resp, ctx.json, ctx.quiet, &name, cmd)?;
        }
    }
    Ok(())
}

pub fn cmd_pulse(ctx: &RunContext, name_or_uuid: String, room: Option<String>) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let uuid = lox.resolve_with_room(&name_or_uuid, room.as_deref())?;
    if ctx.dry_run {
        let ctrl = lox.find_control(&uuid).ok();
        let room = ctrl.as_ref().and_then(|c| c.room.as_deref());
        print_dry_run(ctx.json, ctx.quiet, &uuid, "pulse", &name_or_uuid, room);
    } else {
        let resp = lox.send_cmd(&uuid, "pulse")?;
        print_resp(&resp, ctx.json, ctx.quiet, &name_or_uuid, "pulse")?;
    }
    Ok(())
}

pub fn cmd_blind(
    ctx: &RunContext,
    name_or_uuid: String,
    action: String,
    pos: Option<f64>,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_blind(&action, pos)?;
    if let Some(dir) = blind::travel_direction(&act) {
        return blind_travel(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act, dir);
    }
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    let Some(resp) = resp else { return Ok(()) };
    let cmd = act.main_command();
    if ctx.json {
        print_resp(&resp, false, true, &ctrl.name, &cmd)?;
        let io = &mut blind::ClientIo {
            lox: &lox,
            uuid: &ctrl.uuid,
        };
        let state = blind::settled_state(io).ok().flatten();
        println!(
            "{}",
            serde_json::to_string_pretty(&blind_json(resp, state))?
        );
        return Ok(());
    }
    print_resp(&resp, false, ctx.quiet, &ctrl.name, &cmd)?;
    if cmd.starts_with("manualLamella") {
        thread::sleep(Duration::from_millis(800));
        let xml = lox.get_all(&ctrl.uuid)?;
        if let Some(p) = xml_attr(&xml, "StatePos").and_then(|v| v.parse::<f64>().ok()) {
            println!("   Position: {:.0}%  {}", p * 100.0, bar(p, 1.0));
        }
        if let Some(s) = xml_attr(&xml, "StateShade").and_then(|v| v.parse::<f64>().ok()) {
            println!("   Shade:    {:.0}%  {}", s * 100.0, bar(s, 1.0));
        }
    } else {
        wait_for_position(&lox, &ctrl.uuid)?;
    }
    Ok(())
}

/// `lox blind up|down`: full travel that checks the blind moves (see
/// [`blind::full_travel`]).
fn blind_travel(
    ctx: &RunContext,
    lox: &mut LoxClient,
    name_or_uuid: &str,
    room: Option<&str>,
    act: &Action,
    dir: blind::Direction,
) -> Result<()> {
    let uuid = lox.resolve_with_room(name_or_uuid, room)?;
    let ctrl = lox.find_control(&uuid)?;
    act.check_type(&ctrl.name, &ctrl.typ)?;
    if ctx.dry_run {
        let cmd = act.main_command();
        print_dry_run(
            ctx.json,
            ctx.quiet,
            &ctrl.uuid,
            &cmd,
            &ctrl.name,
            ctrl.room.as_deref(),
        );
        return Ok(());
    }
    let t = blind::full_travel(
        &mut blind::ClientIo {
            lox,
            uuid: &ctrl.uuid,
        },
        dir,
    )?;
    if let Some(code) = code_of(&t.last).filter(|code| *code != 200) {
        return Err(crate::usermgmt::LlCodeError {
            code: code.to_string(),
            control: format!("{} → {}", ctrl.name, t.commands.join(", ")),
        }
        .into());
    }
    if !t.ok {
        bail!("{}", t.failure(&ctrl.name, dir));
    }
    if ctx.json {
        let mut out = blind_json(t.last.clone(), t.state);
        out["commands"] = serde_json::json!(t.commands);
        out["retried"] = Value::Bool(t.retried);
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    if ctx.quiet {
        return Ok(());
    }
    if t.commands.is_empty() {
        println!(
            "✓  {} is already moving {}: nothing sent",
            ctrl.name,
            dir.as_str()
        );
    } else {
        let again = if t.retried {
            "  (sent again: it did not move)"
        } else {
            ""
        };
        println!("✓  {} → {}{}", ctrl.name, t.commands.join(", "), again);
    }
    wait_for_position(lox, &ctrl.uuid)
}

/// A blind command's JSON answer: the Miniserver's (`{"LL": …}`, if a
/// command was sent) with the blind's state in plain terms.
fn blind_json(resp: Value, state: Option<blind::BlindState>) -> Value {
    let mut out = match resp {
        Value::Object(_) => resp,
        _ => serde_json::json!({}),
    };
    if let Some(s) = state
        && let Value::Object(info) = serde_json::to_value(s.info()).unwrap_or_default()
        && let Some(obj) = out.as_object_mut()
    {
        obj.extend(info);
    }
    out
}

/// Print where a blind ends up: poll until its position holds still, for up
/// to 30 s.
fn wait_for_position(lox: &LoxClient, uuid: &str) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut prev_pos: Option<f64> = None;
    loop {
        thread::sleep(Duration::from_millis(500));
        let xml = lox.get_all(uuid)?;
        let cur_pos = xml_attr(&xml, "StatePos").and_then(|v| v.parse::<f64>().ok());
        let timed_out = std::time::Instant::now() >= deadline;
        let stable = matches!((prev_pos, cur_pos), (Some(a), Some(b)) if (a - b).abs() < 0.005);
        if stable || timed_out {
            if let Some(p) = cur_pos {
                let suffix = if timed_out && !stable {
                    "  (moving…)"
                } else {
                    ""
                };
                println!("   Position: {:.0}%  {}{}", p * 100.0, bar(p, 1.0), suffix);
            }
            return Ok(());
        }
        prev_pos = cur_pos;
    }
}

/// Resolve a control, check that the action fits its type, and send the action's
/// commands (or print a dry run). Returns the control and the response of the main
/// command, or `None` for a dry run.
fn run_action(
    ctx: &RunContext,
    lox: &mut LoxClient,
    name_or_uuid: &str,
    room: Option<&str>,
    action: &Action,
) -> Result<(loxone_client::client::Control, Option<serde_json::Value>)> {
    let uuid = lox.resolve_with_room(name_or_uuid, room)?;
    let ctrl = lox.find_control(&uuid)?;
    action.check_type(&ctrl.name, &ctrl.typ)?;
    let cmds = action.commands();
    let main = action.main_command();
    if ctx.dry_run {
        print_dry_run(
            ctx.json,
            ctx.quiet,
            &ctrl.uuid,
            &main,
            &ctrl.name,
            ctrl.room.as_deref(),
        );
        return Ok((ctrl, None));
    }
    let mut last = None;
    for cmd in &cmds {
        last = Some(lox.send_cmd(&ctrl.uuid, cmd)?);
    }
    Ok((ctrl, last))
}

/// Fetch the list of available moods for a LightControllerV2 via WebSocket.
///
/// The `moodList` state is a TextState sent as JSON during the initial state dump:
/// `[{"name":"Viel Licht","id":777,"static":false},{"name":"Aus","id":778,"static":true}]`
pub fn cmd_light_moods(ctx: &RunContext, name_or_uuid: String, room: Option<String>) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let (ctrl, moods) = fetch_light_moods(&mut lox, &name_or_uuid, room.as_deref())?;

    if ctx.json {
        let json_moods: Vec<serde_json::Value> = moods
            .iter()
            .map(|m| {
                serde_json::json!({
                    "id": m.id,
                    "name": m.name,
                    "control": ctrl.name,
                    "control_uuid": ctrl.uuid,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&json_moods)?);
    } else {
        if !ctx.no_header {
            println!("{:<6}  NAME", "ID");
            println!("{}", "─".repeat(30));
        }
        for mood in &moods {
            println!("{:<6}  {}", mood.id, mood.name);
        }
        if !ctx.quiet {
            println!("\n{} moods", moods.len());
        }
    }

    Ok(())
}

/// Resolve a lighting controller and fetch its mood list via WebSocket.
pub fn fetch_light_moods(
    lox: &mut LoxClient,
    name_or_uuid: &str,
    room: Option<&str>,
) -> Result<(loxone_client::client::Control, Vec<actions::MoodEntry>)> {
    let (ctrl, mood_list_uuid) = resolve_mood_list(lox, name_or_uuid, room)?;
    let conn = lox.connection().clone();
    let rt = tokio::runtime::Runtime::new()?;
    let moods_json = rt.block_on(fetch_mood_list_json(&conn, &mood_list_uuid))?;
    Ok((ctrl, actions::parse_mood_list(&moods_json)?))
}

#[derive(Subcommand)]
pub(crate) enum LightCmd {
    /// List available moods for a LightControllerV2
    #[command(alias = "list-moods")]
    Moods {
        name_or_uuid: String,
        #[arg(long, short = 'r')]
        room: Option<String>,
    },
    /// Set light mood: plus | minus | off | <mood-id>
    Mood {
        name_or_uuid: String,
        /// Mood action: plus, minus, off, or numeric mood ID
        action: String,
        #[arg(long, short = 'r')]
        room: Option<String>,
    },
    /// Set dimmer level (0-100)
    #[command(alias = "dimmer")]
    Dim {
        name_or_uuid: String,
        /// Brightness level 0-100
        level: f64,
        #[arg(long, short = 'r')]
        room: Option<String>,
    },
    /// Set color (hex RGB e.g. #FF0000 or hsv(h,s,v))
    Color {
        name_or_uuid: String,
        /// Color value: hex RGB (#FF0000) or hsv(h,s,v)
        value: String,
        #[arg(long, short = 'r')]
        room: Option<String>,
    },
}

pub fn cmd_light(ctx: &RunContext, action: LightCmd) -> Result<()> {
    match action {
        LightCmd::Moods { name_or_uuid, room } => {
            cmd_light_moods(ctx, name_or_uuid, room)?;
        }
        LightCmd::Mood {
            name_or_uuid,
            action,
            room,
        } => {
            let mut lox = Config::load()?.client()?;
            let act = actions::parse_mood(&action)?;
            let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
            if let Some(resp) = resp {
                if ctx.json {
                    print_resp(&resp, true, ctx.quiet, &ctrl.name, &act.main_command())?;
                } else if !ctx.quiet {
                    println!("✓  {} → mood {}", ctrl.name, action);
                }
            }
        }
        LightCmd::Dim {
            name_or_uuid,
            level,
            room,
        } => cmd_dimmer(ctx, name_or_uuid, level, room)?,
        LightCmd::Color {
            name_or_uuid,
            value,
            room,
        } => cmd_color(ctx, name_or_uuid, value, room)?,
    }
    Ok(())
}

#[derive(Subcommand)]
pub(crate) enum InputCmd {
    /// Set analog/virtual input value
    Set {
        /// Control name or UUID
        name_or_uuid: String,
        /// Value to send (numeric or text)
        value: String,
        #[arg(long, short = 'r')]
        room: Option<String>,
    },
    /// Momentary pulse
    Pulse {
        name_or_uuid: String,
        #[arg(long, short = 'r')]
        room: Option<String>,
    },
}

pub fn cmd_input(ctx: &RunContext, action: InputCmd) -> Result<()> {
    match action {
        InputCmd::Set {
            name_or_uuid,
            value,
            room,
        } => {
            let cfg = Config::load()?;
            let mut lox = cfg.client()?;
            let uuid = resolve_input(&cfg, &mut lox, &name_or_uuid, room.as_deref(), ctx.quiet)?;
            let encoded = encode_path_value(&value);
            if ctx.dry_run {
                print_dry_run(ctx.json, ctx.quiet, &uuid, &encoded, &name_or_uuid, None);
            } else {
                let resp = lox.send_cmd(&uuid, &encoded)?;
                report_set(&resp, &name_or_uuid, ctx.quiet)?;
            }
        }
        InputCmd::Pulse { name_or_uuid, room } => {
            let cfg = Config::load()?;
            let mut lox = cfg.client()?;
            let uuid = resolve_input(&cfg, &mut lox, &name_or_uuid, room.as_deref(), ctx.quiet)?;
            if let Some(resp) = send_or_dry_run(
                &lox,
                &uuid,
                "pulse",
                &name_or_uuid,
                None,
                ctx.dry_run,
                ctx.json,
                ctx.quiet,
            )? {
                print_resp(&resp, ctx.json, ctx.quiet, &name_or_uuid, "pulse")?;
            }
        }
    }
    Ok(())
}

/// An input by name: a control of the structure, else a virtual input of the
/// config. Virtual inputs not shown in the app are missing from `LoxApp3.json`
/// but take commands all the same (by UUID), so their names come from the
/// newest config available offline (config repo or cached download).
fn resolve_input(
    cfg: &Config,
    lox: &mut LoxClient,
    name: &str,
    room: Option<&str>,
    quiet: bool,
) -> Result<String> {
    let err = match lox.resolve_with_room(name, room) {
        Ok(uuid) => return Ok(uuid),
        Err(e) => anyhow::Error::from(e),
    };
    if room.is_some() || !format!("{err:#}").contains("No control matching") {
        return Err(err);
    }
    let Ok(snap) = crate::snapshot::current(cfg) else {
        return Err(err);
    };
    let logic = crate::logic::Logic::parse(&snap.bytes)?;
    match logic.virtual_input(name)? {
        Some(b) => {
            if !quiet {
                eprintln!(
                    "{} is a virtual input not shown in the app ({}, from the config: {})",
                    b.title, b.uuid, snap.label
                );
            }
            Ok(b.uuid.clone())
        }
        None => Err(err),
    }
}

pub fn cmd_mood(
    ctx: &RunContext,
    name_or_uuid: String,
    action: String,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_mood(&action)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        if ctx.json {
            print_resp(&resp, true, ctx.quiet, &ctrl.name, &act.main_command())?;
        } else {
            println!("✓  {} → mood {}", ctrl.name, action);
            thread::sleep(Duration::from_millis(400));
            let xml = lox.get_all(&ctrl.uuid)?;
            let state = xml_attr(&xml, "value").unwrap_or_default();
            let is_off = state.starts_with("200002700") || state == "0";
            println!(
                "   State: {}  ({})",
                state,
                if is_off { "off" } else { "active" }
            );
        }
    }
    Ok(())
}

pub fn cmd_dimmer(
    ctx: &RunContext,
    name_or_uuid: String,
    level: f64,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_dim(level)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(
            &resp,
            ctx.json,
            ctx.quiet,
            &ctrl.name,
            &format!("dim={}", level),
        )?;
    }
    Ok(())
}

pub fn cmd_gate(
    ctx: &RunContext,
    name_or_uuid: String,
    action: String,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_gate(&action)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, &act.main_command())?;
    }
    Ok(())
}

pub fn cmd_color(
    ctx: &RunContext,
    name_or_uuid: String,
    value: String,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_color(&value)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, &act.main_command())?;
    }
    Ok(())
}

pub fn cmd_thermostat(
    ctx: &RunContext,
    name_or_uuid: String,
    action: Option<String>,
    value: Option<String>,
    duration: Option<u64>,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let uuid = lox.resolve_with_room(&name_or_uuid, room.as_deref())?;
    let ctrl = lox.find_control(&uuid)?;
    if !matches!(
        ctrl.typ.as_str(),
        "IRoomControllerV2" | "IRoomController" | "Fronius"
    ) {
        bail!(
            "'{}' is type '{}', not a room controller",
            ctrl.name,
            ctrl.typ
        );
    }
    if let Some(act) = action {
        let action = actions::parse_thermostat(&act, value.as_deref(), duration)?;
        action.check_type(&ctrl.name, &ctrl.typ)?;
        let label = match &action {
            Action::Thermostat(ThermoCmd::ComfortTemp(t)) => format!("temp={}", t),
            Action::Thermostat(ThermoCmd::Mode(_)) => {
                format!("mode={}", value.as_deref().unwrap_or(""))
            }
            Action::Thermostat(ThermoCmd::Override { temp, minutes }) => {
                format!("override={}°/{}min", temp, minutes)
            }
            _ => action.main_command(),
        };
        if let Some(resp) = send_or_dry_run(
            &lox,
            &ctrl.uuid,
            &action.main_command(),
            &ctrl.name,
            ctrl.room.as_deref(),
            ctx.dry_run,
            ctx.json,
            ctx.quiet,
        )? {
            print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, &label)?;
        }
    } else {
        let xml = lox.get_all(&ctrl.uuid)?;
        let val = xml_attr(&xml, "value").unwrap_or("?");
        if ctx.json {
            let mut result = serde_json::json!({
                "name": ctrl.name, "uuid": ctrl.uuid,
                "type": ctrl.typ, "value": val,
            });
            let mut i = 1;
            while let Some(n) = xml_attr(&xml, &format!("n{}", i)) {
                let v = xml_attr(&xml, &format!("v{}", i)).unwrap_or("?");
                if !n.is_empty() {
                    result[n] = serde_json::Value::String(v.to_string());
                }
                i += 1;
            }
            println!("{}", serde_json::to_string_pretty(&result)?);
        } else {
            println!("Thermostat: {} ({})", ctrl.name, ctrl.uuid);
            println!("Room:       {}", ctrl.room.as_deref().unwrap_or("─"));
            let mut i = 1;
            while let Some(n) = xml_attr(&xml, &format!("n{}", i)) {
                let v = xml_attr(&xml, &format!("v{}", i)).unwrap_or("?");
                if !n.is_empty() {
                    println!("  {:<30} = {}", n, v);
                }
                i += 1;
            }
        }
    }
    Ok(())
}

pub fn cmd_alarm(
    ctx: &RunContext,
    name_or_uuid: String,
    action: String,
    no_motion: bool,
    code: Option<String>,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_alarm(&action, no_motion, code)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, &act.main_command())?;
    }
    Ok(())
}

pub fn cmd_door(
    ctx: &RunContext,
    name_or_uuid: String,
    action: String,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_door(&action)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, &action)?;
    }
    Ok(())
}

pub fn cmd_intercom(
    ctx: &RunContext,
    name_or_uuid: String,
    action: String,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_intercom(&action)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, &action)?;
    }
    Ok(())
}

pub fn cmd_charger(
    ctx: &RunContext,
    name_or_uuid: String,
    action: String,
    limit: Option<f64>,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = actions::parse_charger(&action, limit)?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, &action)?;
    }
    Ok(())
}

pub fn cmd_lock(
    ctx: &RunContext,
    name_or_uuid: String,
    reason: String,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let act = Ok::<_, anyhow::Error>(Action::LockControl(reason))?;
    let (ctrl, resp) = run_action(ctx, &mut lox, &name_or_uuid, room.as_deref(), &act)?;
    if let Some(resp) = resp {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, "lock")?;
    }
    Ok(())
}

pub fn cmd_unlock(ctx: &RunContext, name_or_uuid: String, room: Option<String>) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let uuid = lox.resolve_with_room(&name_or_uuid, room.as_deref())?;
    let ctrl = lox.find_control(&uuid)?;
    if let Some(resp) = send_or_dry_run(
        &lox,
        &ctrl.uuid,
        "unlockcontrol",
        &ctrl.name,
        ctrl.room.as_deref(),
        ctx.dry_run,
        ctx.json,
        ctx.quiet,
    )? {
        print_resp(&resp, ctx.json, ctx.quiet, &ctrl.name, "unlock")?;
    }
    Ok(())
}

pub fn cmd_send(
    ctx: &RunContext,
    name_or_uuid: String,
    command: String,
    room: Option<String>,
    secured: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let uuid = lox.resolve_with_room(&name_or_uuid, room.as_deref())?;
    if ctx.dry_run {
        let ctrl = lox.find_control(&uuid).ok();
        let name = ctrl
            .as_ref()
            .map(|c| c.name.as_str())
            .unwrap_or(&name_or_uuid);
        let room = ctrl.as_ref().and_then(|c| c.room.as_deref());
        print_dry_run(ctx.json, ctx.quiet, &uuid, &command, name, room);
    } else {
        let resp = if let Some(hash) = secured {
            lox.send_secured_cmd(&hash, &uuid, &command)?
        } else {
            lox.send_cmd(&uuid, &command)?
        };
        print_resp(&resp, ctx.json, ctx.quiet, &name_or_uuid, &command)?;
    }
    Ok(())
}

pub fn cmd_set(
    ctx: &RunContext,
    name_or_uuid: String,
    value: String,
    room: Option<String>,
) -> Result<()> {
    let mut lox = Config::load()?.client()?;
    let uuid = lox.resolve_with_room(&name_or_uuid, room.as_deref())?;
    let encoded = encode_path_value(&value);
    if ctx.dry_run {
        print_dry_run(ctx.json, ctx.quiet, &uuid, &encoded, &name_or_uuid, None);
    } else {
        let resp = lox.send_cmd(&uuid, &encoded)?;
        report_set(&resp, &name_or_uuid, ctx.quiet)?;
    }
    Ok(())
}

pub fn cmd_run(ctx: &RunContext, scene: String, scene_dry_run: bool) -> Result<()> {
    let cfg = Config::load()?;
    let s = Scene::load_with_config(&scene, &cfg)?;
    let mut lox = cfg.client()?;
    if ctx.dry_run || scene_dry_run {
        println!("▶  {} (dry run)", s.name.as_deref().unwrap_or(&scene));
        if let Some(d) = &s.description {
            println!("   {}", d);
        }
        println!();
        for (i, step) in s.steps.iter().enumerate() {
            let resolved = match lox.resolve(&step.control) {
                Ok(u) => u,
                Err(e) => {
                    eprintln!("Step {}: {} (resolve failed: {})", i + 1, step.control, e);
                    continue;
                }
            };
            println!(
                "  {}. {} → {}{}",
                i + 1,
                step.control,
                step.cmd,
                if step.delay_ms > 0 {
                    format!(" (delay {}ms)", step.delay_ms)
                } else {
                    String::new()
                }
            );
            let _ = resolved;
        }
    } else {
        if !ctx.quiet {
            println!("▶  {}", s.name.as_deref().unwrap_or(&scene));
            if let Some(d) = &s.description {
                println!("   {}", d);
            }
            println!();
        }
        for (i, step) in s.steps.iter().enumerate() {
            let uuid = match lox.resolve(&step.control) {
                Ok(u) => u,
                Err(e) => {
                    eprintln!("Step {}: {}", i + 1, e);
                    continue;
                }
            };
            if let Some(resp) = send_or_dry_run(
                &lox,
                &uuid,
                &step.cmd,
                &step.control,
                None,
                ctx.dry_run,
                ctx.json,
                ctx.quiet,
            )? {
                print_resp(&resp, ctx.json, ctx.quiet, &step.control, &step.cmd)?;
            }
            if step.delay_ms > 0 && !ctx.dry_run {
                thread::sleep(Duration::from_millis(step.delay_ms));
            }
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub(crate) enum MusicCmd {
    /// Play in a zone
    Play {
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
    /// Pause in a zone
    Pause {
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
    /// Stop in a zone
    Stop {
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
    /// Set volume in a zone
    Volume {
        /// Volume level 0-100
        level: u32,
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
    /// Skip to next track
    Next {
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
    /// Go to previous track
    Prev {
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
    /// Mute a zone
    Mute {
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
    /// Unmute a zone
    Unmute {
        /// Zone number
        #[arg(default_value = "1")]
        zone: u32,
    },
}

pub fn cmd_music(ctx: &RunContext, action: MusicCmd) -> Result<()> {
    let cfg = Config::load()?;
    let music_base = format!(
        "{}:7091",
        cfg.host
            .trim_end_matches('/')
            .replace("https://", "http://")
    );
    let client = Client::builder()
        .user_agent(USER_AGENT)
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(10))
        .build()?;
    let (zone, cmd_path) = match action {
        MusicCmd::Play { zone } => (zone, "play".to_string()),
        MusicCmd::Pause { zone } => (zone, "pause".to_string()),
        MusicCmd::Stop { zone } => (zone, "stop".to_string()),
        MusicCmd::Volume { level, zone } => {
            if level > 100 {
                bail!("Volume must be 0-100");
            }
            (zone, format!("volume/{}", level))
        }
        MusicCmd::Next { zone } => (zone, "queueplus".to_string()),
        MusicCmd::Prev { zone } => (zone, "queueminus".to_string()),
        MusicCmd::Mute { zone } => (zone, "mute".to_string()),
        MusicCmd::Unmute { zone } => (zone, "unmute".to_string()),
    };
    let url = format!("{}/zone/{}/{}", music_base, zone, cmd_path);
    if ctx.dry_run {
        if ctx.json {
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "dry_run": true,
                    "would_execute": { "zone": zone, "command": cmd_path },
                })
            );
        } else if !ctx.quiet {
            println!("[dry-run] Zone {} → {}", zone, cmd_path);
        }
        return Ok(());
    }
    match client.get(&url).send() {
        Ok(resp) => {
            if !resp.status().is_success() {
                bail!("The music server answered HTTP {}", resp.status().as_u16());
            }
            let body = resp.text().unwrap_or_default();
            if ctx.json {
                println!(
                    "{}",
                    serde_json::json!({"zone": zone, "command": cmd_path, "response": body})
                );
            } else {
                println!("✓ Zone {} → {}", zone, cmd_path);
            }
        }
        Err(e) => bail!("Music server error: {}", e),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_set_reads_both_code_forms() {
        let gen2 = serde_json::json!({"LL": {"value": "21.5", "Code": 200}});
        let gen1 = serde_json::json!({"LL": {"value": "21.5", "Code": "200"}});
        assert!(report_set(&gen2, "x", true).is_ok());
        assert!(report_set(&gen1, "x", true).is_ok());
        let denied = serde_json::json!({"LL": {"value": "", "Code": 403}});
        let e = report_set(&denied, "x", true).unwrap_err().to_string();
        assert_eq!(e, "Error 403: ");
    }

    // ── json_val_str (Gen2 numeric value handling) ─────────────────────────

    #[test]
    fn a_refused_command_is_an_error_with_its_code() {
        use serde_json::json;
        // The Code is text on a Gen 1 Miniserver and a number on a Gen 2.
        for ok in [
            json!({"LL": {"Code": "200", "value": "1"}}),
            json!({"LL": {"Code": 200, "value": 1}}),
            json!({"LL": {"value": "1"}}),
        ] {
            assert!(print_resp(&ok, false, true, "Lamp", "on").is_ok(), "{ok}");
        }
        let refused = json!({"LL": {"Code": "403", "value": ""}});
        let e = print_resp(&refused, true, true, "Lamp", "on").unwrap_err();
        assert_eq!(
            e.to_string(),
            "the Miniserver answered Lamp → on with code 403"
        );
        assert_eq!(crate::categorize_error(&e), "forbidden");
    }
}
