//! LightController2 circuits from source: `Circuit<n>: "switch"`,
//! `"dimmer"` or `"lumitech"` names the circuit after the actuator `AQ<n>`
//! drives and sets its kind in every mood, as Loxone Config's mood editor
//! does.

use loxone_config::logic::{CompileOptions, Module, compile, lint_circuits};
use loxone_config::uuid::parse_serial;
use loxone_config::{Lockfile, LoxoneDoc};

fn base() -> LoxoneDoc {
    LoxoneDoc::parse(&std::fs::read("examples/library/lighting/lighting.Loxone").unwrap()).unwrap()
}

fn opts() -> CompileOptions {
    CompileOptions {
        machine: parse_serial("504F94112233").unwrap(),
        mint_time_unix: 1_767_225_600,
        page_title: None,
        allow_removals: false,
        accept_version: None,
        relayout: Vec::new(),
    }
}

const HEAD: &str = "page \"Probe\" (room: \"Wohnzimmer\")\n\
                    extern relais2 = Actor(iname: \"Q2\")\n\
                    extern relais3 = Actor(iname: \"Q3\")\n\
                    extern led = TreeAactor(title: \"LED-Streifen\")\n";

fn build(doc: &LoxoneDoc, body: &str, lock: &mut Lockfile) -> Result<LoxoneDoc, String> {
    let module = Module::parse(&format!("{HEAD}{body}")).unwrap();
    compile(doc, &module, lock, &opts()).map_err(|e| e.to_string())
}

fn controller<'a>(doc: &'a LoxoneDoc, title: &str) -> &'a loxone_config::xml::Element {
    let o = doc
        .objects()
        .into_iter()
        .find(|o| o.title.as_deref() == Some(title))
        .unwrap();
    doc.element_at(&o.path).unwrap()
}

fn names(doc: &LoxoneDoc, title: &str) -> Vec<String> {
    controller(doc, title)
        .attrs
        .iter()
        .map(|a| a.name.clone())
        .collect()
}

/// `Q<n>` of every mood, in order.
fn column(doc: &LoxoneDoc, title: &str, n: usize) -> Vec<u32> {
    loxone_config::moods::Moods::read(controller(doc, title))
        .unwrap()
        .moods
        .iter()
        .map(|m| m.qs[n - 1])
        .collect()
}

const DIM: &str = "l1 = LightController2(\"L1\", Circuit1: \"dimmer\", Circuit2: \"switch\")\n\
                   relais2.In <- l1.AQ1\n\
                   relais3.In <- l1.AQ2\n";

#[test]
fn a_circuit_is_named_after_its_actuator() {
    let mut lock = Lockfile::new();
    let out = build(&base(), DIM, &mut lock).unwrap();
    let el = controller(&out, "L1");
    assert_eq!(el.attr("NameAI0"), Some("Aktor (Relais) 2"));
    assert_eq!(el.attr("PresM0"), Some("65535"));
    assert_eq!(el.attr("NameAI1"), Some("Aktor (Relais) 3"));
    assert_eq!(el.attr("CapAI0"), None);
    // In index order after `Nio=`, where the mood editor writes them (a
    // minted controller has no sequencing lists yet).
    let n = names(&out, "L1");
    let at = |k: &str| n.iter().position(|a| a == k).unwrap();
    assert!(at("Nio") < at("NameAI0"));
    assert!(at("NameAI0") < at("PresM0") && at("PresM0") < at("NameAI1"));
    assert!(at("NameAI1") < at("PresM1"));
    // The dimmer's moods carry prefix 1, the switch's prefix 0. The stock
    // "Viel Licht" goes to 0 % on the dimmer, as the editor's *Typ* does.
    assert_eq!(column(&out, "L1", 1), [1 << 28, 1 << 28]);
    assert_eq!(column(&out, "L1", 2), [1, 0]);

    // Compiled again onto its own output, nothing changes.
    let again = build(&out, DIM, &mut lock).unwrap();
    assert_eq!(again.to_bytes(), out.to_bytes());
}

