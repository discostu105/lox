//! Switching things at once, for the assistant. Nobody confirms it, so only
//! what is harmless can be switched: the types in [`action`], and of those
//! nothing that may open a door or run a machine.

use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::outside;
use super::tools::{Answer, Turn, answer, args, same, text};
use crate::actions::{self, Action, MoodCmd, Risk, RiskTarget, ThermoCmd};

/// Until the new values are here.
const SETTLE: Duration = Duration::from_millis(1500);
/// The mood of a light with everything on
const MOOD_ON: u64 = 777;
const TEMPERATURE: std::ops::RangeInclusive<f64> = 10.0..=28.0;

pub fn schema() -> Value {
    json!({
        "id": {"type": "string", "description": "Id or exact name, from `house`"},
        "lamp": {"type": "string", "description": "Only this lamp of a light: its name, as `control` lists it first"},
        "action": {
            "type": "string",
            "enum": ["on", "off", "press", "mood", "brightness", "color", "up", "down", "stop", "shade", "position", "temperature"],
            "description": "Lights: mood, on, off. Their lamps: on, off, brightness or color. Blinds: up, down, stop, shade, position. Switches: on, off. Push buttons: press. Room controllers: temperature",
        },
        "value": {"type": "string", "description": "The name of the mood, the brightness (0 to 100), the position (0 to 100, 100 is closed), the temperature in °C, or the color: #RRGGBB, or white as temp(brightness,kelvin)"},
    })
}

