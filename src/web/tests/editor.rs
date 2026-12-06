//! Editing the source files.

use super::*;

const PROGRAM: &str = "int a = 1;\n";

impl House {
    async fn edit(&self, file: &str, before: &str, after: &str) -> (u16, Value) {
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
        let s = self.save().await;
        assert_eq!(s["error"], Value::Null, "{s}");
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
    assert!(h.save().await["error"].is_string());
    assert_eq!(h.c(), PROGRAM);
    *h.ms.fails.lock().unwrap() = false;

    let s = h.save().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    assert_eq!(h.c(), "int a = 2;\n");
    assert!(h.program().contains("int a = 2;"));
    assert_eq!(git(&h.root, &["status", "--porcelain"]), "");

    let saves = h.get("saves").await;
    let commit = saves[0]["commit"].as_str().unwrap();
    assert_eq!(saves[0]["can_undo"], true);
    h.send("POST", &format!("saves/{commit}/undo"), None).await;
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
    h.save().await;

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