#[test]
fn a_dimmer_takes_percentages() {
    let src = format!(
        "{DIM}moods abend\n\t\"Viel Licht\": AQ1 80%, AQ2 on\n\t\"Kino\": AQ1 20%\nend\n\
         l1.moods = abend\n"
    );
    let mut lock = Lockfile::new();
    let out = build(&base(), &src, &mut lock).unwrap();
    assert_eq!(
        column(&out, "L1", 1),
        [(1 << 28) + 80, (1 << 28) + 20, 1 << 28]
    );
    let module = Module::parse(&format!("{HEAD}{src}")).unwrap();
    assert!(lint_circuits(&module, &lock, &out).unwrap().is_empty());

    // Back to a switch: the prefix goes, and the moods are written anew.
    let switch = src
        .replace("\"dimmer\"", "\"switch\"")
        .replace("80%", "on")
        .replace("20%", "on");
    let out = build(&out, &switch, &mut lock).unwrap();
    assert_eq!(column(&out, "L1", 1), [1, 1, 0]);
    // The name stays: it is the controller's now.
    assert_eq!(
        controller(&out, "L1").attr("NameAI0"),
        Some("Aktor (Relais) 2")
    );
}

#[test]
fn a_name_loxone_config_gave_is_kept() {
    let mut lock = Lockfile::new();
    let out = build(&base(), DIM, &mut lock).unwrap();
    let mut gui = out.clone();
    let o = gui
        .objects()
        .into_iter()
        .find(|o| o.title.as_deref() == Some("L1"))
        .unwrap();
    gui.element_at_mut(&o.path)
        .unwrap()
        .set_attr("NameAI1", "Flurlicht");
    let again = build(&gui, DIM, &mut lock).unwrap();
    assert_eq!(controller(&again, "L1").attr("NameAI1"), Some("Flurlicht"));
}

#[test]
fn what_the_mood_editor_was_never_seen_to_do_is_refused() {
    for (body, want) in [
        (
            "l1 = LightController2(\"L1\", Circuit1: \"dimmer\")\n",
            "drives no actuator",
        ),
        (
            "l1 = LightController2(\"L1\", Circuit1: \"dimmer\")\n\
             relais2.In <- l1.AQ1\nrelais3.I <- l1.AQ1\n",
            "drives 2 objects",
        ),
        (
            "l1 = LightController2(\"L1\", Circuit1: \"dimmer\")\nled.I <- l1.AQ1\n",
            "colour actuator",
        ),
        (
            "l1 = LightController2(\"L1\", Circuit1: \"rgb\")\n",
            "not a circuit kind",
        ),
        (
            "l1 = LightController2(\"L1\", Circuit6: \"dimmer\")\n",
            "Circuit1 … Circuit5",
        ),
        (
            "l1 = LightController2(\"L1\", Circuit1: \"dimmer\")\n\
             g = And(In1: l1.AQ1)\n",
            "`\"lumitech\"`",
        ),
        (
            "l1 = LightController2(\"L1\", Circuit1: \"lumitech\")\n\
             relais2.In <- l1.AQ1\ng = And(In1: l1.AQ1)\n",
            "drives 2 objects",
        ),
    ] {
        let e = build(&base(), body, &mut Lockfile::new()).unwrap_err();
        assert!(e.contains(want), "{body}: {e}");
    }
}

#[test]
fn decompile_lifts_the_circuits() {
    use loxone_config::logic::{DecompileOptions, DecompileScope, decompile};
    let mut lock = Lockfile::new();
    let out = build(&base(), DIM, &mut lock).unwrap();
    let (m, _) = decompile(
        &out,
        &DecompileOptions {
            scope: DecompileScope::ManagedOnly,
            ..Default::default()
        },
    )
    .unwrap();
    let text = m.to_text();
    assert!(
        text.contains("Circuit1: \"dimmer\"") && text.contains("Circuit2: \"switch\""),
        "{text}"
    );
}

