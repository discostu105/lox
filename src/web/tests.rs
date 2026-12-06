//! Changing and saving, against a Miniserver in memory.

use super::*;
use loxone_config::archive;
use std::path::Path as FsPath;

const LIGHT: &str = "21892800-0000-0065-ffff000000000001";
const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/crates/loxone-config/examples");

const SOURCE: &str = "page \"Licht Wohnzimmer\"

extern licht = LightController2(title: \"Licht Wohnzimmer\")

# what we use in the evening
moods abend
\t\"Viel Licht\": all on, AQ2 rgb(100, 100, 100)
\t\"Lesen\": AQ1 on, AQ2 rgb(100, 90, 70) # bright
\t\"Abendlicht\": AQ2 rgb(100, 60, 20)
\t\"Kino\": AQ2 rgb(0, 0, 15)
end

licht.moods = abend
";

/// Runs the config it was last sent.
#[derive(Default)]
struct Fake {
    zip: Mutex<Vec<u8>>,
    uploaded: Mutex<Option<Vec<u8>>>,
    fails: Mutex<bool>,
    slow: Duration,
}

#[derive(Clone)]
struct FakeRef(Arc<Fake>);

impl Miniserver for FakeRef {
    fn serial(&self) -> Option<String> {
        Some("504F94112233".into())
    }
    fn live_users(&self) -> Result<Vec<crate::usermgmt::User>> {
        Ok(Vec::new())
    }
    fn download_newest(&self) -> Result<(String, Vec<u8>)> {
        std::thread::sleep(self.0.slow);
        Ok(("sps_1.zip".into(), self.0.zip.lock().unwrap().clone()))
    }
    fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>> {
        Ok(Vec::new())
    }
    fn upload(&self, zip: &[u8]) -> Result<()> {
        if *self.0.fails.lock().unwrap() {
            bail!("the Miniserver is full");
        }
        *self.0.uploaded.lock().unwrap() = Some(zip.to_vec());
        Ok(())
    }
    fn restart_program(&self) -> Result<()> {
        std::thread::sleep(self.0.slow);
        if let Some(zip) = self.0.uploaded.lock().unwrap().take() {
            *self.0.zip.lock().unwrap() = zip;
        }
        Ok(())
    }
    fn wait_until_loaded(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn reboot(&self) -> Result<()> {
        unreachable!()
    }
    fn wait_until_up(&self) -> Result<()> {
        unreachable!()
    }
    fn app_catalogue(&self) -> Result<Vec<u8>> {
        bail!("none")
    }
    fn rules_changed(&self) -> Result<Option<i64>> {
        Ok(None)
    }
}

fn git(dir: &FsPath, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// A project in a git repository.
fn project(dir: &FsPath, source: &str) -> PathBuf {
    let root = dir.join("house");
    std::fs::create_dir_all(root.join("pages")).unwrap();
    let base = FsPath::new(EXAMPLES).join("library/lighting/lighting.Loxone");
    // without its user, whom the Miniserver in memory does not know
    let mut xml = std::fs::read_to_string(base).unwrap();
    let start = xml.find("<C Type=\"User\" ").unwrap();
    let end = start + xml[start..].find("</C>").unwrap() + "</C>".len();
    xml.replace_range(start..end, "");
    std::fs::write(root.join("base.Loxone"), xml).unwrap();
    std::fs::write(root.join("pages/licht.loxl"), source).unwrap();
    std::fs::write(
        root.join("lox.toml"),
        "base = \"base.Loxone\"\nmodule = \"pages\"\nserial = \"504F94112233\"\n",
    )
    .unwrap();
    std::fs::write(root.join(".gitignore"), "*.Loxone\nbackups/\n").unwrap();
    git(&root, &["init", "-q"]);
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        git(&root, &["config", k, v]);
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "start"]);
    root.join("lox.toml")
}

fn config_zip(xml: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    w.start_file("sps0.LoxCC", opts).unwrap();
    w.write_all(&archive::compress_loxcc(xml).unwrap()).unwrap();
    w.finish().unwrap().into_inner()
}

struct House {
    url: String,
    ms: Arc<Fake>,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

async fn house(listen: &str, slow: Duration) -> House {
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path(), SOURCE);
    let root = file.parent().unwrap().to_path_buf();
    let ms = Arc::new(Fake {
        zip: Mutex::new(config_zip(
            &std::fs::read(root.join("base.Loxone")).unwrap(),
        )),
        slow,
        ..Fake::default()
    });
    let structure = json!({
        "lastModified": "2026-01-01 00:00:00",
        "msInfo": {"msName": "Demo"},
        "rooms": {"r1": {"name": "Wohnzimmer"}},
        "controls": {LIGHT: {
            "name": "Licht Wohnzimmer", "type": "LightControllerV2", "room": "r1",
            "states": {"activeMoods": "s1", "moodList": "s2"},
        }}
    });
    let d = dir.path().to_path_buf();
    let hub = tokio::task::spawn_blocking(move || hub::tests::hub_of(&d, &structure))
        .await
        .unwrap();
    hub.apply(
        [
            ("s1", "[1]"),
            (
                "s2",
                r#"[{"id":777,"name":"Viel Licht"},{"id":1,"name":"Lesen"},{"id":778,"name":"Aus"}]"#,
            ),
        ]
        .map(|(uuid, text)| loxone_client::stream::StateEvent::TextState {
            uuid: uuid.into(),
            icon_uuid: String::new(),
            text: text.into(),
        })
        .to_vec(),
    );
    let fake = FakeRef(ms.clone());
    let app = Arc::new(App {
        hub: Arc::new(hub),
        login: None,
        project: Some(file),
        miniserver: Box::new(move || Box::new(fake.clone())),
        draft: Mutex::default(),
        busy: Arc::default(),
        draft_file: dir.path().join("draft.json"),
        saving: Mutex::default(),
    });
    let l = tokio::net::TcpListener::bind(listen).await.unwrap();
    let url = format!("http://{}/api/", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, router(app)).await });
    House {
        url,
        ms,
        root,
        _dir: dir,
    }
}

