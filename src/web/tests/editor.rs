//! Editing the source files.

use super::*;

const PROGRAM: &str = "int a = 1;\n";

impl House {
    pub(super) async fn edit(&self, file: &str, before: &str, after: &str) -> (u16, Value) {
        let body = json!({"file": file, "before": before, "after": after});
        self.send("PUT", "edit", Some(body)).await
    }

    /// Add a C program and save it.
    async fn with_program(&self) {
        let source = "prog = Code16(\"Prog\", Code: file(\"prog.c\"))\n";
        std::fs::write(self.root.join("pages/prog.loxl"), source).unwrap();
        std::fs::write(self.root.join("pages/prog.c"), PROGRAM).unwrap();
        git(&self.root, &["add", "."]);
        git(&self.root, &["commit", "-qm", "Program"]);
        self.draft("Buch").await;
        let s = self.save_anyway().await;
        assert_eq!(s["error"], Value::Null, "{s}");
    }

    /// Save something delicate.
    async fn save_anyway(&self) -> Value {
        let body = Some(json!({"confirmed": true}));
        let (status, v) = self.send("POST", "save", body).await;
        assert_eq!(status, 200, "{v}");
        self.saved().await
    }

    fn c(&self) -> String {
        std::fs::read_to_string(self.root.join("pages/prog.c")).unwrap()
    }
}

#[tokio::test]
async fn a_c_program_is_saved_and_undone() {
    let h = start().await;
    h.with_program().await;
    assert!(h.program().contains("int a = 1;"));
    assert_eq!(h.edit("prog.c", PROGRAM, "int a = 2;\n").await.0, 200);
    let d = h.get("draft").await;
    assert_eq!(d["error"], Value::Null);
    // it counts in the compile
    assert!(
        d["changes"]["other"]
            .as_array()
            .is_some_and(|o| !o.is_empty()),
        "{d}"
    );
    assert_eq!(h.c(), PROGRAM, "on disk it is as it was");

    *h.ms.fails.lock().unwrap() = true;
    assert!(h.save_anyway().await["error"].is_string());
    assert_eq!(h.c(), PROGRAM);
    *h.ms.fails.lock().unwrap() = false;

    let s = h.save_anyway().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    assert_eq!(h.c(), "int a = 2;\n");
    assert!(h.program().contains("int a = 2;"));
    assert_eq!(git(&h.root, &["status", "--porcelain"]), "");

    let saves = h.get("saves").await;
    let commit = saves[0]["commit"].as_str().unwrap();
    assert_eq!(saves[0]["can_undo"], true);
    let undo = format!("saves/{commit}/undo");
    assert_eq!(h.send("POST", &undo, None).await.0, 422, "delicate");
    let yes = Some(json!({"confirmed": true}));
    assert_eq!(h.send("POST", &undo, yes).await.0, 200);
    assert_eq!(h.saved().await["error"], Value::Null);
    assert_eq!(h.c(), PROGRAM);
    assert!(h.program().contains("int a = 1;"));
}

#[tokio::test]
async fn a_c_program_goes_on_top_of_changes_from_outside() {
    let h = start().await;
    h.with_program().await;
    let other = h.other();
    let text = "// top\n\n\n\n\n\n// end\n";
    h.edit("prog.c", PROGRAM, text).await;
    h.save_anyway().await;

    // from git, in the same file
    h.edit("prog.c", text, &text.replace("top", "mine")).await;
    git(&other.copy, &["pull", "-q"]);
    other.push(&[("pages/prog.c", &text.replace("end", "theirs"))], "C");
    assert_eq!(h.check().await["files"], json!([]));
    let d = h.get("draft").await;
    let both = "// mine\n\n\n\n\n\n// theirs\n";
    assert_eq!(d["files"]["prog.c"]["after"], both);

    // from Loxone Config
    h.config("Title=\"LED-Streifen\"", "Title=\"Streifen\"");
    let found = h.check().await;
    assert_ne!(found["changes"], json!([]), "{found}");
    let (status, v) = h.settle(json!({}), true).await;
    assert_eq!(status, 200, "{v}");
    let d = h.get("draft").await;
    assert_eq!(d["files"]["prog.c"]["after"], both);
}

