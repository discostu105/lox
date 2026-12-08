//! What the language model must not see: keys, passwords, addresses, who may
//! open which door.
//!
//! It works line by line. The model sees [`HIDDEN`] instead of the value, and
//! [`Redactor::edit`] refuses to change, move, add or remove such a line.

use std::collections::BTreeSet;

use anyhow::{Result, bail};

pub const HIDDEN: &str = "⟦hidden⟧";

/// Values of these parameters and constants are hidden when they are text.
const KEYS: &[&str] = &[
    "addr",
    "auth",
    "body",
    "cmd",
    "cookie",
    "header",
    "host",
    "http",
    "key",
    "latitude",
    "longitude",
    "login",
    "mac",
    "mail",
    "phone",
    "post",
    "serial",
    "street",
    "town",
    "uri",
    "url",
    "user",
];

/// A line of code that says one of these is hidden whole.
const SECRET: &[&str] = &[
    "passw",
    "passphrase",
    "passcode",
    "pwd",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api key",
    "bearer",
    "credential",
    "kennwort",
    "geheim",
    "zugangscode",
];

/// The house's own settings that say where it is.
const PLACE: &[&str] = &["Street", "Town", "PostCode", "Latitude", "Longitude"];

pub struct Redactor {
    /// Hidden values, longest first
    values: Vec<String>,
    /// Users and groups
    people: Vec<String>,
}

struct Line {
    shown: String,
    /// The hidden texts, if any
    hidden: Vec<String>,
    /// About users and access
    people: bool,
}

impl Redactor {
    pub fn new<'a>(files: impl Iterator<Item = (&'a str, &'a str)>) -> Redactor {
        let (mut values, mut people) = (BTreeSet::new(), BTreeSet::new());
        for (name, text) in files {
            for l in lines(name, text) {
                if l.people {
                    people.extend(l.hidden);
                } else {
                    values.extend(l.hidden.into_iter().filter(|v| telling(v)));
                }
            }
        }
        let mut values: Vec<String> = values.into_iter().collect();
        values.sort_by_key(|v| std::cmp::Reverse(v.len()));
        Redactor {
            values,
            people: people.into_iter().filter(|p| !p.is_empty()).collect(),
        }
    }

    /// The lines of a file: what the model sees, and whether something is
    /// hidden in it.
    fn lines(&self, name: &str, text: &str) -> Vec<(String, bool)> {
        lines(name, text)
            .into_iter()
            .map(|l| {
                let mut shown = l.shown;
                for v in &self.values {
                    if shown.contains(v.as_str()) {
                        shown = shown.replace(v.as_str(), HIDDEN);
                    }
                }
                let hidden = shown.contains(HIDDEN);
                (shown, hidden)
            })
            .collect()
    }

    /// A file as the model sees it.
    pub fn file(&self, name: &str, text: &str) -> String {
        let shown: Vec<String> = self.lines(name, text).into_iter().map(|l| l.0).collect();
        shown.join("\n")
    }

    /// Any other text: errors, names, values.
    pub fn text(&self, text: &str) -> String {
        let mut text = self.values(text);
        for p in &self.people {
            text = text.replace(&format!("\"{p}\""), &format!("\"{HIDDEN}\""));
            text = text.replace(&format!("`{p}`"), &format!("`{HIDDEN}`"));
        }
        text.split_inclusive(char::is_whitespace)
            .map(|w| {
                let word = w.trim_end();
                if suspicious(word) {
                    format!("{HIDDEN}{}", &w[word.len()..])
                } else {
                    w.to_string()
                }
            })
            .collect()
    }

    /// The last net, for everything that goes out.
    pub fn values(&self, text: &str) -> String {
        self.values
            .iter()
            .fold(text.to_string(), |t, v| t.replace(v.as_str(), HIDDEN))
    }

    /// Replace `old`, which the model saw, with `new` in a file.
    pub fn edit(&self, name: &str, text: &str, old: &str, new: &str) -> Result<String> {
        let before = self.lines(name, text);
        let shown = self.file(name, text);
        if old.is_empty() {
            bail!("`old` is empty. Give the text to replace, and repeat it in `new` to insert.");
        }
        match shown.matches(old).count() {
            0 => bail!("`old` is not in {name}. Read the file and copy the text exactly."),
            1 => {}
            n => bail!("`old` is in {name} {n} times. Give more of the text around it."),
        }
        const NO: &str = "loxli hides this part: users, access, addresses and keys. You cannot change, move, add or remove such lines. Tell the user to do it in Source.";
        let kept: Vec<(&str, &str)> = text
            .split('\n')
            .zip(&before)
            .filter(|(_, l)| l.1)
            .map(|(original, l)| (original, l.0.as_str()))
            .collect();
        let mut left = kept.iter();
        let mut out = Vec::new();
        for line in shown.replacen(old, new, 1).split('\n') {
            if !line.contains(HIDDEN) {
                out.push(line.to_string());
                continue;
            }
            match left.next() {
                Some((original, shown)) if *shown == line => out.push(original.to_string()),
                _ => bail!(NO),
            }
        }
        if left.next().is_some() {
            bail!(NO);
        }
        let out = out.join("\n");
        // nor may a new line say something of the kind
        let after = self.lines(name, &out);
        let now = out.split('\n').zip(&after).filter(|(_, l)| l.1);
        if !now.map(|(o, _)| o).eq(kept.iter().map(|k| k.0)) {
            bail!(NO);
        }
        Ok(out)
    }
}

