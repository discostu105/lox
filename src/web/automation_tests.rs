use super::tests::{EXTRA, House, LIGHT, build};
use super::*;

async fn start() -> House {
    build("127.0.0.1:0", Duration::ZERO, true).await
}

impl House {
    async fn ok(&self, method: &str, path: &str, body: Value) {
        let (status, e) = self.send(method, path, Some(body)).await;
        assert_eq!(status, 200, "{method} {path}: {e}");
    }

    async fn refuses(&self, method: &str, path: &str, body: Value, why: &str) {
        let (status, e) = self.send(method, path, Some(body)).await;
        assert_eq!(status, 422, "{method} {path}: {e}");
        assert!(e["error"].as_str().unwrap().contains(why), "{e}");
    }

    async fn setting(&self, slug: &str, key: &str) -> Value {
        let v = self.get(&format!("settings/{}", self.uuids[slug])).await;
        (v["settings"].as_array().unwrap().iter())
            .find(|s| s["key"] == key)
            .unwrap()
            .clone()
    }

    async fn text(&self) -> String {
        let d = self.get("draft").await;
        (d["files"]["rollos.loxl"]["after"].as_str())
            .unwrap_or(EXTRA)
            .to_string()
    }

    async fn store(&self, confirmed: bool) -> Value {
        self.ok("POST", "save", json!({"confirmed": confirmed}))
            .await;
        self.saved().await
    }

    async fn undo(&self) -> Value {
        let commit = self.get("saves").await[0]["commit"].clone();
        let path = format!("saves/{}/undo", commit.as_str().unwrap());
        let (status, e) = self.send("POST", &path, None).await;
        assert_eq!(status, 200, "{e}");
        self.saved().await
    }

    async fn rules(&self) -> Vec<Value> {
        self.get("automations").await["rules"]
            .as_array()
            .unwrap()
            .clone()
    }
}

#[tokio::test]
async fn one_blind_gets_its_own_value() {
    let h = start().await;
    let s = h.setting("rollo_sued_jal", "AutoShadeEnd").await;
    assert_eq!((&s["value"], &s["shared"]), (&json!(1.0), &json!(2)));
    let path = format!("settings/{}", h.uuids["rollo_sued_jal"]);
    let edits = json!([
        {"key": "AutoShadeEnd", "value": 2},
        {"key": "OpenTime", "value": 50},
        {"key": "SunriseOffset", "value": 15},
        {"key": "Dir", "value": 170},
        {"key": "Sun", "value": 0},
    ]);
    h.ok("PUT", &path, edits).await;
    let t = h.text().await;
    for line in [
        "auto_shade_end: number = 1",
        "open_time: duration = 45s",
        "\t\tAutoShadeEnd: auto_shade_end,",
        "rollo_sued.jal.SunriseOffset = 15min",
    ] {
        assert!(t.contains(line), "{line}\n{t}");
    }
    assert_eq!(
        h.setting("rollo_sued_jal", "AutoShadeEnd").await["value"],
        2.0
    );
    assert_eq!(
        h.setting("rollo_west_jal", "AutoShadeEnd").await["value"],
        1.0
    );
    assert_eq!(h.setting("rollo_west_jal", "OpenTime").await["value"], 45.0);
    // in words
    let d = h.get("draft").await;
    assert_eq!(d["changes"]["other"], json!([]), "{d}");
    let g = &d["changes"]["groups"][0];
    assert_eq!(g["title"], "Rollo Süd");
    let lines = g["lines"].to_string();
    assert!(
        lines.contains("When the sun is gone: open → close"),
        "{lines}"
    );
    assert!(lines.contains("The window faces: 180° → 170°"), "{lines}");
    // again, and there is nothing to move any more
    h.ok("PUT", &path, json!([{"key": "SunriseOffset", "value": 20}]))
        .await;
    assert!(
        h.text()
            .await
            .contains("rollo_sued.jal.SunriseOffset = 20min")
    );
    assert_eq!(h.get("draft").await["delicate"], json!([]));
    let s = h.store(false).await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let s = h.undo().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    assert_eq!(h.setting("rollo_sued_jal", "Dir").await["value"], 180.0);
    assert_eq!(h.setting("rollo_sued_jal", "OpenTime").await["value"], 45.0);
    assert_eq!(h.setting("rollo_sued_jal", "Sun").await["value"], 1.0);
}