#[tokio::test]
async fn two_pages_edit_the_same_file() {
    let h = start().await;
    let (mine, theirs) = (format!("{SOURCE}# mine\n"), format!("{SOURCE}# theirs\n"));
    assert_eq!(h.edit("licht.loxl", SOURCE, &theirs).await.0, 200);
    let (status, v) = h.edit("licht.loxl", SOURCE, &mine).await;
    assert_eq!((status, &v["now"]), (412, &json!(theirs)));
    assert_eq!(h.get("draft").await["files"]["licht.loxl"]["after"], theirs);
    // now that it knows
    assert_eq!(h.edit("licht.loxl", &theirs, &mine).await.0, 200);

    let discard = |now: &str| json!({"file": "licht.loxl", "now": now});
    let (status, _) = h.send("DELETE", "edit", Some(discard(&theirs))).await;
    assert_eq!(status, 412);
    let (status, _) = h.send("DELETE", "edit", Some(discard(&mine))).await;
    assert_eq!(status, 200);
    assert_eq!(h.get("draft").await["files"], json!({}));
    assert_eq!(h.send("DELETE", "edit", Some(discard(SOURCE))).await.0, 422);
}

#[tokio::test]
async fn a_mistake_is_kept_and_cannot_be_saved() {
    let h = start().await;
    let wrong = SOURCE.replace("licht.moods = abend", "licht.moods = morgen");
    assert_eq!(h.edit("licht.loxl", SOURCE, &wrong).await.0, 200);
    let d = h.get("draft").await;
    assert_eq!(d["files"]["licht.loxl"]["after"], wrong);
    assert!(d["error"].as_str().unwrap().contains("morgen"), "{d}");
    assert!(h.save().await["error"].is_string());
    assert_eq!(h.source(), SOURCE);
    // mixed with a simple edit, once it is right again
    h.edit("licht.loxl", &wrong, &format!("{SOURCE}# evening\n"))
        .await;
    h.draft("Buch").await;
    let after = h.get("draft").await["files"]["licht.loxl"]["after"].clone();
    let after = after.as_str().unwrap();
    assert!(after.contains("Buch") && after.contains("# evening"));
    assert_eq!(h.save().await["error"], Value::Null);
}

#[tokio::test]
async fn something_delicate_needs_a_confirmation() {
    let h = start().await;
    let with = format!("{SOURCE}tor = Not(\"Garage door\")\n");
    h.edit("licht.loxl", SOURCE, &with).await;
    let d = h.get("draft").await;
    let lines = d["delicate"].as_array().unwrap();
    assert!(lines[0].as_str().unwrap().contains("Garage door"), "{d}");
    assert_eq!(h.send("POST", "save", None).await.0, 422);
    assert_eq!(h.save_anyway().await["error"], Value::Null);

    h.draft("Buch").await;
    assert_eq!(h.get("draft").await["delicate"], json!([]));
    assert_eq!(h.save().await["error"], Value::Null);
}

#[tokio::test]
async fn a_c_program_is_delicate_among_other_changes() {
    let h = start().await;
    h.with_program().await;
    h.draft("Lesen hell").await;
    assert_eq!(h.get("draft").await["delicate"], json!([]));
    h.edit("prog.c", PROGRAM, "int a = 2;\n").await;
    let d = h.get("draft").await;
    assert!(d["files"]["licht.loxl"].is_object(), "{d}");
    let lines = d["delicate"].to_string();
    assert!(lines.contains("Prog"), "{lines}");
}

