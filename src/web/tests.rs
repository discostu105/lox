//! Changing and saving, against a Miniserver in memory.

mod ai;
mod english;

use super::*;
use loxone_config::archive;
use std::path::Path as FsPath;

mod editor;

pub(super) const LIGHT: &str = "21892800-0000-0065-ffff000000000001";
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

/// Blinds, switches and automations.
pub(super) const EXTRA: &str = r#"page "Rollos" (room: "Wohnzimmer")

extern taste1 = TreeSensor(uuid: "218a0c71-0280-513d-ffffed57184a04d2")
extern taste3 = TreeSensor(uuid: "218a0c71-0280-5145-ffffed57184a04d2")
extern taste4 = TreeSensor(uuid: "218a0c71-0280-5149-ffffed57184a04d2")

template Rollo(titel: string, richtung: number, hoch: input, runter: input) -> (Q: jal.Position)
	jal = AutoJalousie(
		"{titel}",
		TriggerUp: hoch,
		TriggerDown: runter,
		Dir: richtung,
		OpenTime: 45s,
		CloseTime: 45s,
		AutoShadeEnd: 1,
		AutoShadeMode: 1,
		Sun: on,
	)
end

rollo_sued = Rollo(titel: "Rollo Süd", richtung: 180, hoch: taste3.Q) # the big window
rollo_west = Rollo(titel: "Rollo West", richtung: 270, hoch: [taste3.Q, taste4.Q])

leselampe = PushButton("Leselampe", Toggle: taste1.Q)
oeffner = PushButton("Türöffner")
nicht = Not(In: taste4.Q)

# only for the weekend
rule abends "Leselampe am Abend"
	active
	when weekday weekend
	when time 19:30
	then licht on
end

uhr = DayTimer("Weihnachtslicht")

schedule advent
	weekdays 06:00-07:30, 17:00-22:30
	weekend 08:00-23:00
end

uhr.schedule = advent
"#;

/// A rule of the app, as the program file has it.
fn rule_xml(n: u8, name: &str) -> String {
    let uuid = format!("20977539-0091-1f{n:02x}-ffff504f94112233");
    let apc = json!({
        "type": 1, "id": uuid, "active": true, "activeIfValid": true, "name": name,
        "description": "", "operator": 3, "invalid": false,
        "eventGroups": [{"operator": 1, "events": [{"type": 5, "descID": 272001, "id": 272,
            "value": 540, "operator": 1, "forceEdge": false}]}],
        "actions": [{"type": 0, "descID": 342101, "id": LIGHT, "command": "on"}],
    });
    format!(
        "<C Type=\"AutopilotRule\" V=\"178\" U=\"{uuid}\" Title=\"{name}\" Px=\"5952\" Py=\"768\" Px2=\"8640\" Py2=\"1656\" Nio=\"1\" APC=\"{}\" STA=\"1\" ref=\"15ea0aa4-0206-3a35-ffffed57184a04d2\"><Co K=\"InputTrigger\" U=\"20977539-0091-1f{n:02x}-00ff504f94112233\"/><IoData></IoData></C>",
        apc.to_string().replace('"', "&quot;")
    )
}

/// Add [`EXTRA`] to a project, as if it had been saved.
fn extend(root: &FsPath) -> HashMap<String, String> {
    let titles = ["Rollo Süd", "Rollo West", "Leselampe", "Türöffner"];
    extend_with(root, "rollos.loxl", EXTRA, "Nur in der App", titles)
}

/// Add a file of blinds and switches and a rule of the app. `titles` are the
/// blocks the app shows.
fn extend_with(
    root: &FsPath,
    file: &str,
    extra: &str,
    rule: &str,
    titles: [&str; 4],
) -> HashMap<String, String> {
    let base = root.join("base.Loxone");
    let xml = std::fs::read_to_string(&base).unwrap();
    let at = xml.find("<C Type=\"Page\"").unwrap();
    let at = at + xml[at..].find('>').unwrap() + 1;
    let xml = format!("{}{}{}", &xml[..at], rule_xml(1, rule), &xml[at..]);
    std::fs::write(&base, xml).unwrap();
    std::fs::write(root.join("pages").join(file), extra).unwrap();
    let ws = Workspace::open(&root.join("lox.toml"), &Draft::default()).unwrap();
    let c = ws.compile().unwrap();
    let mut xml = String::from_utf8(c.doc.to_bytes()).unwrap();
    for title in titles {
        // shown in the app, in the living room
        const SHOWN: &str = "<IoData Visu=\"true\" Cr=\"15ea0aa4-0243-3a46-ffffed57184a04d2\" Pr=\"15ea0aa5-0125-3bbf-ffffed57184a04d2\"/>";
        let at = xml.find(&format!("Title=\"{title}\"")).unwrap();
        let end = at + xml[at..].find("</C>").unwrap();
        let mut block = xml[at..end].replace("<IoData Visu=\"true\"/>", SHOWN);
        if !block.contains("<IoData") {
            block.push_str(SHOWN);
            let n = at % 0xffff;
            block.insert_str(0, &format!("SpStates=\"0f000000-0000-0001-ffff{n:012x},0f000000-0000-0002-ffff{n:012x},0f000000-0000-0003-ffff{n:012x}\" "));
        }
        xml.replace_range(at..end, &block);
    }
    std::fs::write(&base, xml).unwrap();
    c.lock.save(&ws.project.lock).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "Blinds"]);
    (c.lock.objects.iter())
        .map(|(s, o)| (s.clone(), o.uuid.to_string()))
        .collect()
}

/// Runs the config it was last sent.
#[derive(Default)]
struct Fake {
    zip: Mutex<Vec<u8>>,
    uploaded: Mutex<Option<Vec<u8>>>,
    fails: Mutex<bool>,
    users: Mutex<Vec<crate::usermgmt::User>>,
    custom: Mutex<Vec<(String, Vec<u8>)>>,
    /// What the app changes after the custom changes were read once
    later: Mutex<Vec<(String, Vec<u8>)>>,
    rules_changed: Mutex<Option<i64>>,
    /// Commands to controls
    commands: Arc<Mutex<Vec<String>>>,
    downloads: std::sync::atomic::AtomicUsize,
    slow: Duration,
}

#[derive(Clone)]
struct FakeRef(Arc<Fake>);

