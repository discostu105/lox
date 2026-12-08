//! The demo's house in English, with more rooms and live values, for
//! screenshots and the demo video:
//! `LOX_DEMO_HOUSE=en cargo test web::tests::demo -- --ignored`.
//!
//! The living room is a real project: the program file of [`super::project`]
//! with English titles, and English source. The other rooms exist only in the
//! structure file, with values that never change.

use super::*;
use loxone_client::stream::StateEvent;

const LIGHTS: &str = "page \"Lighting\"

extern light = LightController2(title: \"Lighting\")

# what we use in the evening
moods evening
\t\"Bright\": all on, AQ2 rgb(100, 100, 100)
\t\"Reading\": AQ1 on, AQ2 rgb(100, 90, 70) # bright
\t\"Evening\": AQ2 rgb(100, 60, 20)
\t\"Movie\": AQ2 rgb(0, 0, 15)
end

light.moods = evening
";

const BLINDS: &str = r#"page "Blinds" (room: "Living room")

extern key1 = TreeSensor(uuid: "218a0c71-0280-513d-ffffed57184a04d2")
extern key3 = TreeSensor(uuid: "218a0c71-0280-5145-ffffed57184a04d2")
extern key4 = TreeSensor(uuid: "218a0c71-0280-5149-ffffed57184a04d2")

template Blind(title: string, direction: number, open: input, close: input) -> (Q: jal.Position)
	jal = AutoJalousie(
		"{title}",
		TriggerUp: open,
		TriggerDown: close,
		Dir: direction,
		OpenTime: 45s,
		CloseTime: 45s,
		AutoShadeEnd: 1,
		AutoShadeMode: 1,
		Sun: on,
	)
end

blind_south = Blind(title: "Blind South", direction: 180, open: key3.Q) # the big window
blind_west = Blind(title: "Blind West", direction: 270, open: [key3.Q, key4.Q])

reading_lamp = PushButton("Reading lamp", Toggle: key1.Q)
door_opener = PushButton("Door opener")
released = Not(In: key4.Q)

# only for the weekend
rule evenings "Reading lamp in the evening"
	active
	when weekday weekend
	when time 19:30
	then light on
end

timer = DayTimer("Christmas lights")

schedule advent
	weekdays 06:00-07:30, 17:00-22:30
	weekend 08:00-23:00
end

timer.schedule = advent
"#;

/// Titles of the program file: German, English.
const TITLES: &[(&str, &str)] = &[
    ("Licht Wohnzimmer", "Lighting"),
    ("Wohnzimmer", "Living room"),
    ("Deckenlicht", "Ceiling light"),
    ("LED-Streifen", "LED strip"),
    ("Taster Wohnzimmer", "Wall switch"),
    ("Präsenzmelder Wohnzimmer", "Presence sensor"),
    ("Taste links unten", "Key bottom left"),
    ("Taste rechts unten", "Key bottom right"),
    ("Bewegung", "Motion"),
    ("Präsenz", "Presence"),
    ("Helligkeit", "Brightness"),
    ("Temperatur", "Temperature"),
    ("Beleuchtung", "Lights"),
    ("Beschattung", "Shading"),
    ("Küche", "Kitchen"),
    ("Schlafzimmer", "Bedroom"),
    ("Arbeitszimmer", "Office"),
    ("Garten", "Garden"),
    ("Technikraum", "Utility"),
    // operating modes
    ("Abwesend", "Away"),
    ("Anwesenheitssimulation", "Presence simulation"),
    ("Erhöhter Wärmebedarf", "More heating"),
    ("Feiertag", "Holiday"),
    ("Freier Tag/Schulferien", "Day off"),
    ("Haus im Tiefschlaf", "Deep sleep"),
    ("Heizperiode", "Heating season"),
    ("Kühlperiode", "Cooling season"),
    ("Urlaub", "Vacation"),
    ("Montag", "Monday"),
    ("Dienstag", "Tuesday"),
    ("Mittwoch", "Wednesday"),
    ("Donnerstag", "Thursday"),
    ("Freitag", "Friday"),
    ("Samstag", "Saturday"),
    ("Sonntag", "Sunday"),
];

/// The moods of the lighting controller: German, English.
const MOODS: &[(&str, &str)] = &[
    ("Viel Licht", "Bright"),
    ("Lesen", "Reading"),
    ("Abendlicht", "Evening"),
    ("Kino", "Movie"),
    ("Aus", "Off"),
];

fn translated(xml: String) -> String {
    let xml = TITLES.iter().fold(xml, |xml, (de, en)| {
        xml.replace(&format!("Title=\"{de}\""), &format!("Title=\"{en}\""))
    });
    MOODS.iter().fold(xml, |xml, (de, en)| {
        xml.replace(
            &format!("<LightsceneC Name=\"{de}\""),
            &format!("<LightsceneC Name=\"{en}\""),
        )
    })
}

/// The rooms that are only in the structure file: name, then per control its
/// name, type, format, and states with their values.
type Extra = (
    &'static str,
    &'static str,
    &'static str,
    &'static [(&'static str, f64)],
);
const ROOMS: &[(&str, &[Extra])] = &[
    (
        "Kitchen",
        &[
            ("Ceiling", "Dimmer", "", &[("position", 80.0)]),
            ("Under-cabinet light", "Switch", "", &[("active", 1.0)]),
            (
                "Blind",
                "Jalousie",
                "",
                &[("position", 0.0), ("up", 0.0), ("down", 0.0)],
            ),
            (
                "Temperature",
                "InfoOnlyAnalog",
                "%.1f°C",
                &[("value", 21.4)],
            ),
        ],
    ),
    (
        "Bedroom",
        &[
            ("Bedside lamp", "Dimmer", "", &[("position", 0.0)]),
            (
                "Blind",
                "Jalousie",
                "",
                &[("position", 1.0), ("up", 0.0), ("down", 0.0)],
            ),
            (
                "Room climate",
                "IRoomControllerV2",
                "",
                &[("tempActual", 19.8)],
            ),
        ],
    ),
    (
        "Office",
        &[
            ("Desk lamp", "Dimmer", "", &[("position", 60.0)]),
            (
                "Temperature",
                "InfoOnlyAnalog",
                "%.1f°C",
                &[("value", 22.9)],
            ),
            ("CO2", "InfoOnlyAnalog", "%.0f ppm", &[("value", 640.0)]),
        ],
    ),
    (
        "Garden",
        &[
            ("Terrace light", "Switch", "", &[("active", 0.0)]),
            (
                "Outside temperature",
                "InfoOnlyAnalog",
                "%.1f°C",
                &[("value", 18.2)],
            ),
        ],
    ),
    (
        "Utility",
        &[
            ("PV", "Meter", "%.2f kW", &[("actual", 5.42)]),
            ("Grid", "Meter", "%.2f kW", &[("actual", -2.1)]),
            ("Heat pump", "Meter", "%.2f kW", &[("actual", 1.9)]),
        ],
    ),
];

