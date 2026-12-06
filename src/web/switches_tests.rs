use super::tests::{House, LIGHT, build};
use super::*;
use switches::Act;

/// A house with keys, and what its keys do.
async fn start() -> House {
    build("127.0.0.1:0", Duration::ZERO, true).await
}

const KEY1: &str = "218a0c71-0280-513d-ffffed57184a04d2";
const KEY2: &str = "218a0c71-0280-5141-ffffed57184a04d2";
const KEY3: &str = "218a0c71-0280-5145-ffffed57184a04d2";
const KEY4: &str = "218a0c71-0280-5149-ffffed57184a04d2";

impl House {
    /// Target and action of everything a key does.
    async fn acts(&self, key: &str) -> Vec<(String, String)> {
        let v = self.get("switches").await;
        let keys = v["panels"].as_array().unwrap().iter();
        let k = keys
            .flat_map(|p| p["keys"].as_array().unwrap())
            .find(|k| k["uuid"] == key)
            .unwrap()
            .clone();
        let mut all: Vec<_> = (k["acts"].as_array().unwrap().iter())
            .map(|a| {
                let s = |f: &str| a[f].as_str().unwrap().to_string();
                (s("target"), s("action"))
            })
            .collect();
        all.sort();
        all
    }

    async fn give(&self, key: &str, acts: &[(String, String)]) -> (u16, Value) {
        let acts: Vec<Value> = (acts.iter())
            .map(|(t, a)| json!({"target": t, "action": a}))
            .collect();
        self.send("PUT", &format!("switches/{key}"), Some(json!(acts)))
            .await
    }

    fn uuid(&self, slug: &str) -> String {
        self.uuids[slug].clone()
    }

    async fn after(&self) -> String {
        let d = self.get("draft").await;
        (d["files"]["rollos.loxl"]["after"].as_str())
            .unwrap_or_default()
            .to_string()
    }
}

fn act(target: &str, action: &str) -> (String, String) {
    (target.into(), action.into())
}

