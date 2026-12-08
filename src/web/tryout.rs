//! Trying a mood on the real lamps while it is edited. The lamps go back when
//! the editor closes, or when it has been silent for [`SILENCE`]: a phone may
//! lock or lose its connection at any time.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Json;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::hub::Hub;
use super::moods::Level;
use super::{Api, App, Failure, S, control, refused};
use crate::actions::Action;

const SILENCE: Duration = Duration::from_secs(45);
const LOOK: Duration = Duration::from_secs(5);
/// Until the Miniserver has told which mood is active.
const SETTLE: Duration = Duration::from_millis(700);
/// How long to try to put the lamps back.
const GIVE_UP: Duration = Duration::from_secs(10 * 60);

/// A light that somebody tries moods on.
pub struct Trying {
    id: String,
    light: String,
    /// The types of its lamps
    lamps: BTreeMap<u8, String>,
    /// The moods that were active; none if somebody had set the lamps
    moods: Vec<u64>,
    /// What brings each lamp back
    before: BTreeMap<u8, String>,
    sent: BTreeMap<u8, String>,
    /// Also where sending failed: it may have arrived
    touched: BTreeSet<u8>,
    /// The last sign of the editor
    heard: Instant,
    /// The lamps could not be put back yet
    over: bool,
}

impl Trying {
    fn begin(hub: &Hub, light: &Value) -> Result<Trying> {
        let Some(moods) = active_moods(hub, light) else {
            bail!("This light cannot be tried right now.");
        };
        let id = light["uuid"].as_str().unwrap_or_default();
        let mut lamps = BTreeMap::new();
        let mut before = BTreeMap::new();
        for sub in light["subs"].as_array().into_iter().flatten() {
            let n = sub["uuid"]
                .as_str()
                .and_then(|u| u.strip_prefix(id)?.strip_prefix("/AI")?.parse::<u8>().ok());
            let (Some(n), Some(typ)) = (n, sub["type"].as_str()) else {
                continue;
            };
            match state_command(hub, sub) {
                Some(c) => before.insert(n, c),
                // a mood brings back any lamp
                None if !moods.is_empty() => None,
                None => continue,
            };
            lamps.insert(n, typ.to_string());
        }
        if lamps.is_empty() {
            bail!("This light has no lamps that can be tried.");
        }
        Ok(Trying {
            id: uuid::Uuid::new_v4().simple().to_string(),
            light: id.to_string(),
            lamps,
            moods,
            before,
            sent: BTreeMap::new(),
            touched: BTreeSet::new(),
            heard: Instant::now(),
            over: false,
        })
    }

    /// Set the lamps that differ from what was sent before.
    async fn show(&mut self, hub: &Hub, levels: &BTreeMap<u8, Level>) -> Result<()> {
        self.heard = Instant::now();
        for (&n, &level) in levels {
            let Some(cmd) = self.lamps.get(&n).and_then(|typ| command(typ, level)) else {
                continue;
            };
            if self.sent.get(&n) == Some(&cmd) {
                continue;
            }
            self.touched.insert(n);
            send(hub, format!("{}/AI{n}", self.light), cmd.clone()).await?;
            self.sent.insert(n, cmd);
        }
        Ok(())
    }

    /// What puts the lamps back, as (control, command). `now` are the moods
    /// that are active.
    fn back(&self, now: &[u64]) -> Vec<(String, String)> {
        // Set lamps mean no mood. If there is one, somebody chose it since.
        let chosen = !now.is_empty() && now != self.moods;
        if self.touched.is_empty() || chosen {
            return Vec::new();
        }
        if self.moods.is_empty() {
            let lamp =
                |n: &u8| Some((format!("{}/AI{n}", self.light), self.before.get(n)?.clone()));
            return self.touched.iter().filter_map(lamp).collect();
        }
        let mood = |(i, m): (usize, &u64)| {
            let verb = if i == 0 { "changeTo" } else { "addMood" };
            (self.light.clone(), format!("{verb}/{m}"))
        };
        self.moods.iter().enumerate().map(mood).collect()
    }
}