const LUMITECH: u32 = 5 << 28;

const COLOUR: &str = "l1 = LightController2(\"L1\", Circuit1: \"lumitech\", Circuit2: \"lumitech\", \
                      Circuit3: \"lumitech\")\n\
                      hue = And(In1: l1.AQ1)\n\
                      relais3.In <- l1.AQ3\n\
                      moods farben\n\
                      \t\"Viel Licht\": all on, AQ1 temp(100%, 3500K), AQ2 rgb(100, 50, 0)\n\
                      \t\"Dunkel\": AQ1 temp(50%, 2500K), AQ3 temp(10%, 2700K)\n\
                      end\n\
                      l1.moods = farben\n";

#[test]
fn a_lumitech_circuit_takes_colours_and_feeds_logic() {
    let mut lock = Lockfile::new();
    let out = build(&base(), COLOUR, &mut lock).unwrap();
    // Prefix 5 in every mood, the off mood included; the values packed
    // like the mood.
    assert_eq!(
        column(&out, "L1", 1),
        [LUMITECH + 201_003_500, LUMITECH + 200_502_500, LUMITECH]
    );
    assert_eq!(
        column(&out, "L1", 2),
        [LUMITECH + 50_100, LUMITECH, LUMITECH]
    );
    assert_eq!(
        column(&out, "L1", 3),
        [LUMITECH, LUMITECH + 200_102_700, LUMITECH]
    );
    // `all on` leaves the other circuits on, as switches.
    assert_eq!(column(&out, "L1", 4), [1, 0, 0]);
    // A circuit that feeds logic or nothing stays unnamed; one on a relay
    // is named after it.
    let el = controller(&out, "L1");
    assert_eq!(el.attr("NameAI0"), None);
    assert_eq!(el.attr("NameAI1"), None);
    assert_eq!(el.attr("NameAI2"), Some("Aktor (Relais) 3"));

    let again = build(&out, COLOUR, &mut lock).unwrap();
    assert_eq!(again.to_bytes(), out.to_bytes());
}

#[test]
fn a_circuit_turned_lumitech_is_cleared_and_rewritten() {
    let mut lock = Lockfile::new();
    let src =
        format!("{DIM}moods abend\n\t\"Viel Licht\": AQ1 80%, AQ2 on\nend\nl1.moods = abend\n");
    let out = build(&base(), &src, &mut lock).unwrap();
    assert_eq!(column(&out, "L1", 1), [(1 << 28) + 80, 1 << 28]);
    let lumitech = src
        .replace("Circuit1: \"dimmer\"", "Circuit1: \"lumitech\"")
        .replace("AQ1 80%", "AQ1 temp(80%, 3000K)");
    let out = build(&out, &lumitech, &mut lock).unwrap();
    assert_eq!(column(&out, "L1", 1), [LUMITECH + 200_803_000, LUMITECH]);
    // A percentage does not fit it.
    let e = build(
        &out,
        &src.replace("Circuit1: \"dimmer\"", "Circuit1: \"lumitech\""),
        &mut lock,
    )
    .unwrap_err();
    assert!(e.contains("`80%` does not fit"), "{e}");
}

#[test]
fn decompile_lifts_a_named_lumitech_circuit() {
    use loxone_config::logic::{DecompileOptions, DecompileScope, decompile};
    let mut lock = Lockfile::new();
    let out = build(&base(), COLOUR, &mut lock).unwrap();
    let (m, _) = decompile(
        &out,
        &DecompileOptions {
            scope: DecompileScope::ManagedOnly,
            ..Default::default()
        },
    )
    .unwrap();
    let text = m.to_text();
    let at = text.find("l1 = LightController2(").expect("l1");
    let l1 = &text[at..at + text[at..].find("\n)").unwrap()];
    // The unnamed ones keep their kind in the moods alone.
    assert!(l1.contains("Circuit3: \"lumitech\""), "{l1}");
    assert!(!l1.contains("Circuit1:"), "{l1}");
}