impl House {
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r =
            reqwest::Client::new().request(method.parse().unwrap(), format!("{}{path}", self.url));
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }

    async fn get(&self, path: &str) -> Value {
        let (status, v) = self.send("GET", path, None).await;
        assert_eq!(status, 200, "{path}: {v}");
        v
    }

    /// The moods as the editor sends them back.
    async fn moods(&self) -> Vec<Value> {
        self.get(&format!("moods/{LIGHT}")).await["moods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| json!({"name": m["name"], "was": m["name"], "levels": m["levels"]}))
            .collect()
    }

    async fn put(&self, moods: &[Value]) -> (u16, Value) {
        self.send("PUT", &format!("moods/{LIGHT}"), Some(json!(moods)))
            .await
    }

    /// Wait for a save to end.
    async fn saved(&self) -> Value {
        for _ in 0..600 {
            let s = self.get("save").await;
            if s["running"] == false {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the save does not end");
    }

    fn source(&self) -> String {
        std::fs::read_to_string(self.root.join("pages/licht.loxl")).unwrap()
    }

    /// The moods the Miniserver runs: name and scene id.
    fn live(&self) -> Vec<(String, String)> {
        let xml = archive::extract_and_decompress(&self.ms.zip.lock().unwrap()).unwrap();
        let doc = loxone_config::LoxoneDoc::parse(&xml).unwrap();
        let o = doc.objects().into_iter().find(|o| o.uuid == LIGHT).unwrap();
        loxone_config::moods::Moods::read(doc.element_at(&o.path).unwrap())
            .unwrap()
            .moods
            .into_iter()
            .map(|m| (m.name, m.sid.unwrap()))
            .collect()
    }
}

async fn start() -> House {
    house("127.0.0.1:0", Duration::ZERO).await
}

#[tokio::test]
async fn shows_the_moods_of_a_light() {
    let h = start().await;
    let v = h.get(&format!("moods/{LIGHT}")).await;
    assert_eq!(
        v["circuits"],
        json!([
            {"n": 1, "name": "Deckenlicht", "kind": "switch"},
            {"n": 2, "name": "LED-Streifen", "kind": "full"},
        ])
    );
    assert_eq!(v["moods"][1]["name"], "Lesen");
    assert_eq!(
        v["moods"][1]["levels"],
        json!({"1": {"kind": "on"}, "2": {"kind": "color", "r": 100, "g": 90, "b": 70}})
    );
    assert_eq!(v["moods"][0]["fixed"], true);
    assert_eq!(v["moods"][1]["fixed"], false);
    assert_eq!(h.get("draft").await["changes"], Value::Null);
}

#[tokio::test]
async fn an_edit_stays_in_the_draft_until_saved_and_can_be_undone() {
    let h = start().await;
    let mut m = h.moods().await;
    m[1]["name"] = json!("Buch");
    m[2]["levels"]["2"] = json!({"kind": "white", "percent": 40, "kelvin": 2700});
    m.remove(3);
    m.push(json!({"name": "Gast", "was": null, "levels": {"1": {"kind": "on"}}}));
    let (status, e) = h.put(&m).await;
    assert_eq!(status, 200, "{e}");

    // nothing happened yet
    assert_eq!(h.source(), SOURCE);
    let draft = h.get("draft").await;
    let after = draft["files"]["licht.loxl"]["after"].as_str().unwrap();
    assert!(
        after.contains("\t\"Buch\" was \"Lesen\": AQ1 on, AQ2 rgb(100, 90, 70) # bright\n"),
        "{after}"
    );
    assert!(
        after.contains("# what we use in the evening\nmoods abend\n"),
        "{after}"
    );
    assert!(
        after.contains("\t\"Abendlicht\": AQ2 temp(40%, 2700K)\n"),
        "{after}"
    );
    let changes = &draft["changes"]["lights"][0]["moods"];
    assert_eq!(
        changes[0],
        json!({"name": "Buch", "what": "changed", "was": "Lesen", "levels": []})
    );
    assert_eq!(changes[1]["levels"][0]["circuit"], "LED-Streifen");
    assert_eq!(changes.as_array().unwrap().len(), 4, "{changes}");
    assert_eq!(draft["changes"]["other"], json!([]));

    assert_eq!(h.send("POST", "save", None).await.0, 200);
    let s = h.saved().await;
    assert_eq!(
        (&s["error"], &s["warning"]),
        (&Value::Null, &Value::Null),
        "{s}"
    );
    let live = h.live();
    assert!(
        live.contains(&("Buch".into(), "1".into())),
        "renamed, same id: {live:?}"
    );
    assert!(live.iter().any(|m| m.0 == "Gast") && !live.iter().any(|m| m.0 == "Kino"));
    assert!(h.source().contains("Buch"));
    assert_eq!(git(&h.root, &["status", "--porcelain"]), "");
    assert_eq!(h.get("draft").await["files"], json!({}));

    // A second rename starts from the name that runs now.
    let mut m = h.moods().await;
    m[1]["name"] = json!("Roman");
    h.put(&m).await;
    m = h.moods().await;
    m[1]["name"] = json!("Krimi");
    h.put(&m).await;
    let d = h.get("draft").await;
    let after = d["files"]["licht.loxl"]["after"].as_str().unwrap();
    assert!(after.contains("\"Krimi\" was \"Buch\":"), "{after}");

    // An undo waits for the draft.
    let saves = h.get("saves").await;
    assert_eq!(saves[0]["subject"], "Moods of Licht Wohnzimmer");
    assert_eq!(saves[0]["can_undo"], true);
    let undo = format!("saves/{}/undo", saves[0]["commit"].as_str().unwrap());
    assert_eq!(h.send("POST", &undo, None).await.0, 422);
    assert_eq!(h.send("DELETE", "draft", None).await.0, 200);

    assert_eq!(h.send("POST", &undo, None).await.0, 200);
    let s = h.saved().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let live = h.live();
    assert!(live.contains(&("Lesen".into(), "1".into())), "{live:?}");
    assert!(live.iter().any(|m| m.0 == "Kino") && !live.iter().any(|m| m.0 == "Gast"));
    let saves = h.get("saves").await;
    assert_eq!(saves[0]["subject"], "Undo: Moods of Licht Wohnzimmer");
    assert_eq!(saves[1]["undone"], true);
    assert_eq!(saves[1]["can_undo"], false);
}

#[tokio::test]
async fn a_failed_save_leaves_the_source_and_keeps_the_draft() {
    let h = start().await;
    let mut m = h.moods().await;
    m[1]["name"] = json!("Buch");
    h.put(&m).await;
    *h.ms.fails.lock().unwrap() = true;
    h.send("POST", "save", None).await;
    let s = h.saved().await;
    assert!(s["error"].as_str().unwrap().contains("full"), "{s}");
    assert_eq!(h.source(), SOURCE);
    assert_eq!(git(&h.root, &["status", "--porcelain"]), "");
    assert_ne!(h.get("draft").await["files"], json!({}));

    // and works the next time
    *h.ms.fails.lock().unwrap() = false;
    h.send("POST", "save", None).await;
    assert_eq!(h.saved().await["error"], Value::Null);
}

#[tokio::test]
async fn a_save_stays_out_of_other_peoples_work() {
    let h = start().await;
    let mut m = h.moods().await;
    m[1]["name"] = json!("Buch");
    h.put(&m).await;
    std::fs::write(h.root.join(".gitignore"), "*.Loxone\nbackups/\nx\n").unwrap();
    h.send("POST", "save", None).await;
    let s = h.saved().await;
    assert!(s["error"].as_str().unwrap().contains(".gitignore"), "{s}");

    // the edited file changed under the draft
    std::fs::write(h.root.join("pages/licht.loxl"), format!("{SOURCE}# x\n")).unwrap();
    let d = h.get("draft").await;
    assert!(
        d["error"].as_str().unwrap().contains("changed on disk"),
        "{d}"
    );
}

#[tokio::test]
async fn impossible_edits_are_refused() {
    let h = start().await;
    let m = h.moods().await;
    let with = |i: usize, key: &str, v: Value| {
        let mut m = m.clone();
        m[i][key] = v;
        m
    };
    for (edit, why) in [
        (with(1, "name", json!(" ")), "needs a name"),
        (with(1, "name", json!("Kino")), "already is a mood"),
        (with(1, "name", json!("Aus")), "off mood"),
        (
            with(
                1,
                "levels",
                json!({"1": {"kind": "color", "r": 1, "g": 2, "b": 3}}),
            ),
            "does not fit",
        ),
        (
            with(
                1,
                "levels",
                json!({"2": {"kind": "color", "r": 101, "g": 2, "b": 3}}),
            ),
            "more than 100",
        ),
        (
            with(1, "levels", json!({"40": {"kind": "on"}})),
            "no circuit",
        ),
        (m[1..].to_vec(), "built-in mood"),
    ] {
        let (status, e) = h.put(&edit).await;
        assert_eq!(status, 422, "{e}");
        assert!(e["error"].as_str().unwrap().contains(why), "{why}: {e}");
    }
    assert_eq!(h.get("draft").await["files"], json!({}));
    assert_eq!(h.send("POST", "save", None).await.0, 422, "nothing to save");
    assert_eq!(h.send("POST", "saves/--output=x/undo", None).await.0, 422);
}

#[tokio::test]
async fn other_websites_cannot_save() {
    let h = start().await;
    let host = h
        .url
        .trim_start_matches("http://")
        .trim_end_matches("/api/");
    for (k, v, ok) in [
        ("origin", "https://evil.example".to_string(), false),
        ("origin", "null".to_string(), false),
        ("sec-fetch-site", "cross-site".to_string(), false),
        ("origin", format!("http://{host}"), true),
    ] {
        let r = reqwest::Client::new()
            .delete(format!("{}draft", h.url))
            .header(k, &v)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status() == 200, ok, "{k}: {v}");
    }
}

/// Two lights from a template that share the template's default moods.
#[test]
fn a_light_with_shared_moods_gets_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let source = "page \"Licht Wohnzimmer\"

moods standard
\t\"Viel Licht\": all on
end

template Licht(titel: string, stimmungen: moods = standard)
\tlc = LightController2(\"{titel}\")

\tlc.moods = stimmungen
end

# the hall
gang = Licht(titel: \"Gang\")
bad = Licht(titel: \"Bad\")
";
    let file = project(dir.path(), source);
    let mut ws = Workspace::open(&file, &Draft::default()).unwrap();
    let c = ws.compile().unwrap();
    let uuid = c.lock.objects["gang_lc"].uuid.clone();
    // pin the identities, as a push would
    c.lock.save(&ws.project.lock).unwrap();
    let edits: Vec<moods::MoodEdit> = serde_json::from_value(json!([
        {"name": "Viel Licht", "was": "Viel Licht", "levels": {}},
        {"name": "Nacht", "was": null, "levels": {}},
    ]))
    .unwrap();
    let v = moods::view(&ws, &c, &uuid, &Value::Null).unwrap();
    assert_eq!((v.shared, v.linked), (1, false));
    moods::edit(&mut ws, &c, &uuid, &edits).unwrap();
    let text = &ws.files["licht.loxl"];
    assert!(
        text.contains("moods gang_stimmungen\n\t\"Viel Licht\""),
        "{text}"
    );
    assert!(
        text.contains(
            "end\n\n# the hall\ngang = Licht(titel: \"Gang\", stimmungen: gang_stimmungen)"
        ),
        "{text}"
    );
    assert!(text.contains("bad = Licht(titel: \"Bad\")"), "{text}");
    let c = ws.compile().unwrap();
    let v = moods::view(&ws, &c, &uuid, &Value::Null).unwrap();
    assert_eq!(v.shared, 0);
    let names: Vec<_> = v.moods.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["Viel Licht", "Nacht"]);
}

/// A house to try the pages with, without a Miniserver:
/// `cargo test web::tests::demo -- --ignored`, then http://127.0.0.1:8490
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn demo() {
    let h = house("127.0.0.1:8490", Duration::from_secs(1)).await;
    println!("{}", h.root.display());
    std::future::pending::<()>().await;
}