pub fn run(t: &mut Turn, v: Value) -> Result<Answer> {
    #[derive(Deserialize)]
    struct A {
        id: String,
        lamp: Option<String>,
        action: String,
        value: Option<Value>,
    }
    let a: A = args(v)?;
    let value = match a.value {
        Some(Value::String(s)) => s,
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    t.look_again();
    if t.house["restarting"] == true {
        bail!("The Miniserver is restarting. Tell the user to ask again in a minute.");
    }
    let c = t.find(&a.id)?;
    let lamp = match a.lamp.filter(|l| !l.trim().is_empty()) {
        Some(l) => Some(lamp(&c, &l)?),
        None => None,
    };
    let part = lamp.as_ref().unwrap_or(&c);
    let (typ, name) = (text(&part["type"]), text(&part["name"]));
    let moods = &t.house["values"][text(&part["states"]["moodList"])];
    let action = action(typ, &a.action, value.trim(), text(moods))?;
    refuse_risky(t, &c, &action)?;

    t.switched.store(true, Ordering::Relaxed);
    let (uuid, label, send) = (
        text(&part["uuid"]).to_string(),
        name.to_string(),
        action.clone(),
    );
    t.with_miniserver(move |lox| crate::blind::send(lox, &uuid, &label, &send))?;
    std::thread::sleep(SETTLE);
    t.look_again();

    let mut step = format!("Switched {}", text(&c["name"]));
    if lamp.is_some() {
        step.push_str(&format!(", {name}"));
    }
    step.push_str(&format!(": {}", a.action));
    if !value.trim().is_empty() {
        step.push_str(&format!(" {}", value.trim()));
    }
    let now = t.now(part).join(", ");
    answer(
        step,
        t.safe(&format!(
            "Done. {name} now: {now}\nIt may still be on its way."
        )),
    )
}

/// A lamp of a light, by name or id.
fn lamp(c: &Value, name: &str) -> Result<Value> {
    let subs = || c["subs"].as_array().into_iter().flatten();
    let found: Vec<&Value> = subs()
        .filter(|s| s["uuid"] == name.trim() || same(text(&s["name"]), name))
        .collect();
    match found[..] {
        [one] => Ok(one.clone()),
        _ => {
            let all: Vec<String> = subs()
                .map(|s| format!("{} (id {})", text(&s["name"]), text(&s["uuid"])))
                .collect();
            bail!(
                "Not exactly one lamp is called {name:?}. There are: {}",
                all.join(", ")
            )
        }
    }
}

/// What the model wants, if a thing of this type can do it. `moods` is the
/// mood list of a light, as the Miniserver has it.
fn action(typ: &str, what: &str, value: &str, moods: &str) -> Result<Action> {
    let number = || {
        let v = value.trim_end_matches(['%', '°', 'C', ' ']);
        (v.replace(',', ".").parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .ok_or_else(|| anyhow!("{what} needs a number as its value."))
    };
    Ok(match (typ, what) {
        ("LightControllerV2", "off") => Action::Mood(MoodCmd::Off),
        ("LightControllerV2", "on" | "mood") => {
            let list = actions::parse_mood_list(moods).unwrap_or_default();
            let found = list.iter().find(|m| match what {
                "on" => m.id == MOOD_ON,
                _ => same(&m.name, value),
            });
            match found.and_then(|m| u32::try_from(m.id).ok()) {
                Some(id) => Action::Mood(MoodCmd::Set(id)),
                None => {
                    let names: Vec<&str> = list.iter().map(|m| m.name.as_str()).collect();
                    bail!(
                        "The light has no such mood. It has: {}. A mood that is only in the draft works after the user saved it.",
                        names.join(", ")
                    )
                }
            }
        }
        ("Switch" | "TimedSwitch" | "Dimmer", "on") => Action::On,
        ("Switch" | "TimedSwitch" | "Dimmer", "off") => Action::Off,
        ("Pushbutton", "press") => Action::Pulse,
        ("Dimmer", "brightness") => actions::parse_dim(number()?)?,
        ("ColorPickerV2", "off") => actions::parse_color("hsv(0,0,0)")?,
        ("ColorPickerV2", "color") => actions::parse_color(value)?,
        ("Jalousie" | "CentralJalousie", "up" | "down" | "stop" | "shade") => {
            actions::parse_blind(what, None)?
        }
        ("Jalousie", "position") => actions::parse_blind(what, Some(number()?))?,
        ("IRoomControllerV2", "temperature") => {
            let v = number()?;
            if !TEMPERATURE.contains(&v) {
                bail!("The temperature must be between 10 and 28 °C.");
            }
            Action::Thermostat(ThermoCmd::ComfortTemp(v))
        }
        _ => bail!(
            "You cannot do {what:?} with something of the type {typ}. You can switch lights and their lamps, blinds, switches, push buttons and the temperature of a room."
        ),
    })
}

/// `c` is the thing in the app, also for one of its lamps.
fn refuse_risky(t: &Turn, c: &Value, action: &Action) -> Result<()> {
    let (uuid, typ, name) = (text(&c["uuid"]), text(&c["type"]), text(&c["name"]));
    let icons = t.icons(uuid);
    let target = RiskTarget {
        typ,
        icon: icons.icon.as_deref(),
        cat_icon: icons.cat_icon.as_deref(),
        is_secured: icons.secured,
        listed: t.needs_confirmation(uuid, name, t.room_name(c)),
    };
    // `On` stands for anything that a door opener could understand
    let risky = [action, &Action::On]
        .iter()
        .any(|a| a.risk_on(&target) == Risk::Confirm);
    // anything can be behind a plain switch; a blind at a door is a blind
    let plain = matches!(typ, "Switch" | "TimedSwitch" | "Pushbutton");
    if risky || plain && (outside::careful(name) || cover(name)) {
        bail!(
            "You cannot switch this: it may be a door, an alarm, a pump, the heating or the like. Tell the user to do it in the Loxone app."
        );
    }
    Ok(())
}

/// The cover of a pool: somebody may be in it.
fn cover(name: &str) -> bool {
    let name = name.to_lowercase();
    name.contains("abdeckung") || name.contains("cover")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOODS: &str = r#"[{"id":777,"name":"Hell"},{"id":3,"name":"Gedimmt"}]"#;

    fn sent(typ: &str, what: &str, value: &str) -> String {
        match action(typ, what, value, MOODS) {
            Ok(a) => a.commands().join(" "),
            Err(e) => format!("{e:#}"),
        }
    }

    #[test]
    fn sends_what_fits_the_type() {
        for (typ, what, value, want) in [
            ("LightControllerV2", "mood", "gedimmt", "changeTo/3"),
            ("LightControllerV2", "on", "", "changeTo/777"),
            ("LightControllerV2", "off", "", "changeTo/778"),
            ("Switch", "on", "", "on"),
            ("Pushbutton", "press", "", "pulse"),
            ("Dimmer", "brightness", "40%", "40"),
            ("ColorPickerV2", "color", "temp(40, 2700)", "temp(40,2700)"),
            ("Jalousie", "position", "30", "manualPosition/30.0000"),
            ("CentralJalousie", "down", "", "FullDown"),
            (
                "IRoomControllerV2",
                "temperature",
                "21,5 °C",
                "setComfortTemperature/21.5",
            ),
        ] {
            assert_eq!(sent(typ, what, value), want);
        }
    }

    #[test]
    fn refuses_the_rest() {
        assert!(sent("LightControllerV2", "mood", "Kino").contains("Gedimmt, Hell"));
        for typ in ["Gate", "Alarm", "NfcCodeTouch", "IntercomV2", "Irrigation"] {
            assert!(sent(typ, "on", "").contains("cannot"), "{typ}");
        }
        assert!(sent("IRoomControllerV2", "temperature", "35").contains("between"));
        assert!(sent("Jalousie", "position", "NaN").contains("number"));
        assert!(sent("Dimmer", "brightness", "140").contains("0-100"));
        assert!(cover("Taster Pool Abdeckung Auf"));
    }
}