impl Miniserver for FakeRef {
    fn serial(&self) -> Option<String> {
        Some("504F94112233".into())
    }
    fn live_users(&self) -> Result<Vec<crate::usermgmt::User>> {
        Ok(self.0.users.lock().unwrap().clone())
    }
    fn download_newest(&self) -> Result<(String, Vec<u8>)> {
        std::thread::sleep(self.0.slow);
        (self.0.downloads).fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(("sps_1.zip".into(), self.0.zip.lock().unwrap().clone()))
    }
    fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut custom = self.0.custom.lock().unwrap();
        let now = custom.clone();
        custom.append(&mut self.0.later.lock().unwrap());
        Ok(now)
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
            self.0.custom.lock().unwrap().clear();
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
        Ok(*self.0.rules_changed.lock().unwrap())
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
    project_of(dir, "licht.loxl", source, |xml| xml)
}

/// A project with this source file. `change` is applied to the program file it starts from.
fn project_of(dir: &FsPath, file: &str, source: &str, change: fn(String) -> String) -> PathBuf {
    let root = dir.join("house");
    std::fs::create_dir_all(root.join("pages")).unwrap();
    let base = FsPath::new(EXAMPLES).join("library/lighting/lighting.Loxone");
    // without its user, whom the Miniserver in memory does not know
    let mut xml = std::fs::read_to_string(base).unwrap();
    let start = xml.find("<C Type=\"User\" ").unwrap();
    let end = start + xml[start..].find("</C>").unwrap() + "</C>".len();
    xml.replace_range(start..end, "");
    std::fs::write(root.join("base.Loxone"), change(xml)).unwrap();
    std::fs::write(root.join("pages").join(file), source).unwrap();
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

pub(super) struct House {
    url: String,
    ms: Arc<Fake>,
    hub: Arc<hub::Hub>,
    pub root: PathBuf,
    /// Of the blocks in [`EXTRA`]
    pub uuids: HashMap<String, String>,
    _dir: tempfile::TempDir,
}

async fn house(listen: &str, slow: Duration) -> House {
    build(listen, slow, false).await
}

/// `full` has blinds, switches and automations too.
pub(super) async fn build(listen: &str, slow: Duration, full: bool) -> House {
    let dir = tempfile::tempdir().unwrap();
    if full {
        return full_at(listen, slow, dir, None).await;
    }
    let file = project(dir.path(), SOURCE);
    house_at(listen, slow, dir, file, None, None).await
}

async fn full_at(
    listen: &str,
    slow: Duration,
    dir: tempfile::TempDir,
    ai: Option<super::ai::Assistant>,
) -> House {
    let file = project(dir.path(), SOURCE);
    let uuids = extend(file.parent().unwrap());
    let mut structure = structure();
    for (slug, name, kind) in [
        ("rollo_sued_jal", "Rollo Süd", "Jalousie"),
        ("rollo_west_jal", "Rollo West", "Jalousie"),
        ("leselampe", "Leselampe", "Switch"),
        ("oeffner", "Türöffner", "Switch"),
    ] {
        structure["controls"][&uuids[slug]] =
            json!({"name": name, "type": kind, "room": "r1", "states": {}});
    }
    let mut h = house_at(listen, slow, dir, file, Some(structure), ai).await;
    h.uuids = uuids;
    h
}

fn structure() -> Value {
    json!({
        "lastModified": "2026-01-01 00:00:00",
        "msInfo": {"msName": "Demo"},
        "rooms": {"r1": {"name": "Wohnzimmer"}},
        "controls": {LIGHT: {
            "name": "Licht Wohnzimmer", "type": "LightControllerV2", "room": "r1",
            "states": {"activeMoods": "s1", "moodList": "s2"},
        }}
    })
}

/// A house with this project. `structure` is its `LoxAPP3.json`.
async fn house_at(
    listen: &str,
    slow: Duration,
    dir: tempfile::TempDir,
    file: PathBuf,
    structure: Option<Value>,
    ai: Option<super::ai::Assistant>,
) -> House {
    house_traced(listen, slow, dir, file, structure, ai, Default::default()).await
}

async fn house_traced(
    listen: &str,
    slow: Duration,
    dir: tempfile::TempDir,
    file: PathBuf,
    structure: Option<Value>,
    ai: Option<super::ai::Assistant>,
    trace: super::trace::Tracing,
) -> House {
    let base = Project::load(&file).unwrap().base;
    let root = file.parent().unwrap().to_path_buf();
    let ms = Arc::new(Fake {
        zip: Mutex::new(config_zip(&std::fs::read(base).unwrap())),
        slow,
        ..Fake::default()
    });
    let structure = structure.unwrap_or_else(self::structure);
    let d = dir.path().to_path_buf();
    let io = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", io.local_addr().unwrap());
    let commands = ms.commands.clone();
    let controls = Router::new().route(
        "/jdev/sps/io/{*command}",
        get(move |Path(c): Path<String>| async move {
            commands.lock().unwrap().push(c);
            Json(json!({"LL": {"Code": "200", "value": "1"}}))
        }),
    );
    tokio::spawn(async move { axum::serve(io, controls).await });
    let hub = tokio::task::spawn_blocking(move || hub::tests::hub_at(&host, &d, &structure))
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
    for c in hub.house().json["controls"].as_array().unwrap() {
        if let Some(uuid) = c["states"]["activeMoods"].as_str() {
            say(&hub, uuid, "[1]");
        }
    }
    hub.set_online(true);
    let fake = FakeRef(ms.clone());
    let hub = Arc::new(hub);
    let app = Arc::new(App {
        hub: hub.clone(),
        login: None,
        project: Some(file),
        miniserver: Box::new(move || Box::new(fake.clone())),
        draft: Mutex::default(),
        busy: Arc::default(),
        draft_file: dir.path().join("draft.json"),
        saving: Mutex::default(),
        outside: Mutex::default(),
        kept: Mutex::default(),
        ai,
        trace,
        trying: Default::default(),
    });
    let l = tokio::net::TcpListener::bind(listen).await.unwrap();
    let url = format!("http://{}/api/", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, router(app)).await });
    House {
        url,
        ms,
        hub,
        root,
        uuids: HashMap::new(),
        _dir: dir,
    }
}