async fn send(hub: &Hub, uuid: String, cmd: String) -> Result<()> {
    hub.with_client(move |c| Ok(c.send_cmd(&uuid, &cmd).map(drop)?))
        .await
}

fn active_moods(hub: &Hub, light: &Value) -> Option<Vec<u64>> {
    let v = hub.value(light["states"]["activeMoods"].as_str()?)?;
    serde_json::from_str(v.as_str()?).ok()
}

/// The command that sets a lamp to what it is now.
fn state_command(hub: &Hub, sub: &Value) -> Option<String> {
    let state = |name: &str| hub.value(sub["states"][name].as_str()?);
    match sub["type"].as_str()? {
        "Switch" => Some(
            if state("active")?.as_f64()? > 0.0 {
                "on"
            } else {
                "off"
            }
            .into(),
        ),
        "Dimmer" => Some(state("position")?.as_f64()?.to_string()),
        "ColorPickerV2" => match crate::actions::parse_color(state("color")?.as_str()?).ok()? {
            Action::Color(c) => Some(c),
            _ => None,
        },
        _ => None,
    }
}

/// The command that sets a lamp of this type to a level.
fn command(typ: &str, level: Level) -> Option<String> {
    let percent = match level {
        Level::Off => 0,
        Level::On => 100,
        Level::Dim { percent } | Level::White { percent, .. } => percent,
        Level::Color { r, g, b } => r.max(g).max(b),
        Level::Raw { .. } => return None,
    };
    Some(match (typ, level) {
        ("Switch", _) => if percent > 0 { "on" } else { "off" }.into(),
        ("Dimmer", _) => percent.to_string(),
        ("ColorPickerV2", Level::Off) => "hsv(0,0,0)".into(),
        ("ColorPickerV2", Level::White { percent, kelvin }) => format!("temp({percent},{kelvin})"),
        ("ColorPickerV2", Level::Color { r, g, b }) => {
            let byte = |p: u8| (f64::from(p) * 2.55).round() as u8;
            let (h, s, v) = crate::util::rgb_to_hsv(byte(r), byte(g), byte(b));
            format!("hsv({h},{s},{v})")
        }
        ("ColorPickerV2", _) => format!("setBrightness/{percent}"),
        _ => return None,
    })
}

// ── Requests ──────────────────────────────────────────────────────────────────