#[tokio::test]
async fn files_come_once() {
    let h = start().await;
    let get = async |have: Value| {
        let (status, v) = h.send("POST", "files", Some(json!({"have": have}))).await;
        assert_eq!(status, 200, "{v}");
        v
    };
    let v = get(json!({})).await;
    let tag = |v: &Value| v["files"][0]["tag"].clone();
    assert_eq!(v["files"][0]["text"], SOURCE);
    let have = json!({"licht.loxl": tag(&v)});
    assert_eq!(get(have.clone()).await["files"][0]["text"], Value::Null);

    let new = format!("{SOURCE}# x\n");
    let (_, w) = h.edit("licht.loxl", SOURCE, &new).await;
    assert!(w["revision"].as_u64() > v["revision"].as_u64());
    let v = get(have).await;
    assert_eq!(v["files"][0]["text"], new);
    assert_eq!(v["files"][0]["before"], SOURCE);
    assert!(v["revision"].as_u64() >= w["revision"].as_u64());
}

impl House {
    async fn ask(&self, question: &str, body: Value) -> Value {
        let (status, v) = (self.send("POST", &format!("language/{question}"), Some(body))).await;
        assert_eq!(status, 200, "{v}");
        v
    }
}

/// A question about the first `|` in a text.
fn at(text: &str) -> Value {
    let at = text.find('|').unwrap();
    let line = text[..at].matches('\n').count() + 1;
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let column = text[start..at].encode_utf16().count();
    json!({"file": "licht.loxl", "text": text.replacen('|', "", 1), "line": line, "column": column})
}

#[tokio::test]
async fn mistakes_are_at_their_line() {
    let h = start().await;
    let wrong = SOURCE.replace("AQ1 on,", "AQ1 onn,");
    let q = json!({"file": "licht.loxl", "text": wrong});
    let v = h.ask("check", q).await;
    let p = &v["problems"][0];
    assert_eq!((&p["line"], &p["error"]), (&json!(8), &json!(true)), "{v}");

    // only a compile finds this one
    let wrong = SOURCE.replace("Licht Wohnzimmer\")", "Licht\")");
    let q = json!({"file": "licht.loxl", "text": wrong});
    assert_eq!(h.ask("check", q.clone()).await["problems"], json!([]));
    let v = h.ask("lint", q).await;
    let p = &v["problems"][0];
    assert_eq!((&p["line"], &p["error"]), (&json!(3), &json!(true)), "{v}");

    // the Changes page links there, also for a parse error
    for (wrong, line) in [(wrong, 3), (SOURCE.replace("AQ1 on,", "AQ1 onn,"), 8)] {
        let now = h.get("draft").await["files"]["licht.loxl"]["after"].clone();
        h.edit("licht.loxl", now.as_str().unwrap_or(SOURCE), &wrong)
            .await;
        let d = h.get("draft").await;
        assert_eq!(
            d["place"],
            json!({"file": "licht.loxl", "line": line}),
            "{d}"
        );
    }
}

#[tokio::test]
async fn the_editor_knows_the_language() {
    let h = start().await;
    let labels = |v: &Value| -> Vec<String> {
        let items = v["items"].as_array().unwrap().iter();
        items.map(|i| i["label"].as_str().unwrap().into()).collect()
    };
    let v = h
        .ask("complete", at(&format!("{SOURCE}x = And(In1: li|)\n")))
        .await;
    assert!(labels(&v).contains(&"licht".to_string()), "{v}");
    assert_eq!(v["from"], 13);
    // a room has any letters
    let v = h
        .ask("complete", at(&format!("{SOURCE}licht.room = \"W|\"\n")))
        .await;
    assert!(labels(&v).contains(&"Wohnzimmer".to_string()), "{v}");
    assert_eq!(v["from"], 14);

    let v = h.ask("hover", at(&format!("{SOURCE}x = A|nd()\n"))).await;
    assert!(v["text"].as_str().unwrap().contains("Logic AND"), "{v}");
    let v = h
        .ask("definition", at(&SOURCE.replace("= abend", "= ab|end")))
        .await;
    assert_eq!((&v["file"], &v["line"]), (&json!("licht.loxl"), &json!(6)));
    let v = h
        .ask(
            "references",
            at(&SOURCE.replace("licht.moods", "li|cht.moods")),
        )
        .await;
    assert_eq!(v["places"].as_array().unwrap().len(), 2, "{v}");
    let v = h
        .ask("format", json!({"file": "licht.loxl", "text": "x=Not()"}))
        .await;
    assert!(v["text"].as_str().unwrap().starts_with("x = Not("), "{v}");

    for (q, why) in [
        (json!({"file": "../lox.toml", "text": ""}), "no file"),
        (json!({"file": "licht.loxl", "text": "x = "}), "mistake"),
    ] {
        let (status, v) = h.send("POST", "language/format", Some(q)).await;
        assert_eq!(status, 422);
        assert!(v["error"].as_str().unwrap().contains(why), "{v}");
    }
}