#[tokio::test]
async fn all_blinds_change_together() {
    let h = start().await;
    let path = format!("settings/{}", h.uuids["rollo_sued_jal"]);
    h.ok(
        "PUT",
        &path,
        json!([{"key": "AutoShadeEnd", "value": 2, "all": true}, {"key": "SunsetOffset", "value": -15, "all": true}]),
    )
    .await;
    let t = h.text().await;
    assert!(t.contains("\t\tAutoShadeEnd: 2,"), "{t}");
    assert!(t.contains("\t\tSunsetOffset: -15min,"), "{t}");
    assert_eq!(
        h.setting("rollo_west_jal", "SunsetOffset").await["value"],
        -15.0
    );
    let g = h.get("draft").await["changes"]["groups"].clone();
    assert_eq!(g.as_array().unwrap().len(), 2, "{g}");
}

#[tokio::test]
async fn a_light_gets_its_motion_settings() {
    let h = start().await;
    let path = format!("settings/{LIGHT}");
    h.ok("PUT", &path, json!([{"key": "MotionExtend", "value": 120}]))
        .await;
    let d = h.get("draft").await;
    let g = &d["changes"]["groups"][0];
    assert!(g["lines"][0].as_str().unwrap().ends_with("→ 2 min"), "{d}");
    assert_eq!(d["changes"]["other"], json!([]), "{d}");
}

#[tokio::test]
async fn refuses_settings_that_make_no_sense() {
    let h = start().await;
    let path = format!("settings/{}", h.uuids["rollo_sued_jal"]);
    h.refuses(
        "PUT",
        &path,
        json!([{"key": "OpenTime", "value": 5000}]),
        "is not between",
    )
    .await;
    h.refuses(
        "PUT",
        &path,
        json!([{"key": "Nope", "value": 1}]),
        "no setting",
    )
    .await;
    assert_eq!(h.get("draft").await["files"], json!({}));
}

fn evening() -> Value {
    json!({
        "title": "Rollos am Abend", "active": true,
        "groups": [
            [{"kind": "sun", "what": "sunset"}, {"kind": "weekday", "days": ["mon", "tue", "wed", "thu", "fri"]}],
            [{"kind": "weather", "field": "sunshine", "op": "is", "value": 1.0}],
        ],
        "then": [],
    })
}

#[tokio::test]
async fn shows_the_automations() {
    let h = start().await;
    let v = h.get("automations").await;
    let own = &v["rules"][0];
    assert_eq!(own["id"], "abends");
    assert_eq!(
        own["groups"],
        json!([[{"kind": "weekday", "days": ["sat", "sun"]}, {"kind": "time", "at": 1170}]])
    );
    assert_eq!(
        own["then"],
        json!([{"kind": "control", "target": LIGHT, "command": "on"}])
    );
    let app = &v["rules"][1];
    assert_eq!(
        (&app["id"], &app["title"]),
        (&Value::Null, &json!("Nur in der App"))
    );
    assert_eq!(app["groups"], json!([[{"kind": "time", "at": 540}]]));
    assert_eq!(v["schedules"][0]["timers"], json!(["Weihnachtslicht"]));
    assert_eq!(v["schedules"][0]["lines"][1]["days"], json!(["weekend"]));
    let light = (v["targets"].as_array().unwrap().iter())
        .find(|t| t["uuid"] == LIGHT)
        .unwrap();
    assert!(light["commands"].to_string().contains("Lesen"), "{light}");
}

#[tokio::test]
async fn an_automation_comes_changes_and_goes() {
    let h = start().await;
    let mut new = evening();
    new["then"] = json!([
        {"kind": "control", "target": h.uuids["rollo_sued_jal"], "command": "fulldown"},
        {"kind": "wait", "seconds": 30},
        {"kind": "control", "target": LIGHT, "command": "changeTo/1"},
        {"kind": "notify", "subject": "Abend \"da\"", "text": "Rollos zu"},
    ]);
    h.ok("POST", "automations", new.clone()).await;
    let t = h.text().await;
    for line in [
        "rule rollos_am_abend \"Rollos am Abend\"\n\tactive\n\twhen sunset\n\twhen weekday weekdays\n\tor\n\twhen weather sunshine == on\n",
        "\tthen rollo_sued.jal fulldown\n\tthen wait 30s\n\tthen licht \"changeTo/1\"\n",
    ] {
        assert!(t.contains(line), "{line}\n{t}");
    }
    let d = h.get("draft").await;
    assert_eq!(d["changes"]["other"], json!([]), "{d}");
    assert_eq!(d["delicate"], json!([]));
    let lines = &d["changes"]["groups"][0]["lines"];
    assert_eq!(lines[1], "When: at sunset and weekdays, or the sun shines");
    assert!(
        lines[2]
            .as_str()
            .unwrap()
            .contains("Rollo Süd: close, wait 30 s"),
        "{lines}"
    );
    assert_eq!(h.get("draft").await["delicate"], json!([]));
    let s = h.store(false).await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let r = h.rules().await;
    let rule = r.iter().find(|r| r["id"] == "rollos_am_abend").unwrap();
    assert_eq!(rule["groups"], new["groups"]);
    assert_eq!(rule["then"], new["then"]);

    // changed and undone
    new["active"] = json!(false);
    new["title"] = json!("Abend");
    h.ok("PUT", "automations/rollos_am_abend", new.clone())
        .await;
    let d = h.get("draft").await;
    assert_eq!(
        d["changes"]["groups"][0]["lines"],
        json!(["Renamed from \"Rollos am Abend\"", "Switched off"]),
        "{d}"
    );
    assert_eq!(h.get("draft").await["delicate"], json!([]));
    assert_eq!(h.store(false).await["error"], Value::Null);
    assert_eq!(h.undo().await["error"], Value::Null);
    let r = h.rules().await;
    assert!(
        r.iter()
            .any(|r| r["title"] == "Rollos am Abend" && r["active"] == true)
    );

    // deleted, and back
    let (status, e) = h.send("DELETE", "automations/rollos_am_abend", None).await;
    assert_eq!(status, 200, "{e}");
    let d = h.get("draft").await;
    assert_eq!(
        d["changes"]["groups"][0]["lines"],
        json!(["Deleted"]),
        "{d}"
    );
    assert_eq!(h.get("draft").await["delicate"], json!([]));
    let s = h.store(false).await;
    assert_eq!(s["error"], Value::Null, "{s}");
    assert_eq!(h.rules().await.len(), 2);
    let s = h.undo().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    assert_eq!(h.rules().await.len(), 3);
}