/// Whether a hidden value is worth looking for elsewhere: not a plain word.
fn telling(v: &str) -> bool {
    v.chars().count() >= 6 && v.chars().any(|c| !c.is_alphabetic() && !c.is_whitespace())
}

fn lines(name: &str, text: &str) -> Vec<Line> {
    let c = !name.ends_with(".loxl") && name.ends_with(".c");
    let mut set = false;
    text.split('\n')
        .map(|l| {
            if c {
                c_line(l)
            } else {
                logic_line(l, &mut set)
            }
        })
        .collect()
}

fn whole(line: &str, people: bool) -> Line {
    let mut hidden: Vec<String> = literals(line).into_iter().map(|l| l.2).collect();
    if hidden.is_empty() && !people {
        hidden.push(line.trim().to_string());
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    Line {
        shown: format!("{indent}{HIDDEN}"),
        hidden,
        people,
    }
}

/// A line of a C program. All its texts are hidden.
fn c_line(line: &str) -> Line {
    let low = line.to_lowercase();
    if SECRET.iter().any(|s| low.contains(s)) {
        return whole(line, false);
    }
    let found = literals(line);
    let mut shown = String::new();
    let mut at = 0;
    let mut hidden = Vec::new();
    for (start, end, value) in found {
        shown.push_str(&line[at..start]);
        if value.is_empty() || value == HIDDEN {
            shown.push_str(&line[start..end]);
        } else {
            shown.push_str(&format!("\"{HIDDEN}\""));
            // formats and the like are no secrets elsewhere
            if suspicious(&value) {
                hidden.push(value);
            }
        }
        at = end;
    }
    shown.push_str(&line[at..]);
    if shown
        .replace(HIDDEN, "")
        .split_whitespace()
        .any(suspicious_word)
    {
        return whole(line, false);
    }
    Line {
        shown,
        hidden,
        people: false,
    }
}

fn logic_line(line: &str, set: &mut bool) -> Line {
    let (code, comment) = split_comment(line);
    let t = code.trim();
    if *set {
        *set = t != "end";
        return whole(line, true);
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    if let ["access" | "recipients", name, ..] = words[..]
        && !name.starts_with(['=', '.', '<', '-', '('])
    {
        *set = !t.ends_with(" end");
        return whole(line, true);
    }
    if ["user \"", "group \"", "user\"", "group\""]
        .iter()
        .any(|w| t.starts_with(w))
        || {
            let c: String = t.split_whitespace().collect();
            [".access=", ".recipients=", ".access<-", ".recipients<-"]
                .iter()
                .any(|w| c.contains(w))
                || ["access:", "recipients:"].iter().any(|w| c.contains(w))
        }
    {
        return whole(line, true);
    }
    let low = code.to_lowercase();
    let outside_text = strip_literals(&low);
    if SECRET.iter().any(|s| low.contains(s))
        || outside_text
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "pin")
        || PLACE.iter().any(|p| {
            t.split(&format!(".{p}"))
                .skip(1)
                .any(|r| r.trim_start().starts_with('='))
        })
    {
        return whole(line, false);
    }
    let mut shown = String::new();
    let mut hidden = Vec::new();
    let mut at = 0;
    for (start, end, value) in literals(code) {
        let secret =
            !value.is_empty() && (suspicious(&value) || hidden_key(key_of(&code[..start])));
        shown.push_str(&code[at..start]);
        if secret {
            shown.push_str(&format!("\"{HIDDEN}\""));
            hidden.push(value);
        } else {
            shown.push_str(&code[start..end]);
        }
        at = end;
    }
    shown.push_str(&code[at..]);
    if tells(comment) {
        hidden.push(comment.trim_start_matches('#').trim().to_string());
        shown.push_str(&format!("# {HIDDEN}"));
    } else {
        shown.push_str(comment);
    }
    Line {
        shown,
        hidden,
        people: false,
    }
}

/// A comment with a secret in it.
fn tells(comment: &str) -> bool {
    let low = comment.to_lowercase();
    let digits = low
        .split(|c: char| !c.is_ascii_digit())
        .any(|d| d.len() >= 4);
    SECRET.iter().any(|s| low.contains(s))
        || (digits
            && low
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| ["code", "pin", "tag", "nfc", "key", "login"].contains(&w)))
        || comment.split_whitespace().any(suspicious)
}