#[tokio::test]
async fn shows_what_the_keys_do() {
    let h = start().await;
    let v = h.get("switches").await;
    let panel = (v["panels"].as_array().unwrap().iter())
        .find(|p| p["name"] == "Taster Wohnzimmer")
        .unwrap();
    assert_eq!(panel["room"], "Wohnzimmer");
    let keys = panel["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 5, "{keys:#?}");
    assert_eq!(keys[0]["name"], "Key 1");
    assert_eq!(keys[0]["acts"][0]["name"], "Leselampe");
    assert_eq!(keys[0]["acts"][0]["does"], "on and off in turn");
    // drawn in Loxone Config
    assert_eq!(keys[1]["name"], "Taste links unten");
    assert_eq!(keys[1]["acts"][0]["does"], "previous mood");
    assert_eq!(keys[1]["acts"][0]["also"], json!([["Double click", "off"]]));
    assert_eq!(keys[1]["acts"][0]["editable"], false);
    assert_eq!(keys[3]["acts"][0]["editable"], true);
    assert_eq!(keys[3]["logic"].as_array().unwrap().len(), 1);
    let light = (v["targets"].as_array().unwrap().iter())
        .find(|t| t["uuid"] == LIGHT)
        .unwrap();
    let does: Vec<&str> = (light["actions"].as_array().unwrap().iter())
        .map(|a| a["does"].as_str().unwrap())
        .collect();
    assert!(does.contains(&"mood \"Lesen\""), "{does:?}");
    assert!(does.contains(&"LED-Streifen on and off"), "{does:?}");
}

#[tokio::test]
async fn a_key_gets_something_else_to_do() {
    let h = start().await;
    let (sued, west, lamp) = (
        h.uuid("rollo_sued_jal"),
        h.uuid("rollo_west_jal"),
        h.uuid("leselampe"),
    );
    // a light of the source's file, a template without the input, a new one with it
    let new = [
        act(&sued, "Toggle"),
        act(&west, "TriggerDown"),
        act(LIGHT, "NextMood"),
    ];
    let (status, e) = h.give(KEY1, &new).await;
    assert_eq!(status, 200, "{e}");
    let mut new = new.to_vec();
    new.sort();
    assert_eq!(h.acts(KEY1).await, new);
    let after = h.after().await;
    assert!(
        after.contains("leselampe = PushButton(\"Leselampe\")\n"),
        "{after}"
    );
    assert!(
        after.contains("hoch: taste3.Q) # the big window\n\nrollo_sued.jal.Toggle <- taste1.Q\n"),
        "{after}"
    );
    assert!(after.contains("runter: taste1.Q"), "{after}");
    let d = h.get("draft").await;
    assert_eq!(d["changes"]["other"], json!([]), "{d}");
    let g = &d["changes"]["groups"][0];
    assert_eq!(g["title"], "Taster Wohnzimmer, Key 1");
    let lines: Vec<&str> = (g["lines"].as_array().unwrap().iter())
        .map(|l| l.as_str().unwrap())
        .collect();
    assert!(
        lines.contains(&"No longer: Leselampe, on and off in turn"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"Now: Licht Wohnzimmer, next mood"),
        "{lines:?}"
    );

    // saved, and back
    assert_eq!(h.send("POST", "save", None).await.0, 200);
    let s = h.saved().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let saves = h.get("saves").await;
    assert_eq!(saves[0]["subject"], "Switch Taster Wohnzimmer");
    let commit = saves[0]["commit"].as_str().unwrap();
    let (status, e) = h.send("POST", &format!("saves/{commit}/undo"), None).await;
    assert_eq!(status, 200, "{e}");
    let s = h.saved().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    assert_eq!(h.acts(KEY1).await, [act(&lamp, "Toggle")]);
}

#[tokio::test]
async fn one_of_several_keys_at_an_input_goes() {
    let h = start().await;
    let (status, e) = h.give(KEY4, &[]).await;
    assert_eq!(status, 200, "{e}");
    assert!(h.acts(KEY4).await.is_empty());
    assert_eq!(h.acts(KEY3).await.len(), 2, "the other key stays");
    assert!(h.after().await.contains("nicht = Not(In: taste4.Q)"));
}

#[tokio::test]
async fn refuses_what_it_cannot_do() {
    let h = start().await;
    let refused = async |key: &str, acts: &[(String, String)], why: &str| {
        let (status, e) = h.give(key, acts).await;
        assert_eq!(status, 422, "{e}");
        assert!(e["error"].as_str().unwrap().contains(why), "{e}");
    };
    // the connection is not in the source
    refused(KEY2, &[], "not in the source").await;
    refused(LIGHT, &[], "not a key").await;
    refused(KEY1, &[act(LIGHT, "Sel8")], "cannot do that").await;
    refused(KEY1, &[act(KEY2, "Toggle")], "cannot control").await;
    assert_eq!(h.get("draft").await["files"], json!({}));
}

#[tokio::test]
async fn a_door_needs_a_yes() {
    let h = start().await;
    let door = h.uuid("oeffner");
    assert_eq!(h.give(KEY3, &[act(&door, "On")]).await.0, 200);
    let d = h.get("draft").await;
    assert!(d["delicate"].to_string().contains("Türöffner"), "{d}");
    let (status, e) = h.send("POST", "save", None).await;
    assert_eq!(status, 422, "{e}");
    assert_eq!(e["error"], "This needs a confirmation.");
    h.send("POST", "save", Some(json!({"confirmed": true})))
        .await;
    let s = h.saved().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    // so does its undo, and nobody asked in advance
    let commit = h.get("saves").await[0]["commit"].clone();
    let path = format!("saves/{}/undo", commit.as_str().unwrap());
    h.send("POST", &path, None).await;
    let s = h.saved().await;
    assert_eq!(s["error"], "This needs a confirmation.");
    assert!(s["ask"].to_string().contains("Türöffner"), "{s}");
}

#[test]
fn an_edit_that_changes_more_is_refused() {
    use guard::{Meant, only};
    let file = format!(
        "{}/crates/loxone-config/examples/library/lighting/lighting.Loxone",
        env!("CARGO_MANIFEST_DIR")
    );
    let xml = std::fs::read_to_string(file).unwrap();
    let doc = |s: &str| loxone_config::LoxoneDoc::parse(s.as_bytes()).unwrap();
    let a = doc(&xml);
    only(&a, &a, &Meant::default()).unwrap();
    let cut = |from: &str, to: &str| {
        assert!(xml.contains(from));
        only(&a, &doc(&xml.replacen(from, to, 1)), &Meant::default()).unwrap_err()
    };
    // a connection, a name
    let e = cut("<In Input=\"21892800-0000-0012-02ff7adeb9b59124\"/>", "");
    assert!(e.to_string().contains("Taste rechts unten"), "{e}");
    let e = cut("Title=\"LED-Streifen\"", "Title=\"Streifen\"");
    assert!(e.to_string().contains("LED-Streifen"), "{e}");
}

/// Tries every key of a real project: LOX_PROJECT is its lox.toml.
#[test]
#[ignore]
fn every_key_of_a_project() {
    let file = PathBuf::from(std::env::var("LOX_PROJECT").unwrap());
    let show = std::env::var("LOX_SHOW").is_ok();
    let open = || Workspace::open(&file, &Draft::default()).unwrap();
    let ws = open();
    let c = ws.compile().unwrap();
    let v = switches::view(&c.doc, Some((&ws, &c)), &HashMap::new()).unwrap();
    let keys = || v.panels.iter().flat_map(|p| &p.keys);
    let used: Vec<_> = keys()
        .filter(|k| !k.acts.is_empty() || !k.logic.is_empty())
        .collect();
    let acts = || keys().flat_map(|k| &k.acts);
    println!(
        "{} panels, {} keys, {} in use, {} acts, {} editable, {} through logic, {} targets",
        v.panels.len(),
        keys().count(),
        used.len(),
        acts().count(),
        acts().filter(|a| a.editable).count(),
        keys().map(|k| k.logic.len()).sum::<usize>(),
        v.targets.len(),
    );
    if show {
        for p in &v.panels {
            for k in p
                .keys
                .iter()
                .filter(|k| !k.acts.is_empty() || !k.logic.is_empty())
            {
                println!("{} / {} / {:?} {:?}", p.name, k.name, k.acts, k.logic);
            }
        }
    }
    let same = |k: &switches::Key| -> Vec<Act> {
        (k.acts.iter())
            .map(|a| Act {
                target: a.target.clone(),
                action: a.action.clone(),
            })
            .collect()
    };
    let (mut ok, mut bad) = (0, 0);
    let mut count = |what: &str, r: Result<()>| match r {
        Ok(()) => ok += 1,
        Err(e) => {
            bad += 1;
            println!(
                "refused {what}: {}",
                if show { format!("{e:#}") } else { "…".into() }
            );
        }
    };
    for k in &used {
        // each thing off the key
        for i in (0..k.acts.len()).filter(|&i| k.acts[i].editable) {
            let mut acts = same(k);
            acts.remove(i);
            let mut ws = open();
            count("a removal", switches::edit(&mut ws, &c, &k.uuid, &acts));
        }
    }
    // a new thing for a key, one action of every target
    for (i, t) in v.targets.iter().enumerate() {
        let all: Vec<_> = keys().collect();
        let k = all[i * 7 % all.len()];
        let mut acts = same(k);
        let a = &t.actions[i % t.actions.len()];
        let new = Act {
            target: t.uuid.clone(),
            action: a.id.clone(),
        };
        if acts.contains(&new) {
            continue;
        }
        acts.push(new);
        let mut ws = open();
        count("an addition", switches::edit(&mut ws, &c, &k.uuid, &acts));
    }
    println!("{ok} edits done, {bad} refused");
}