#[tokio::test]
async fn one_that_was_never_saved_just_goes() {
    let h = start().await;
    let mut new = evening();
    new["then"] = json!([{"kind": "control", "target": LIGHT, "command": "reset"}]);
    h.ok("POST", "automations", new).await;
    let (status, e) = h.send("DELETE", "automations/rollos_am_abend", None).await;
    assert_eq!(status, 200, "{e}");
    assert!(!h.text().await.contains("rollos_am_abend"));
}

#[tokio::test]
async fn refuses_automations_that_make_no_sense() {
    let h = start().await;
    let mut r = evening();
    h.refuses("POST", "automations", r.clone(), "what shall happen")
        .await;
    r["then"] = json!([{"kind": "control", "target": LIGHT, "command": "explode"}]);
    h.refuses("POST", "automations", r.clone(), "cannot do that")
        .await;
    r["then"] = json!([{"kind": "control", "target": LIGHT, "command": "on"}]);
    r["groups"] = json!([[]]);
    h.refuses("POST", "automations", r.clone(), "when it shall happen")
        .await;
    r["groups"] = json!([[{"kind": "other", "text": "day == 1"}]]);
    h.refuses("POST", "automations", r.clone(), "was not in")
        .await;
    r["groups"] = evening()["groups"].clone();
    r["title"] = json!("Nur in der App");
    h.refuses("POST", "automations", r.clone(), "already is")
        .await;
    h.refuses("PUT", "automations/nope", r, "already is").await;
    assert_eq!(h.get("draft").await["files"], json!({}));
}

#[tokio::test]
async fn an_automation_for_a_door_needs_a_yes() {
    let h = start().await;
    let mut r = evening();
    r["then"] = json!([{"kind": "control", "target": h.uuids["oeffner"], "command": "on"}]);
    h.ok("POST", "automations", r).await;
    h.refuses("POST", "save", json!({"confirmed": false}), "confirmation")
        .await;
    assert_eq!(h.store(true).await["error"], Value::Null);
}

#[tokio::test]
async fn a_schedule_gets_other_times() {
    let h = start().await;
    let lines = json!([
        {"days": ["weekdays"], "times": [{"from": 400, "to": 450}]},
        {"days": ["sat"], "times": []},
        {"days": ["sun"], "times": [{"from": 1000, "to": 1440}]},
    ]);
    h.ok("PUT", "schedules/advent", lines).await;
    let t = h.text().await;
    assert!(
        t.contains("\tweekdays 06:40-07:30\n\tsat off\n\tsun 16:40-24:00\n"),
        "{t}"
    );
    let d = h.get("draft").await;
    assert_eq!(d["changes"]["other"], json!([]), "{d}");
    assert_eq!(d["changes"]["groups"][0]["title"], "Weihnachtslicht");
    let bad = json!([{"days": ["mon"], "times": [{"from": 500, "to": 400}]}]);
    h.refuses("PUT", "schedules/advent", bad, "must end after")
        .await;
    let bad =
        json!([{"days": ["mon"], "times": [{"from": 100, "to": 400}, {"from": 300, "to": 500}]}]);
    h.refuses("PUT", "schedules/advent", bad, "").await;
}