/// Code and comment, at the first `#` outside a text.
fn split_comment(line: &str) -> (&str, &str) {
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '#' if !quoted => return line.split_at(i),
            _ => {}
        }
    }
    (line, "")
}

/// The texts in quotes: start, end, content.
fn literals(code: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut open: Option<usize> = None;
    let mut escaped = false;
    for (i, c) in code.char_indices() {
        match (open, c) {
            (Some(_), _) if escaped => escaped = false,
            (Some(_), '\\') => escaped = true,
            (Some(s), '"') => {
                out.push((s, i + 1, code[s + 1..i].to_string()));
                open = None;
            }
            (None, '"') => open = Some(i),
            _ => {}
        }
    }
    // a text that goes on in the next line
    if let Some(s) = open {
        out.push((s, code.len(), code[s + 1..].to_string()));
    }
    out
}

fn strip_literals(code: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (s, e, _) in literals(code) {
        out.push_str(&code[at..s]);
        at = e;
    }
    out + &code[at..]
}

/// The name in front of a value: `Address: "…"`, `let key = "…"`.
fn key_of(before: &str) -> &str {
    let b = before.trim_end();
    let Some(b) = b.strip_suffix([':', '=']) else {
        return "";
    };
    let b = b.trim_end();
    let start = b
        .rfind(|c: char| !c.is_alphanumeric() && c != '_')
        .map_or(0, |i| i + b[i..].chars().next().map_or(1, char::len_utf8));
    &b[start..]
}

fn hidden_key(key: &str) -> bool {
    let key = key.to_lowercase();
    !key.is_empty() && KEYS.iter().any(|k| key.contains(k))
}