/// The structure file and the values of its states.
fn structure(uuids: &HashMap<String, String>) -> (Value, Vec<StateEvent>) {
    let mut st = json!({
        "lastModified": "2026-01-01 00:00:00",
        "msInfo": {"msName": "Demo House"},
        "rooms": {"r1": {"name": "Living room"}},
        "controls": {LIGHT: {
            "name": "Lighting", "type": "LightControllerV2", "room": "r1",
            "states": {"activeMoods": "s1", "moodList": "s2"},
            "details": {"hasHistory": 20},
        }}
    });
    let mut values = Vec::new();
    let mut add = |st: &mut Value, uuid: &str, room: &str, c: &Extra| {
        let (name, kind, format, states) = c;
        let mut ids = serde_json::Map::new();
        for (state, value) in states.iter() {
            let id = format!("{uuid}/{state}");
            values.push(StateEvent::ValueState {
                uuid: id.clone(),
                value: *value,
            });
            ids.insert(state.to_string(), id.into());
        }
        st["controls"][uuid] = json!({
            "name": name, "type": kind, "room": room, "states": ids,
            "details": {"format": format},
        });
    };
    const LIVING: &[(&str, Extra)] = &[
        (
            "blind_south_jal",
            (
                "Blind South",
                "Jalousie",
                "",
                &[("position", 0.33), ("up", 0.0), ("down", 0.0)],
            ),
        ),
        (
            "blind_west_jal",
            (
                "Blind West",
                "Jalousie",
                "",
                &[("position", 0.0), ("up", 0.0), ("down", 0.0)],
            ),
        ),
        (
            "reading_lamp",
            ("Reading lamp", "Switch", "", &[("active", 1.0)]),
        ),
        (
            "door_opener",
            ("Door opener", "Switch", "", &[("active", 0.0)]),
        ),
    ];
    for (slug, c) in LIVING {
        add(&mut st, &uuids[*slug], "r1", c);
    }
    for (n, (room, controls)) in ROOMS.iter().enumerate() {
        let id = format!("r{}", n + 2);
        st["rooms"][&id] = json!({"name": room});
        for (i, c) in controls.iter().enumerate() {
            add(
                &mut st,
                &format!("0e{:06x}-0000-0000-ffff{:012x}", n + 2, i + 1),
                &id,
                c,
            );
        }
    }
    (st, values)
}