/// Tries the settings and automations of a real project: LOX_PROJECT is its
/// lox.toml.
#[test]
#[ignore]
fn every_setting_of_a_project() {
    use rules::{Cond, Do, RuleEdit};
    let file = PathBuf::from(std::env::var("LOX_PROJECT").unwrap());
    let show = std::env::var("LOX_SHOW").is_ok();
    let open = || Workspace::open(&file, &Draft::default()).unwrap();
    let ws = open();
    let c = ws.compile().unwrap();
    let source = Some((&ws, &*c));
    let names = HashMap::new();
    let mut tried: HashMap<String, (u32, u32)> = HashMap::new();
    let mut count = |what: String, r: Result<()>| {
        let n = tried.entry(what.clone()).or_default();
        match r {
            Ok(()) => n.0 += 1,
            Err(e) => {
                n.1 += 1;
                if show {
                    println!("refused {what}: {e:#}");
                }
            }
        }
    };
    for o in c.doc.objects() {
        let key = match o.block_type.as_str() {
            "AutoJalousie" => "SunriseOffset",
            "LightController2" => "MotionExtend",
            "PulseAt" => "At",
            _ => continue,
        };
        let v = settings::view(&c.doc, source, &o.uuid, &names).unwrap();
        let s = json!(v.settings);
        let s = (s.as_array().unwrap().iter())
            .find(|s| s["key"] == key)
            .unwrap();
        if s["connected"] == true {
            count(format!("{key}: connected"), Ok(()));
            continue;
        }
        let shared = s["shared"].as_u64().unwrap();
        for all in [false, true] {
            if all && shared == 1 {
                continue;
            }
            let edit = settings::SettingEdit {
                key: key.into(),
                value: 47.0,
                all,
            };
            let mut ws = open();
            count(
                format!("{key}, {} of {shared}", if all { "all" } else { "one" }),
                settings::edit(&mut ws, &c, &o.uuid, &[edit]),
            );
        }
    }
    let v = rules::view(&c.doc, source, &names).unwrap();
    println!(
        "{} rules, {} in the source, {} unclear; {} schedules, {} timers, {} pulses, {} modes, {} targets",
        v.rules.len(),
        v.rules.iter().filter(|r| r.id.is_some()).count(),
        v.rules.iter().filter(|r| r.unclear.is_some()).count(),
        v.schedules.len(),
        v.timers.len(),
        v.pulses.len(),
        v.modes.len(),
        v.targets.len(),
    );
    for r in v.rules.iter().filter(|r| r.id.is_some()) {
        let e = RuleEdit {
            title: r.title.clone(),
            active: !r.active,
            groups: r.groups.clone(),
            then: r.then.clone(),
        };
        let id = r.id.as_deref();
        let mut ws = open();
        count("switch a rule".into(), rules::edit(&mut ws, &c, id, &e));
        let mut ws = open();
        count(
            "delete a rule".into(),
            rules::delete(&mut ws, &c, id.unwrap()),
        );
    }
    for t in &v.targets {
        let Some(x) = t.commands.last() else {
            continue;
        };
        let e = RuleEdit {
            title: "loxli test".into(),
            active: true,
            groups: vec![vec![Cond::Sun {
                what: "dusk".into(),
            }]],
            then: vec![Do::Control {
                target: t.uuid.clone(),
                command: x.id.clone(),
            }],
        };
        let mut ws = open();
        count(
            format!("new rule for a {}", t.kind),
            rules::edit(&mut ws, &c, None, &e),
        );
    }
    for s in &v.schedules {
        let mut ws = open();
        count(
            "schedule".into(),
            rules::edit_schedule(&mut ws, &c, &s.id, &s.lines[..0]),
        );
    }
    let mut all: Vec<_> = tried.into_iter().collect();
    all.sort();
    for (what, (ok, refused)) in all {
        println!("{what}: {ok} done, {refused} refused");
    }
}

#[tokio::test]
async fn what_is_not_saved_yet_stays_the_same_thing() {
    let h = start().await;
    let mut new = evening();
    new["then"] = json!([{"kind": "control", "target": LIGHT, "command": "reset"}]);
    h.ok("POST", "automations", new.clone()).await;
    let blind = format!("settings/{}", h.uuids["rollo_sued_jal"]);
    // the UUIDs of new things hold the second they are made in
    let later = || tokio::time::sleep(Duration::from_millis(1100));
    later().await;
    new["title"] = json!("A");
    h.ok("POST", "automations", new.clone()).await;
    later().await;
    h.ok("PUT", &blind, json!([{"key": "Dir", "value": 100}]))
        .await;
    later().await;
    let key = "switches/218a0c71-0280-5145-ffffed57184a04d2";
    h.ok("PUT", key, json!([])).await;
    later().await;
    let (status, e) = h.send("DELETE", "automations/a", None).await;
    assert_eq!(status, 200, "{e}");
    assert_eq!(h.rules().await.len(), 3);
}