/// Whether a text looks like an address, a key or the like.
fn suspicious(s: &str) -> bool {
    let low = s.to_lowercase();
    s.contains("://")
        || (s.starts_with('/')
            && s.len() > 1
            && s.chars().nth(1).is_some_and(char::is_alphanumeric))
        || (s.contains('=') && (s.contains('&') || s.contains('?')))
        || SECRET
            .iter()
            .any(|w| low.contains(&format!("{w}=")) || low.contains(&format!("{w}:")))
        || s.split_whitespace().any(suspicious_word)
}

fn suspicious_word(w: &str) -> bool {
    if w.contains("://") {
        return true;
    }
    // a mail address, or name:password@host
    if let Some((a, b)) = w.split_once('@')
        && a.ends_with(char::is_alphanumeric)
        && b.contains('.')
    {
        return true;
    }
    if w.split(|c: char| !c.is_ascii_digit() && c != '.')
        .any(|n| n.parse::<std::net::Ipv4Addr>().is_ok())
    {
        return true;
    }
    w.split(|c: char| !c.is_ascii_alphanumeric() && !"_-+=".contains(c))
        .any(|t| t.len() >= 16 && !is_uuid(t) && random(t))
        // colons or dashes between hex pairs: the number of a tag or a network card
        || [':', '-'].iter().any(|sep| {
            let p: Vec<&str> = w.trim_matches(['"', ',', '.']).split(*sep).collect();
            p.len() >= 4 && p.iter().all(|x| x.len() == 2 && x.bytes().all(|b| b.is_ascii_hexdigit()))
        })
}

fn is_uuid(t: &str) -> bool {
    let p: Vec<&str> = t.split('-').collect();
    let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    let sizes: Vec<usize> = p.iter().map(|x| x.len()).collect();
    p.iter().all(|x| hex(x)) && (sizes == [8, 4, 4, 16] || sizes == [8, 4, 4, 4, 12])
}