/// The Miniserver tells a state.
fn say(hub: &hub::Hub, uuid: &str, text: &str) {
    hub.apply(vec![loxone_client::stream::StateEvent::TextState {
        uuid: uuid.into(),
        icon_uuid: String::new(),
        text: text.into(),
    }]);
}

impl House {
    pub(super) async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r =
            reqwest::Client::new().request(method.parse().unwrap(), format!("{}{path}", self.url));
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }

    pub(super) async fn get(&self, path: &str) -> Value {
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
    pub(super) async fn saved(&self) -> Value {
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

// ── Changes from another computer ─────────────────────────────────────────────

/// The house's git server, and another computer's copy of the project.
struct Other {
    server: PathBuf,
    copy: PathBuf,
}

impl House {
    fn other(&self) -> Other {
        let dir = self.root.parent().unwrap();
        let (server, copy) = (dir.join("server.git"), dir.join("copy"));
        git(dir, &["init", "-q", "--bare", "server.git"]);
        let branch = git(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let remote = server.to_string_lossy();
        git(&self.root, &["remote", "add", "origin", &remote]);
        git(&self.root, &["push", "-qu", "origin", branch.trim()]);
        // set before the checkout, or Windows changes the line endings
        let lf = "core.autocrlf=false";
        git(
            dir,
            &[
                "clone",
                "-q",
                "-c",
                lf,
                "-b",
                branch.trim(),
                &remote,
                "copy",
            ],
        );
        for (k, v) in [
            ("user.name", "Other"),
            ("user.email", "other@example.com"),
            ("commit.gpgsign", "false"),
        ] {
            git(&copy, &["config", k, v]);
        }
        Other { server, copy }
    }

    /// Rename the mood "Lesen" in the draft.
    async fn draft(&self, name: &str) {
        let mut m = self.moods().await;
        m[1]["name"] = json!(name);
        let (status, e) = self.put(&m).await;
        assert_eq!(status, 200, "{e}");
    }

    async fn check(&self) -> Value {
        let (status, v) = self.send("POST", "outside/check", Some(json!({}))).await;
        assert_eq!(status, 200, "{v}");
        v
    }

    /// Save, and why it did not work.
    async fn save(&self) -> Value {
        let (status, v) = self.send("POST", "save", None).await;
        assert_eq!(status, 200, "{v}");
        self.saved().await
    }
}

impl Other {
    fn push(&self, files: &[(&str, &str)], subject: &str) {
        for (name, text) in files {
            std::fs::write(self.copy.join(name), text).unwrap();
        }
        git(&self.copy, &["add", "-A"]);
        git(&self.copy, &["commit", "-qm", subject]);
        git(&self.copy, &["push", "-q"]);
    }
}

fn head(dir: &FsPath) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

#[tokio::test]
async fn changes_from_git_come_in_under_the_draft() {
    let h = start().await;
    let other = h.other();
    assert_eq!(h.check().await["blocked"], json!([]));
    h.draft("Buch").await;
    other.push(
        &[("pages/licht.loxl", &format!("{SOURCE}# from the desk\n"))],
        "A note",
    );

    let v = h.check().await;
    assert_eq!(v["brought"], json!(["A note"]), "{v}");
    assert_eq!((&v["blocked"], &v["files"]), (&json!([]), &json!([])));
    assert!(h.source().contains("# from the desk"));
    let d = h.get("draft").await;
    let f = &d["files"]["licht.loxl"];
    assert_eq!(f["before"], h.source());
    let after = f["after"].as_str().unwrap();
    assert!(
        after.contains("Buch") && after.contains("# from the desk"),
        "{after}"
    );
    assert_eq!(d["error"], Value::Null);

    // a save looks by itself
    other.push(&[("readme", "hello")], "A readme");
    let s = h.save().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    assert_eq!(s["warning"], Value::Null, "{s}");
    assert!(h.root.join("readme").exists());
    assert_eq!(head(&other.server), head(&h.root), "pushed");
}

#[tokio::test]
async fn opening_the_page_does_not_look_all_the_time() {
    let h = start().await;
    let other = h.other();
    let auto = || h.send("POST", "outside/check", Some(json!({"auto": true})));
    auto().await;
    other.push(&[("readme", "hello")], "A readme");
    assert_eq!(auto().await.1["brought"], json!([]));
    assert_eq!(h.check().await["brought"], json!(["A readme"]));
}

#[tokio::test]
async fn the_same_lines_wait_for_a_choice() {
    for side in ["keep", "take"] {
        let h = start().await;
        let other = h.other();
        h.draft("Buch").await;
        let theirs = SOURCE
            .replace("\"Lesen\":", "\"Roman\" was \"Lesen\":")
            .replace("# what we", "# all that we");
        other.push(&[("pages/licht.loxl", &theirs)], "Roman");
        let before = (head(&h.root), h.get("draft").await["files"].clone());

        let s = h.save().await;
        assert!(s["error"].as_str().unwrap().contains("outside"), "{s}");
        let v = h.get("outside").await;
        assert_eq!(v["files"][0]["name"], "licht.loxl", "{v}");
        assert_eq!(v["files"][0]["theirs"], theirs);
        assert_eq!(
            (head(&h.root), h.get("draft").await["files"].clone()),
            before,
            "nothing happened yet"
        );

        let choice = json!({"checked": v["checked"], "choices": {"licht.loxl": side}});
        let (status, v) = h.send("POST", "outside", Some(choice)).await;
        assert_eq!((status, &v["files"]), (200, &json!([])), "{v}");
        assert_eq!(h.source(), theirs);
        let d = h.get("draft").await;
        if side == "take" {
            assert_eq!(d["files"], json!({}), "the same as theirs");
        } else {
            let after = d["files"]["licht.loxl"]["after"].as_str().unwrap();
            assert!(
                after.contains("\"Buch\"") && !after.contains("Roman"),
                "{after}"
            );
            assert!(after.contains("# all that we"), "the rest is theirs");
            assert_eq!(h.save().await["error"], Value::Null);
            assert!(h.live().iter().any(|m| m.0 == "Buch"));
        }
    }
}

#[tokio::test]
async fn a_deleted_file_can_only_be_taken_over() {
    let draft = Draft {
        files: [(
            "a.loxl".to_string(),
            workspace::Edit {
                before: "1\n".into(),
                after: "2\n".into(),
            },
        )]
        .into(),
    };
    let gone = |_: &str| Ok(None);
    for (choice, left) in [
        (None, 1),
        (Some(upstream::Side::Keep), 1),
        (Some(upstream::Side::Take), 0),
    ] {
        let choices = choice
            .map(|c| ("a.loxl".to_string(), c))
            .into_iter()
            .collect();
        let (fitted, clashes) = upstream::fit(&draft, &choices, &gone).unwrap();
        assert_eq!(clashes.len(), left);
        assert_eq!(fitted, Draft::default());
    }
}

#[tokio::test]
async fn diverged_histories_stop_a_save() {
    let h = start().await;
    let other = h.other();
    h.draft("Buch").await;
    other.push(&[("readme", "hello")], "A readme");
    std::fs::write(h.root.join("notes"), "mine").unwrap();
    git(&h.root, &["add", "notes"]);
    git(&h.root, &["commit", "-qm", "Mine"]);
    let (here, there) = (head(&h.root), head(&other.server));

    let v = h.check().await;
    let why = v["blocked"][0].as_str().unwrap();
    assert!(
        why.contains("different ways: 1 change here, 1 change there"),
        "{why}"
    );
    let s = h.save().await;
    assert!(s["error"].as_str().unwrap().contains("outside"), "{s}");
    assert_eq!(
        (head(&h.root), head(&other.server)),
        (here, there),
        "nothing is forced"
    );
    assert_ne!(h.get("draft").await["files"], json!({}));

    // somebody brings them together
    git(&h.root, &["pull", "-q", "--rebase"]);
    assert_eq!(h.check().await["blocked"], json!([]));
    assert_eq!(h.save().await["error"], Value::Null);
}

#[tokio::test]
async fn uncommitted_files_stop_git() {
    let h = start().await;
    let other = h.other();
    other.push(&[("readme", "hello")], "A readme");
    std::fs::write(h.root.join(".gitignore"), "*.Loxone\nbackups/\nx\n").unwrap();
    let v = h.check().await;
    let why = v["blocked"][0].as_str().unwrap();
    assert!(why.contains(".gitignore"), "{why}");
    assert!(!h.root.join("readme").exists());
}

#[tokio::test]
async fn a_new_base_comes_from_the_miniserver() {
    let h = start().await;
    let other = h.other();
    let xml = std::fs::read(h.root.join("base.Loxone")).unwrap();
    let push = |sha: &str, subject: &str| {
        other.push(
            &[
                (
                    "lox.toml",
                    "base = \"backups/new.Loxone\"\nmodule = \"pages\"\nserial = \"504F94112233\"\n",
                ),
                (
                    "logic.lock.json",
                    &json!({"lockfile_version": 8, "target": {"source_config_sha256": sha}})
                        .to_string(),
                ),
            ],
            subject,
        );
    };
    // the Miniserver runs another program
    push(&"0".repeat(64), "Saved at the desk");
    let v = h.check().await;
    let why = v["blocked"][0].as_str().unwrap();
    assert!(why.contains("backups/new.Loxone"), "{why}");
    // the project here still works
    h.draft("Buch").await;
    assert_eq!(h.get("draft").await["error"], Value::Null);

    push(&hex::encode(Sha256::digest(&xml)), "Saved again");
    let v = h.check().await;
    assert_eq!(v["blocked"], json!([]), "{v}");
    assert_eq!(
        std::fs::read(h.root.join("backups/new.Loxone")).unwrap(),
        xml
    );
    assert_eq!(h.get("draft").await["error"], Value::Null);
    // it stays out of git
    assert_eq!(git(&h.root, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn saves_without_the_git_server() {
    let h = start().await;
    let other = h.other();
    std::fs::rename(&other.server, other.server.with_extension("gone")).unwrap();
    h.draft("Buch").await;
    let v = h.check().await;
    assert!(v["warning"].as_str().unwrap().contains("git server"), "{v}");
    let s = h.save().await;
    assert_eq!(s["error"], Value::Null);
    assert!(s["warning"].as_str().unwrap().contains("git server"), "{s}");
}

// ── Changes on the Miniserver ─────────────────────────────────────────────────

/// A source that also owns a block.
const LIMIT: &str = "page \"Licht Wohnzimmer\"

let feucht = 70

kalt = Less(\"Zu kalt\", In1: 5, In2: 20) # by day
nass = Less(\"Zu nass\", In1: 50, In2: feucht)
";

impl House {
    fn program(&self) -> String {
        let zip = self.ms.zip.lock().unwrap().clone();
        String::from_utf8(archive::extract_and_decompress(&zip).unwrap()).unwrap()
    }

    /// Somebody saves the program in Loxone Config.
    fn config(&self, from: &str, to: &str) {
        let old = self.program();
        let new = old.replacen(from, to, 1);
        assert_ne!(old, new, "{from}");
        *self.ms.zip.lock().unwrap() = config_zip(new.as_bytes());
    }

    async fn settle(&self, choices: Value, confirmed: bool) -> (u16, Value) {
        let checked = self.get("outside").await["checked"].clone();
        let body = json!({"checked": checked, "choices": choices, "confirmed": confirmed});
        self.send("POST", "outside", Some(body)).await
    }

    /// Add the blocks of [`LIMIT`] and save them.
    async fn with_limits(&self) {
        std::fs::write(self.root.join("pages/limits.loxl"), LIMIT).unwrap();
        git(&self.root, &["add", "."]);
        git(&self.root, &["commit", "-qm", "Limits"]);
        self.draft("Buch").await;
        let s = self.save().await;
        assert_eq!(s["error"], Value::Null, "{s}");
        assert!(self.program().contains("Zu kalt"));
    }

    /// The `Def=` of a block's input, as the program writes it.
    fn set(&self, block: &str, from: &str, to: &str) {
        let xml = self.program();
        let at = xml.find(&format!("Title=\"{block}\"")).unwrap();
        let end = at + xml[at..].find("</C>").unwrap();
        let new = xml[at..end].replacen(from, to, 1);
        assert_ne!(new, xml[at..end], "{}", &xml[at..end]);
        let new = format!("{}{new}{}", &xml[..at], &xml[end..]);
        *self.ms.zip.lock().unwrap() = config_zip(new.as_bytes());
    }
}

/// The light's mood "Lesen" as the example program has it, and dimmer.
fn lesen(xml: &str) -> (String, String) {
    let at = xml.find("Name=\"Lesen\"").unwrap();
    let tag = &xml[at..at + xml[at..].find('>').unwrap()];
    (tag.to_string(), tag.replace("Q1=\"1\"", "Q1=\"0\""))
}

#[tokio::test]
async fn a_change_the_source_does_not_own_is_taken_over() {
    let h = start().await;
    // a lamp, which the source does not mention
    h.config("Title=\"LED-Streifen\"", "Title=\"Streifen\"");
    h.draft("Buch").await;
    let s = h.save().await;
    assert!(s["error"].as_str().unwrap().contains("outside"), "{s}");
    let v = h.get("outside").await;
    assert_eq!(
        v["changes"],
        json!(["Renamed: LED-Streifen → Streifen"]),
        "{v}"
    );
    assert_eq!(v["conflicts"], json!([]));
    assert_eq!(h.source(), SOURCE, "nothing happened yet");
    let before = head(&h.root);

    let (status, v) = h.settle(json!({}), false).await;
    assert_eq!((status, &v["changes"]), (200, &json!([])), "{v}");
    assert_ne!(head(&h.root), before);
    assert_eq!(git(&h.root, &["status", "--porcelain"]), "");
    assert_eq!(h.get("saves").await, json!([]), "not a save to undo");
    assert_ne!(h.get("draft").await["files"], json!({}));

    let n = h.ms.downloads.load(std::sync::atomic::Ordering::Relaxed);
    let s = h.save().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let m = h.ms.downloads.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(m - n, 2, "once before the upload, once after");
    let xml = h.program();
    assert!(xml.contains("Title=\"Streifen\"") && xml.contains("Buch"));
}

#[tokio::test]
async fn a_new_version_of_loxone_config_is_accepted_once() {
    for other_change in [false, true] {
        let h = start().await;
        h.with_limits().await;
        let old = h.program();
        let at = old.find("ConfigVersion=\"").unwrap() + 15;
        let from = &old[at..at + 8];
        h.config(
            &format!("ConfigVersion=\"{from}\""),
            "ConfigVersion=\"17990102\"",
        );
        if other_change {
            h.config("Title=\"LED-Streifen\"", "Title=\"Streifen\"");
        }
        h.draft("Roman").await;
        let s = h.save().await;
        assert!(s["error"].as_str().unwrap().contains("outside"), "{s}");
        let v = h.get("outside").await;
        assert_eq!(v["version"]["to"], "17.99.1.2", "{v}");
        assert_eq!(v["blocked"], json!([]), "{v}");
        assert_eq!(
            v["changes"].as_array().unwrap().len(),
            other_change as usize
        );

        let (status, e) = h.settle(json!({}), false).await;
        assert_eq!(status, 422, "a person has to say yes: {e}");
        let (status, v) = h.settle(json!({}), true).await;
        assert_eq!((status, &v["version"]), (200, &Value::Null), "{v}");
        assert_eq!(git(&h.root, &["status", "--porcelain"]), "");
        // the draft still compiles, and saves
        assert_eq!(h.get("draft").await["error"], Value::Null);
        let s = h.save().await;
        assert_eq!(s["error"], Value::Null, "{s}");
        assert!(h.program().contains("Roman"));
        assert!(h.program().contains("ConfigVersion=\"17990102\""));
        assert_eq!(h.check().await["version"], Value::Null);
    }
}

#[tokio::test]
async fn an_answer_to_an_old_look_is_refused() {
    let h = start().await;
    h.config("Title=\"LED-Streifen\"", "Title=\"Streifen\"");
    h.check().await;
    let body = json!({"checked": 1, "choices": {}});
    assert_eq!(h.send("POST", "outside", Some(body)).await.0, 422);
    // nothing to settle
    let h = start().await;
    h.check().await;
    assert_eq!(h.settle(json!({}), true).await.0, 422);
}

#[tokio::test]
async fn moods_from_loxone_config_become_source() {
    let h = start().await;
    let (from, to) = lesen(&h.program());
    let to = to.replace("Lesen", "Buch");
    h.config(&from, &to);
    let v = h.check().await;
    assert_eq!(v["conflicts"][0]["uuid"], LIGHT, "{v}");
    assert_eq!(v["conflicts"][0]["can_take"], true, "{v}");
    assert_eq!(v["conflicts"][0]["moods"][0]["was"], "Lesen", "{v}");
    assert_eq!(h.settle(json!({}), true).await.0, 422, "no choice");

    let (status, v) = h.settle(json!({LIGHT: "take"}), false).await;
    assert_eq!((status, &v["conflicts"]), (200, &json!([])), "{v}");
    assert!(h.source().contains("\"Buch\""), "{}", h.source());
    assert!(h.source().contains("# bright"), "{}", h.source());
    let v = h.check().await;
    assert_eq!((&v["conflicts"], &v["changes"]), (&json!([]), &json!([])));
    assert_eq!(v["kept"], json!([]));
    // and they stay
    let mut m = h.moods().await;
    m.remove(3);
    h.put(&m).await;
    assert_eq!(h.save().await["error"], Value::Null);
    assert!(h.live().iter().any(|m| m.0 == "Buch"));
}

#[tokio::test]
async fn keeping_mine_overwrites_with_the_next_save() {
    let h = start().await;
    let (from, to) = lesen(&h.program());
    h.config(&from, &to);
    h.check().await;
    let keep = json!({LIGHT: "keep"});
    let (status, e) = h.settle(keep.clone(), false).await;
    assert_eq!(status, 422);
    assert!(e["error"].as_str().unwrap().contains("confirmation"));
    let (status, v) = h.settle(keep, true).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["kept"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(h.source(), SOURCE);
    assert!(h.program().contains(&to), "not yet");

    assert_eq!(h.send("POST", "save", None).await.0, 422, "unconfirmed");
    let yes = Some(json!({"confirmed": true}));
    assert_eq!(h.send("POST", "save", yes).await.0, 200);
    let s = h.saved().await;
    assert_eq!((&s["error"], &s["warning"]), (&Value::Null, &Value::Null));
    assert!(h.program().contains(&from));
    assert_eq!(h.get("outside").await["kept"], json!([]));
    assert_eq!(h.send("POST", "save", None).await.0, 422, "nothing to save");
}

#[tokio::test]
async fn values_of_blocks_are_taken_over_where_the_source_can_say_them() {
    let h = start().await;
    h.with_limits().await;
    h.set("Zu kalt", "Def=\"20\"", "Def=\"18\"");
    h.set("Zu nass", "Def=\"70\"", "Def=\"65\"");
    let v = h.check().await;
    let of = |title: &str| {
        v["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["title"].as_str().unwrap().contains(title))
            .unwrap_or_else(|| panic!("{v}"))
    };
    let (cold, wet) = (of("Zu kalt"), of("Zu nass"));
    assert_eq!(cold["can_take"], true, "{v}");
    assert_eq!(wet["can_take"], false, "a constant others may use: {v}");
    let choices = |c: &str, w: &str| json!({cold["uuid"].as_str().unwrap(): c, wet["uuid"].as_str().unwrap(): w});
    assert_eq!(h.settle(choices("take", "take"), true).await.0, 422);
    let (status, e) = h.settle(choices("take", "keep"), true).await;
    assert_eq!(status, 200, "{e}");
    let text = std::fs::read_to_string(h.root.join("pages/limits.loxl")).unwrap();
    assert!(text.contains("In2: 18) # by day"), "{text}");
    assert!(text.contains("let feucht = 70"), "{text}");

    h.send("POST", "save", Some(json!({"confirmed": true})))
        .await;
    let s = h.saved().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let xml = h.program();
    assert!(xml.contains("Def=\"18\"") && xml.contains("Def=\"70\""));
    assert!(!xml.contains("Def=\"65\""));
}

#[tokio::test]
async fn a_program_the_source_does_not_fit_stops_everything() {
    let h = start().await;
    // the light is gone
    let xml = h.program();
    let at = xml.find("<C Type=\"LightController2\"").unwrap();
    let end = at + xml[at..].find("</C>").unwrap() + 4;
    *h.ms.zip.lock().unwrap() = config_zip(format!("{}{}", &xml[..at], &xml[end..]).as_bytes());
    let v = h.check().await;
    assert!(
        v["blocked"][0].as_str().unwrap().contains("does not fit"),
        "{v}"
    );
    assert_eq!(h.settle(json!({}), true).await.0, 422);
    h.draft("Buch").await;
    assert!(
        h.save().await["error"]
            .as_str()
            .unwrap()
            .contains("outside")
    );
    assert!(h.ms.uploaded.lock().unwrap().is_none());
}

#[tokio::test]
async fn delicate_changes_need_a_confirmation() {
    let h = start().await;
    h.config("Title=\"LED-Streifen\"", "Title=\"Haustür\"");
    assert_eq!(h.check().await["careful"], true);
    assert_eq!(h.settle(json!({}), false).await.0, 422);
    assert_eq!(h.settle(json!({}), true).await.0, 200);
}

#[tokio::test]
async fn a_moved_rule_time_is_recorded() {
    let h = start().await;
    std::fs::write(h.root.join("autopilot.changed"), "900\n").unwrap();
    git(&h.root, &["add", "."]);
    git(&h.root, &["commit", "-qm", "time"]);
    *h.ms.rules_changed.lock().unwrap() = Some(1000);
    h.draft("Buch").await;
    let v = h.check().await;
    assert!(
        v["changes"][0].as_str().unwrap().contains("no difference"),
        "{v}"
    );
    let (status, e) = h.settle(json!({}), true).await;
    assert_eq!(status, 200, "{e}");
    assert_eq!(h.save().await["error"], Value::Null);
}

#[tokio::test]
async fn changes_in_the_app_stop_a_save() {
    let h = start().await;
    h.draft("Buch").await;
    let file = |xml: &str| archive::compress_loxcc(xml.as_bytes()).unwrap();
    let rule = "0f000000-0000-0009-ffff000000000000";
    *h.ms.custom.lock().unwrap() = vec![
        (
            format!("{LIGHT}.LoxCC"),
            file(&format!("<C Type=\"LightController2\" U=\"{LIGHT}\"/>")),
        ),
        (
            format!("{rule}.LoxCC"),
            file(&format!(
                "<C Type=\"AutopilotRule\" U=\"{rule}\" Title=\"Abends\"/>"
            )),
        ),
    ];
    let v = h.check().await;
    assert_eq!(
        v["app"],
        json!([
            {"title": "Light Licht Wohnzimmer", "lines": ["~ Changed"], "can_take": false},
            {"title": "Automatic rule Abends", "lines": ["+ New"], "can_take": false},
        ])
    );
    assert_eq!(h.settle(json!({}), true).await.0, 422);
    assert!(
        h.save().await["error"]
            .as_str()
            .unwrap()
            .contains("outside")
    );

    // after the check, before the upload
    let late = std::mem::take(&mut *h.ms.custom.lock().unwrap());
    let before = h.program();
    h.check().await;
    *h.ms.later.lock().unwrap() = late;
    // the look of the save already finds it, or the push does
    let s = h.save().await;
    assert!(s["error"].is_string(), "{s}");
    assert_eq!(h.program(), before);
    assert_eq!(h.source(), SOURCE);
}

fn custom(xml: &str) -> (String, Vec<u8>) {
    let at = xml.find(" U=\"").unwrap() + 4;
    let uuid = &xml[at..at + xml[at..].find('"').unwrap()];
    let data = archive::compress_loxcc(xml.as_bytes()).unwrap();
    (format!("{uuid}.LoxCC"), data)
}

/// The light of the program as the app saves it, with the mood "Lesen" dimmer.
fn dimmer(xml: &str) -> (String, Vec<u8>) {
    let at = xml.find(&format!("U=\"{LIGHT}\"")).unwrap();
    let start = xml[..at].rfind("<C ").unwrap();
    let end = start + xml[start..].find("</C>").unwrap() + 4;
    let (from, to) = lesen(xml);
    let light = xml[start..end].replacen(&from, &to, 1);
    assert_ne!(light, xml[start..end]);
    assert!(!light.contains(" WF="));
    custom(&light.replacen("<C ", "<C WF=\"96\" ", 1))
}

#[tokio::test]
async fn a_mood_changed_in_the_app_becomes_source() {
    for side in ["take", "keep"] {
        let h = start().await;
        let before = h.program();
        let app = dimmer(&before);
        h.ms.custom.lock().unwrap().push(app.clone());
        let v = h.check().await;
        assert_eq!(v["app"], json!([]), "{v}");
        assert_eq!(v["conflicts"][0]["uuid"], LIGHT, "{v}");
        assert_eq!(v["conflicts"][0]["moods"][0]["name"], "Lesen", "{v}");
        assert_eq!(v["conflicts"][0]["can_take"], true, "{v}");

        let (status, v) = h.settle(json!({LIGHT: side}), true).await;
        assert_eq!((status, &v["conflicts"]), (200, &json!([])), "{v}");
        assert_eq!(h.source() == SOURCE, side == "keep");
        assert_eq!(h.program(), before, "the Miniserver is as it was");
        // the app's file is still there, and nothing new
        let v = h.check().await;
        assert_eq!(
            (&v["changes"], &v["conflicts"]),
            (&json!([]), &json!([])),
            "{v}"
        );

        // something else in the app meanwhile
        h.draft("Buch").await;
        let other = custom("<C Type=\"DayTimer\" U=\"0f000000-0000-0009-ffff000000000000\"/>");
        h.ms.later.lock().unwrap().push(other);
        let (status, e) = h
            .send("POST", "save", Some(json!({"confirmed": true})))
            .await;
        assert_eq!(status, 200, "{e}");
        assert!(h.saved().await["error"].is_string());
        assert_eq!(h.program(), before);
        *h.ms.custom.lock().unwrap() = vec![app];
        h.ms.later.lock().unwrap().clear();

        let (status, e) = h
            .send("POST", "save", Some(json!({"confirmed": true})))
            .await;
        assert_eq!(status, 200, "{e}");
        assert_eq!(h.saved().await["error"], Value::Null);
        let xml = h.program();
        let at = xml.find("Name=\"Buch\"").unwrap();
        let tag = &xml[at..at + xml[at..].find('>').unwrap()];
        assert_eq!(tag.contains(" Q1=\"0\""), side == "take", "{tag}");
        let v = h.check().await;
        assert_eq!(
            (&v["changes"], &v["conflicts"]),
            (&json!([]), &json!([])),
            "{v}"
        );
    }
}

#[tokio::test]
async fn a_rule_made_in_the_app_is_kept() {
    let h = build("127.0.0.1:0", Duration::ZERO, true).await;
    let uuid = "20977539-0091-1f77-ffff504f94112233";
    let rule = rule_xml(0x77, "Neu in der App").replace(
        "Px=\"5952\" Py=\"768\" Px2=\"8640\" Py2=\"1656\"",
        "WF=\"16793600\"",
    );
    h.ms.custom.lock().unwrap().push(custom(
        &rule.replace("</IoData>", "</IoData><TPC UL=\"\" GL=\"\"/>"),
    ));
    let v = h.check().await;
    assert_eq!(v["app"], json!([]), "{v}");
    assert_eq!(
        v["changes"],
        json!(["Automatic rule Neu in der App: new"]),
        "{v}"
    );
    let (status, v) = h.settle(json!({}), true).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(h.check().await["changes"], json!([]));
    h.draft("Buch").await;
    let s = h.save().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let xml = h.program();
    assert!(xml.contains(uuid) && xml.contains("Buch"));
    assert!(!xml.contains("<TPC"));
    assert_eq!(h.check().await["changes"], json!([]));
}

#[tokio::test]
async fn the_pages_of_the_program() {
    let h = build("127.0.0.1:0", Duration::ZERO, true).await;
    let (status, pages) = h.send("GET", "pages", None).await;
    assert_eq!(status, 200, "{pages}");
    let has_light = |p: &&Value| {
        let blocks = p["blocks"].as_array().unwrap();
        blocks.iter().any(|b| b["uuid"] == LIGHT)
    };
    let page = pages.as_array().unwrap().iter().find(has_light).unwrap();
    assert_eq!(page["changes"], 0);
    let path = format!("pages/{}", page["uuid"].as_str().unwrap());
    let status_of = |p: &Value| -> Value {
        let blocks = p["blocks"].as_array().unwrap();
        blocks.iter().find(|b| b["uuid"] == LIGHT).unwrap()["status"].clone()
    };
    assert_eq!(status_of(&h.send("GET", &path, None).await.1), Value::Null);
    h.draft("Buch").await;
    assert_eq!(status_of(&h.send("GET", &path, None).await.1), "changed");
    let (_, pages) = h.send("GET", "pages", None).await;
    let page = pages.as_array().unwrap().iter().find(has_light).unwrap();
    assert_eq!(page["changes"], 1);

    let (status, block) = h.send("GET", &format!("block/{LIGHT}"), None).await;
    assert_eq!((status, &block["block"]["uuid"]), (200, &json!(LIGHT)));
    let (status, _) = h.send("GET", "pages/nothing", None).await;
    assert_eq!(status, 404);
}

/// Somebody makes a user in the app.
fn new_user(ms: &Fake) {
    let uuid = crate::push_users::tests::BOB;
    let xml = format!(
        "<C Type=\"User\" V=\"179\" U=\"{uuid}\" Title=\"bob\" WF=\"16793600\" UsR=\"32\" LastEdit=\"9\"><HP H=\"aa\" Sc=\"3\" S=\"bb\" Alg=\"1\"/></C>"
    );
    let data = archive::compress_loxcc(xml.as_bytes()).unwrap();
    (ms.custom.lock().unwrap()).push((format!("{uuid}.LoxCC"), data));
    (ms.users.lock().unwrap()).push(crate::push_users::tests::user(uuid, "bob", 9));
}

#[tokio::test]
async fn a_user_made_in_the_app_is_taken_over() {
    let h = start().await;
    new_user(&h.ms);
    let v = h.check().await;
    assert_eq!(v["app"][0]["title"], "User bob", "{v}");
    assert_eq!(v["app"][0]["lines"][0], "+ New");
    assert_eq!(v["app"][0]["can_take"], true);

    // nothing else saves meanwhile
    h.draft("Buch").await;
    assert!(
        h.save().await["error"]
            .as_str()
            .unwrap()
            .contains("outside")
    );

    let checked = h.get("outside").await["checked"].clone();
    let take = |confirmed: bool| json!({"checked": checked, "confirmed": confirmed});
    let (status, _) = h.send("POST", "outside/app", Some(take(false))).await;
    assert_eq!(status, 422);

    // not what the person saw
    new_user(&h.ms);
    let (status, e) = h.send("POST", "outside/app", Some(take(true))).await;
    assert_eq!(status, 200, "{e}");
    assert!(h.saved().await["error"].is_string());
    assert!(!h.program().contains("Title=\"bob\""));
    h.ms.custom.lock().unwrap().pop();
    h.ms.users.lock().unwrap().pop();

    h.check().await;
    let checked = h.get("outside").await["checked"].clone();
    let body = json!({"checked": checked, "confirmed": true});
    let (status, e) = h.send("POST", "outside/app", Some(body)).await;
    assert_eq!(status, 200, "{e}");
    assert_eq!(h.saved().await["error"], Value::Null);
    assert!(h.program().contains("Title=\"bob\" WF=\"16384\""));
    assert!(h.program().contains("Buch"));
    assert_eq!(h.get("outside").await["app"], json!([]));
    assert_eq!(h.check().await["app"], json!([]));
}

#[tokio::test]
async fn taking_over_a_user_alone_is_a_save() {
    let h = start().await;
    new_user(&h.ms);
    let checked = h.check().await["checked"].clone();
    let body = json!({"checked": checked, "confirmed": true});
    h.send("POST", "outside/app", Some(body)).await;
    assert_eq!(h.saved().await["error"], Value::Null);
    let saves = h.get("saves").await;
    assert_eq!(saves[0]["subject"], "Take over changes from the app");
    assert_eq!(saves[0]["can_undo"], false);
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
///
/// `LOX_DEMO` is what changed outside: `git`, `config`, `version`, `app` or `users`. `ai` adds an
/// assistant that follows a script.
///
/// To try the assistant with a language model and another house:
/// `LOX_DEMO_PROJECT=<dir> LOX_WEB_AI_URL=… LOX_WEB_AI_MODEL=… LOX_WEB_AI_KEY=…`.
/// It works on a copy, and never connects to a Miniserver. The rooms come from
/// the newest backup ZIP next to the project's base.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn demo() {
    let listen = std::env::var("LOX_DEMO_LISTEN").unwrap_or("127.0.0.1:8490".into());
    let h = match ai::demo(&listen).await {
        Some(h) => h,
        None => build(&listen, Duration::from_secs(1), true).await,
    };
    println!("{}", h.root.display());
    match std::env::var("LOX_DEMO").as_deref() {
        Ok("git") => {
            let other = h.other();
            h.draft("Buch").await;
            other.push(
                &[(
                    "pages/licht.loxl",
                    &SOURCE.replace("\"Lesen\":", "\"Roman\" was \"Lesen\":"),
                )],
                "Rename a mood",
            );
        }
        Ok("version") => {
            h.config("ConfigVersion=\"1", "ConfigVersion=\"2");
        }
        Ok("config") => {
            h.with_limits().await;
            let (from, to) = lesen(&h.program().replace("Buch", "Lesen"));
            h.config(&from.replace("Lesen", "Buch"), &to.replace("Lesen", "Buch"));
            h.config("Title=\"LED-Streifen\"", "Title=\"Streifen\"");
            h.set("Zu nass", "Def=\"70\"", "Def=\"65\"");
        }
        Ok("users") => new_user(&h.ms),
        Ok("app") => {
            let xml = format!("<C Type=\"LightController2\" U=\"{LIGHT}\"/>");
            let data = archive::compress_loxcc(xml.as_bytes()).unwrap();
            h.ms.custom
                .lock()
                .unwrap()
                .push((format!("{LIGHT}.LoxCC"), data));
            h.draft("Buch").await;
        }
        _ => {}
    }
    std::future::pending::<()>().await;
}

// ── Trying moods ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_mood_can_be_tried_on_the_lamps() {
    let mut st = structure();
    let mut subs = serde_json::Map::new();
    for (n, typ) in [(1, "Switch"), (2, "ColorPickerV2")] {
        let sub = json!({"name": "Lampe", "type": typ, "states": {}});
        subs.insert(format!("{LIGHT}/AI{n}"), sub);
    }
    st["controls"][LIGHT]["subControls"] = subs.into();
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path(), SOURCE);
    let h = house_at("127.0.0.1:0", Duration::ZERO, dir, file, Some(st), None).await;
    let levels = |kelvin: u16| {
        Some(json!({"levels": {
            "1": {"kind": "on"},
            "2": {"kind": "white", "percent": 40, "kelvin": kelvin},
            "9": {"kind": "on"},
        }}))
    };
    let (status, v) = h.send("POST", &format!("try/{LIGHT}"), None).await;
    assert_eq!(status, 200, "{v}");
    let path = format!("try/{}", v["id"].as_str().unwrap());
    for kelvin in [2700, 2700, 4000] {
        assert_eq!(h.send("PUT", &path, levels(kelvin)).await.0, 200);
    }
    assert_eq!(h.send("PUT", &path, levels(100)).await.0, 422);
    assert_eq!(h.send("DELETE", &path, None).await.0, 200);
    assert_eq!(
        *h.ms.commands.lock().unwrap(),
        [
            "AI1/on",
            "AI2/temp(40,2700)",
            "AI2/temp(40,4000)",
            "changeTo/1"
        ]
        .map(|c| format!("{LIGHT}/{c}"))
    );
    // late messages change nothing
    assert_eq!(h.send("PUT", &path, levels(3000)).await.0, 410);
    assert_eq!(h.send("DELETE", &path, None).await.0, 200);
    assert_eq!(h.ms.commands.lock().unwrap().len(), 4);
    // nothing of it is in the draft
    assert_eq!(h.get("draft").await["files"], json!({}));

    // somebody else tries: the first one's lamps go back
    let (_, v) = h.send("POST", &format!("try/{LIGHT}"), None).await;
    let path = format!("try/{}", v["id"].as_str().unwrap());
    h.send("PUT", &path, levels(2700)).await;
    let (status, _) = h.send("POST", &format!("try/{LIGHT}"), None).await;
    assert_eq!(status, 200);
    let last = h.ms.commands.lock().unwrap().last().cloned();
    assert_eq!(last, Some(format!("{LIGHT}/changeTo/1")));
    assert_eq!(h.send("PUT", &path, levels(2700)).await.0, 410);

    assert_eq!(h.send("POST", "try/nothing", None).await.0, 422);
}