#[tokio::test]
async fn another_name_leaves_the_program_as_it_is() {
    let h = start().await;
    h.with_limits().await;
    let before = h.program();
    let text = std::fs::read_to_string(h.root.join("pages/limits.loxl")).unwrap();
    let q = |line: usize, name: &str| json!({"file": "limits.loxl", "line": line, "column": 0, "name": name});
    let line = text.lines().position(|l| l.starts_with("kalt")).unwrap() + 1;
    for (name, why) in [("nass", "exists already"), ("a b", "a b"), ("end", "end")] {
        let (status, v) = h.send("POST", "language/rename", Some(q(line, name))).await;
        assert_eq!(status, 422);
        assert!(v["error"].as_str().unwrap().contains(why), "{v}");
    }
    h.ask("rename", q(line, "kuehl")).await;
    let after = h.get("draft").await["files"]["limits.loxl"]["after"].clone();
    let after = after.as_str().unwrap();
    assert!(
        after.contains("\nkuehl = Less(") && after.contains("\nmoved kalt -> kuehl\n"),
        "{after}"
    );
    assert!(after.contains("# by day"));
    assert_eq!(h.save().await["error"], Value::Null);
    assert_eq!(h.program(), before);
    // a name without a block
    let line = text.lines().position(|l| l.starts_with("let")).unwrap() + 1;
    let mut q = q(line, "grenze");
    q["column"] = json!(4);
    h.ask("rename", q).await;
    assert_eq!(h.save().await["error"], Value::Null);
    assert_eq!(h.program(), before);
}

/// The editor on a copy of a real project, without a Miniserver:
/// `LOX_DEMO_PROJECT=… cargo test web::tests::editor::demo -- --ignored`
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn demo() {
    let listen = std::env::var("LOX_DEMO_LISTEN").unwrap_or("127.0.0.1:8490".into());
    let file = FsPath::new(&std::env::var("LOX_DEMO_PROJECT").unwrap()).join("lox.toml");
    let base = std::fs::read(Project::load(&file).unwrap().base).unwrap();
    let ms = FakeRef(Arc::new(Fake {
        zip: Mutex::new(config_zip(&base)),
        ..Fake::default()
    }));
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_path_buf();
    let structure = json!({"msInfo": {"msName": "Demo"}, "rooms": {}, "controls": {}});
    let hub = tokio::task::spawn_blocking(move || hub::tests::hub_of(&d, &structure))
        .await
        .unwrap();
    let app = Arc::new(App {
        hub: Arc::new(hub),
        login: None,
        project: Some(std::fs::canonicalize(file).unwrap()),
        miniserver: Box::new(move || Box::new(ms.clone())),
        draft: Mutex::default(),
        busy: Arc::default(),
        draft_file: dir.path().join("draft.json"),
        saving: Mutex::default(),
        outside: Mutex::default(),
        kept: Mutex::default(),
        ai: None,
        trace: Default::default(),
        trying: Default::default(),
    });
    let l = tokio::net::TcpListener::bind(listen).await.unwrap();
    axum::serve(l, router(app)).await.unwrap();
}