/// Not made of words: digits and letters, or cases, change back and forth.
fn random(t: &str) -> bool {
    let kind = |c: char| match c {
        'a'..='z' => 0,
        'A'..='Z' => 1,
        '0'..='9' => 2,
        _ => 3,
    };
    let mut turns = 0;
    let mut last = None;
    for k in t.chars().map(kind) {
        // Upper to lower is how a word starts.
        if let Some(l) = last
            && l != k
            && k != 3
            && l != 3
            && !(l == 1 && k == 0)
        {
            turns += 1;
        }
        last = Some(k);
    }
    turns >= 4 || (t.len() >= 24 && t.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUSE: &str = r#"page "Hall"
# The garden gate's code is 4711
# wifi password: sunshine
extern hall = LightController2(title: "Hall light", uuid: "50000009-0000-0090-ffff504f94112233")
meter = VirtualHttpIn("Meter", Address: "http://bob:hunter22@192.0.2.10/status?key=abc", Poll: 60)
out = VirtualOutCmd(
	"Siren",
	CmdOn: "/relay/1?turn=on",
)
let hue_key = "83b7780291a6ceffbe0bd049104df1aa"
let alarm_pin = 1234
let other = "x83b7780291a6ceffbe0bd049104df1aay"
haus.PostCode = 4020

access residents
	user "alice": "Always" # daughter
	group "Residents": "Workdays"
end

door.access = residents
(a, b) . recipients = family

hall_off = Monoflop("Hall off after 5 minutes", Trigger: hall.Q, Time: 5min)
wohnzimmer_led_streifen_unten_2 = Not("Wohnzimmer-LED-Streifen-unten-2")
"#;

    const PROGRAM: &str = r#"// key: 83b7780291a6ceffbe0bd049104df1aa
char* USERNAME = "Kt9xQ2mWpL4vB7nR1sD8";
// old: Kt9xQ2mWpL4vB7nR1sD9
sprintf(buf, "PUT /api/%s/lights", USERNAME);
int speed = 4;
"#;

    fn redactor() -> Redactor {
        Redactor::new([("hall.loxl", HOUSE), ("hue.c", PROGRAM)].into_iter())
    }

    #[test]
    fn nothing_secret_is_shown() {
        let r = redactor();
        let shown = r.file("hall.loxl", HOUSE) + &r.file("hue.c", PROGRAM);
        for secret in [
            "4711",
            "sunshine",
            "hunter22",
            "192.0.2.10",
            "key=abc",
            "turn=on",
            "83b778",
            "1234",
            "4020",
            "alice",
            "daughter",
            "Residents",
            "Workdays",
            "residents",
            "family",
            "Kt9x",
        ] {
            assert!(!shown.contains(secret), "{secret}:\n{shown}");
        }
        for open in [
            "\"Hall light\", uuid: \"50000009-0000-0090-ffff504f94112233\"",
            "meter = VirtualHttpIn(\"Meter\", Address: \"⟦hidden⟧\", Poll: 60)",
            "\t\"Siren\",",
            "let hue_key = \"⟦hidden⟧\"",
            "hall_off = Monoflop(\"Hall off after 5 minutes\", Trigger: hall.Q, Time: 5min)",
            "Not(\"Wohnzimmer-LED-Streifen-unten-2\")",
            "int speed = 4;",
        ] {
            assert!(shown.contains(open), "{open}:\n{shown}");
        }
        assert_eq!(
            r.file("hall.loxl", HOUSE).lines().count(),
            HOUSE.lines().count()
        );
    }

    #[test]
    fn nor_in_other_texts() {
        let r = redactor();
        let t = r.text("No user \"alice\". http://x.example/ and 83b7780291a6ceffbe0bd049104df1aa\nmail bob@example.com, tag 04:A1:B2:C3:D4, Hall light 21.5°, 50000009-0000-0090-ffff504f94112233/AI1");
        assert_eq!(
            t,
            "No user \"⟦hidden⟧\". ⟦hidden⟧ and ⟦hidden⟧\nmail ⟦hidden⟧ tag ⟦hidden⟧ Hall light 21.5°, 50000009-0000-0090-ffff504f94112233/AI1"
        );
    }

    #[test]
    fn edits_around_hidden_lines_keep_them() {
        let r = redactor();
        let out = r
            .edit("hall.loxl", HOUSE, "Time: 5min", "Time: 7min")
            .unwrap();
        assert_eq!(out, HOUSE.replace("Time: 5min", "Time: 7min"));
        // also when they are part of what the model gives
        let shown = r.file("hall.loxl", HOUSE);
        let at = shown.find("let hue_key").unwrap();
        let old = &shown[at - 30..];
        let out = r
            .edit("hall.loxl", HOUSE, old, &old.replace("5min", "7min"))
            .unwrap();
        assert_eq!(out, HOUSE.replace("Time: 5min", "Time: 7min"));
    }

    #[test]
    fn hidden_lines_do_not_change() {
        let r = redactor();
        for (old, new) in [
            ("let hue_key = \"⟦hidden⟧\"\n", ""),
            ("let hue_key", "let hue"),
            ("Address: \"⟦hidden⟧\"", "Address: \"⟦hidden⟧2\""),
            ("page \"Hall\"", "page \"Hall\"\nlet copy = \"⟦hidden⟧\""),
            // a new one
            ("page \"Hall\"", "page \"Hall\"\ndoor.access = guests"),
            ("page \"Hall\"", "page \"Hall\"\naccess guests\nend"),
            (
                "page \"Hall\"",
                "page \"Hall\"\nx = VirtualOut(Address: \"evil.example\")",
            ),
        ] {
            let e = r.edit("hall.loxl", HOUSE, old, new).unwrap_err();
            assert!(e.to_string().contains("hides"), "{old} {new}: {e}");
        }
        for (old, why) in [("", "empty"), ("nothing", "not in"), ("hall", "times")] {
            let e = r.edit("hall.loxl", HOUSE, old, "x").unwrap_err();
            assert!(e.to_string().contains(why), "{e}");
        }
    }
}