/// What switched lately, as the Miniserver would have told it.
fn activity(uuids: &HashMap<String, String>) -> String {
    let now = chrono::Utc::now().timestamp();
    [
        (LIGHT, 95 * 60, "Mood Bright", "Key bottom left", "device"),
        (LIGHT, 41 * 60, "Mood Reading", "Motion", "device"),
        (
            &uuids["reading_lamp"],
            38 * 60,
            "On",
            "Reading lamp in the evening",
            "rule",
        ),
        (
            &uuids["blind_south_jal"],
            12 * 60,
            "Moved to 33%",
            "Sun",
            "logic",
        ),
    ]
    .iter()
    .map(|(control, ago, what, trigger, kind)| {
        json!({
            "control": control, "ts": now - ago, "what": what,
            "trigger": trigger, "triggerType": kind,
        })
        .to_string()
            + "\n"
    })
    .collect()
}

pub async fn house(
    listen: &str,
    dir: tempfile::TempDir,
    ai: Option<super::super::ai::Assistant>,
) -> House {
    let file = project_of(dir.path(), "lighting.loxl", LIGHTS, translated);
    let root = file.parent().unwrap();
    let titles = ["Blind South", "Blind West", "Reading lamp", "Door opener"];
    let uuids = extend_with(root, "blinds.loxl", BLINDS, "Only in the app", titles);
    let (structure, values) = structure(&uuids);
    // what the pages read when they ask why something switched
    std::fs::write(dir.path().join("activity.jsonl"), activity(&uuids)).unwrap();
    std::fs::create_dir_all(dir.path().join("cache")).unwrap();
    std::fs::copy(
        root.join("base.Loxone"),
        dir.path().join("cache/config.Loxone"),
    )
    .unwrap();
    let mut h = house_at(
        listen,
        Duration::from_secs(1),
        dir,
        file,
        Some(structure),
        ai,
    )
    .await;
    h.uuids = uuids;
    let moods = r#"[{"id":777,"name":"Bright"},{"id":1,"name":"Reading"},{"id":778,"name":"Off"}]"#;
    h.hub.apply(
        values
            .into_iter()
            .chain([StateEvent::TextState {
                uuid: "s2".into(),
                icon_uuid: String::new(),
                text: moods.into(),
            }])
            .collect(),
    );
    hub::tests::online(&h.hub);
    h
}
