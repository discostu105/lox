//! End-to-end tests of `loxl rename` through the real binary: source and
//! lockfile move together, identities survive, and the verification gate
//! distinguishes byte-identical renames from Title-label changes.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PERIPHERY: &str = "\
# Externe Objekte gehören Loxone Config.

extern aussentemp = VirtualIn(iname: \"VI1\")
extern wind_alarm = VirtualIn(iname: \"VI2\")
extern sonne = VirtualIn(iname: \"VI3\")
extern jal_sued = AutoJalousie(title: \"Beschattung Süd\")
";

const SUED: &str = "\
# sonne und aussentemp speisen das Gatter.

let temp_schwelle = 28

temp_hoch = GreaterEqual(
\t\"Temp über 28\",
\tIn1: aussentemp.Q,
\tIn2: temp_schwelle,
)

beschatten = And(
\tIn1: temp_hoch.Q,
\tIn2: sonne.Q,
)

jal_sued.AutoShade <- beschatten.Q
jal_sued.Safety <- wind_alarm.Q

jal_sued.TargetPos = 70
";

fn loxl(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_loxl"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run loxl")
}

fn assert_ok(out: &Output, what: &str) -> String {
    assert!(
        out.status.success(),
        "{what} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_err(out: &Output, needle: &str, what: &str) {
    assert!(!out.status.success(), "{what}: expected failure");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(stderr.contains(needle), "{what}: stderr: {stderr}");
}

fn make_project(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/examples/configs/haus.Loxone"),
        dir.join("haus.Loxone"),
    )
    .unwrap();
    std::fs::write(
        dir.join("lox.toml"),
        "base = \"haus.Loxone\"\n\
         module = \"src\"\n\
         lock = \"haus.lock.json\"\n\
         serial = \"504F94112233\"\n\
         page = \"Beschattung\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/_periphery.loxl"), PERIPHERY).unwrap();
    std::fs::write(dir.join("src/sued.loxl"), SUED).unwrap();
    dir
}

#[test]
fn rename_moves_source_lock_and_output_together() {
    let dir = make_project("rename-e2e");
    assert_ok(&loxl(&dir, &["compile"]), "baseline compile");
    let out_before = std::fs::read(dir.join("out.Loxone")).unwrap();
    let lock_before = std::fs::read_to_string(dir.join("haus.lock.json")).unwrap();
    assert!(lock_before.contains("\"sonne\""));

    // Extern rename: nothing in the output derives from the slug.
    let stdout = assert_ok(
        &loxl(&dir, &["rename", "sonne", "sonnenschein"]),
        "rename extern",
    );
    assert!(stdout.contains("byte-identical"), "stdout: {stdout}");
    assert_eq!(out_before, std::fs::read(dir.join("out.Loxone")).unwrap());
    let periphery = std::fs::read_to_string(dir.join("src/_periphery.loxl")).unwrap();
    assert!(periphery.contains("extern sonnenschein = VirtualIn"));
    let sued = std::fs::read_to_string(dir.join("src/sued.loxl")).unwrap();
    assert!(sued.contains("In2: sonnenschein.Q"));
    assert!(
        sued.contains("# sonnenschein und aussentemp speisen das Gatter."),
        "comment not renamed: {sued}"
    );
    let lock = std::fs::read_to_string(dir.join("haus.lock.json")).unwrap();
    assert!(lock.contains("\"sonnenschein\""));
    assert!(!lock.contains("\"sonne\""), "stale lock key: {lock}");

    // Labeled block rename: the explicit Title stays, bytes stay.
    let stdout = assert_ok(
        &loxl(&dir, &["rename", "temp_hoch", "temp_ueber_schwelle"]),
        "rename labeled block",
    );
    assert!(stdout.contains("byte-identical"), "stdout: {stdout}");
    assert_eq!(out_before, std::fs::read(dir.join("out.Loxone")).unwrap());
    let lock = std::fs::read_to_string(dir.join("haus.lock.json")).unwrap();
    assert!(lock.contains("\"temp_ueber_schwelle\""));

    // Auto-labeled block rename: Title = slug, so exactly that changes.
    let stdout = assert_ok(
        &loxl(&dir, &["rename", "beschatten", "beschattung_an"]),
        "rename auto-labeled block",
    );
    assert!(stdout.contains("1 Title label"), "stdout: {stdout}");
    let out_after = std::fs::read(dir.join("out.Loxone")).unwrap();
    assert_ne!(out_before, out_after);
    let changed = String::from_utf8_lossy(&out_after);
    assert!(changed.contains("Title=\"beschattung_an\""));

    // After every rename the pair is current: a recompile is a no-op on
    // lock and output alike.
    let lock_after = std::fs::read(dir.join("haus.lock.json")).unwrap();
    assert_ok(&loxl(&dir, &["compile"]), "recompile after renames");
    assert_eq!(
        lock_after,
        std::fs::read(dir.join("haus.lock.json")).unwrap()
    );
    assert_eq!(out_after, std::fs::read(dir.join("out.Loxone")).unwrap());
    assert_ok(&loxl(&dir, &["check"]), "check after renames");
}

#[test]
fn rename_refusals_leave_everything_untouched() {
    let dir = make_project("rename-refusals");
    assert_ok(&loxl(&dir, &["compile"]), "baseline compile");
    let snapshot = |d: &Path| {
        (
            std::fs::read_to_string(d.join("src/_periphery.loxl")).unwrap(),
            std::fs::read_to_string(d.join("src/sued.loxl")).unwrap(),
            std::fs::read_to_string(d.join("haus.lock.json")).unwrap(),
        )
    };
    let before = snapshot(&dir);

    assert_err(
        &loxl(&dir, &["rename", "nixda", "doch"]),
        "not declared",
        "unknown old slug",
    );
    assert_err(
        &loxl(&dir, &["rename", "sonne", "wind_alarm"]),
        "already declared",
        "collision",
    );
    assert_err(
        &loxl(&dir, &["rename", "sonne", "and"]),
        "reserved",
        "reserved word",
    );
    assert_err(
        &loxl(&dir, &["rename", "sonne", "Sonne"]),
        "invalid slug",
        "uppercase",
    );
    assert_eq!(before, snapshot(&dir), "a refused rename must not write");

    // An out-of-sync pair is refused too: touch the module, don't compile.
    let sued = std::fs::read_to_string(dir.join("src/sued.loxl")).unwrap();
    std::fs::write(
        dir.join("src/sued.loxl"),
        sued.replace("TargetPos = 70", "TargetPos = 55"),
    )
    .unwrap();
    assert_err(
        &loxl(&dir, &["rename", "sonne", "sonnenschein"]),
        "not current",
        "stale lock",
    );
}

/// A template called from another file than its own: rename must see the
/// call as an instance, as the compile does, or a setting on one of its
/// blocks (`heiss.f.Formula = …`) fails as "not a template instance" and
/// nothing in the module can be renamed.
#[test]
fn rename_keeps_settings_on_instance_blocks() {
    let dir = make_project("rename-instance-setting");
    // The template and its call in different files, as in a real module.
    std::fs::write(
        dir.join("src/_vorlage.loxl"),
        "template Rechnen(eingang: input) -> (AQ: f.AQ1)\n\tf = Formula(In1: eingang)\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/rechnen.loxl"),
        "heiss = Rechnen(eingang: aussentemp.Q)\n\nheiss.f.Formula = \"I1 * 2\"\n",
    )
    .unwrap();
    assert_ok(&loxl(&dir, &["compile"]), "baseline compile");
    let out_before = std::fs::read(dir.join("out.Loxone")).unwrap();

    let stdout = assert_ok(
        &loxl(&dir, &["rename", "sonne", "sonnenschein"]),
        "rename next to an instance setting",
    );
    assert!(stdout.contains("byte-identical"), "stdout: {stdout}");
    assert_eq!(out_before, std::fs::read(dir.join("out.Loxone")).unwrap());

    assert_ok(
        &loxl(&dir, &["rename", "heiss", "doppelt"]),
        "rename the instance itself",
    );
    let src = std::fs::read_to_string(dir.join("src/rechnen.loxl")).unwrap();
    assert!(src.contains("doppelt.f.Formula = \"I1 * 2\""), "{src}");
    assert_ok(&loxl(&dir, &["check"]), "check after renames");
}