/// Begin to try moods on a light.
pub async fn start(State(app): S, Path(uuid): Path<String>) -> Api {
    let light = control(&app, &uuid);
    if light["type"] != "LightControllerV2" {
        return Err(refused(anyhow!("This is not a light with moods.")));
    }
    if app.hub.risky(&light, &[&Action::On]) {
        return Err(refused(anyhow!(
            "Switching this needs a confirmation. Use the Loxone app."
        )));
    }
    let mut slot = app.trying.lock().await;
    if !app.hub.reachable() || app.saving.lock().unwrap().running {
        return Err(refused(anyhow!("The Miniserver is not connected.")));
    }
    put_back(&app.hub, &mut slot).await?;
    let t = Trying::begin(&app.hub, &light).map_err(refused)?;
    let id = t.id.clone();
    *slot = Some(t);
    tokio::spawn(watch(app.clone(), id.clone()));
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
pub struct Levels {
    levels: BTreeMap<u8, Level>,
}

/// Set the lamps, and say that the editor is still there.
pub async fn show(State(app): S, Path(id): Path<String>, Json(body): Json<Levels>) -> Api {
    for l in body.levels.values() {
        l.value().map_err(refused)?;
    }
    let mut slot = app.trying.lock().await;
    let Some(t) = slot.as_mut().filter(|t| t.id == id && !t.over) else {
        return Err(Failure(
            StatusCode::GONE,
            anyhow!("The lamps are no longer yours to try."),
        ));
    };
    t.show(&app.hub, &body.levels).await?;
    Ok(Json(json!({"ok": true})))
}

/// Put the lamps back.
pub async fn end(State(app): S, Path(id): Path<String>) -> Api {
    let mut slot = app.trying.lock().await;
    if slot.as_ref().is_some_and(|t| t.id == id) {
        put_back(&app.hub, &mut slot).await?;
    }
    Ok(Json(json!({"ok": true})))
}

/// Before a save, or the end of loxli.
pub async fn stop(app: &App) {
    let mut slot = app.trying.lock().await;
    if let Err(e) = put_back(&app.hub, &mut slot).await {
        eprintln!("loxli web: cannot put the lamps back: {e:#}");
    }
}

/// If that fails, [`watch`] tries again.
async fn put_back(hub: &Hub, slot: &mut Option<Trying>) -> Result<()> {
    let Some(t) = slot else { return Ok(()) };
    t.over = true;
    if !t.touched.is_empty() {
        tokio::time::sleep(SETTLE).await;
    }
    let light = json!({"states": hub.states_of(&t.light)});
    let now = active_moods(hub, &light).unwrap_or_default();
    for (uuid, cmd) in t.back(&now) {
        send(hub, uuid, cmd).await?;
    }
    *slot = None;
    Ok(())
}

async fn watch(app: Arc<App>, id: String) {
    loop {
        tokio::time::sleep(LOOK).await;
        let mut slot = app.trying.lock().await;
        let Some(t) = slot.as_ref().filter(|t| t.id == id) else {
            return;
        };
        let silent = t.heard.elapsed();
        if silent > GIVE_UP {
            eprintln!("loxli web: cannot put the lamps back");
            *slot = None;
            return;
        }
        if t.over || silent > SILENCE {
            // the next look tries again
            let _ = put_back(&app.hub, &mut slot).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trying(moods: &[u64]) -> Trying {
        Trying {
            id: "t".into(),
            light: "L".into(),
            lamps: BTreeMap::from([(1, "Switch".into()), (2, "Dimmer".into())]),
            moods: moods.to_vec(),
            before: BTreeMap::from([(1, "on".into()), (2, "40".into())]),
            sent: BTreeMap::new(),
            touched: BTreeSet::from([2]),
            heard: Instant::now(),
            over: false,
        }
    }

    fn back(before: &[u64], now: &[u64]) -> Vec<String> {
        let cmds = trying(before).back(now);
        cmds.into_iter().map(|(u, c)| format!("{u} {c}")).collect()
    }

    #[test]
    fn puts_back_what_was() {
        assert_eq!(back(&[3], &[]), ["L changeTo/3"]);
        assert_eq!(back(&[3, 5], &[]), ["L changeTo/3", "L addMood/5"]);
        // lamps set by hand: only those that were tried
        assert_eq!(back(&[], &[]), ["L/AI2 40"]);
        // the stream is late
        assert_eq!(back(&[3], &[3]), ["L changeTo/3"]);
    }

    #[test]
    fn leaves_what_somebody_chose_since() {
        assert!(back(&[3], &[778]).is_empty());
        assert!(back(&[], &[778]).is_empty());
        let mut t = trying(&[3]);
        t.touched.clear();
        assert!(t.back(&[]).is_empty());
    }

    #[test]
    fn says_it_as_the_lamp_understands() {
        let dim = Level::Dim { percent: 40 };
        let white = Level::White {
            percent: 40,
            kelvin: 2700,
        };
        let green = Level::Color { r: 0, g: 30, b: 0 };
        for (typ, level, want) in [
            ("Switch", Level::On, "on"),
            ("Switch", Level::Dim { percent: 0 }, "off"),
            ("Dimmer", dim, "40"),
            ("Dimmer", Level::Off, "0"),
            ("ColorPickerV2", Level::Off, "hsv(0,0,0)"),
            ("ColorPickerV2", white, "temp(40,2700)"),
            ("ColorPickerV2", green, "hsv(120,100,30)"),
            ("ColorPickerV2", dim, "setBrightness/40"),
        ] {
            assert_eq!(command(typ, level).as_deref(), Some(want));
        }
        assert_eq!(command("Dimmer", Level::Raw { value: 1 }), None);
        assert_eq!(command("Gate", Level::On), None);
    }
}
