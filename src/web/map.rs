//! Where every block is: its room, its page and its source. The web pages use
//! it to show the same thing in another view.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use loxone_config::LoxoneDoc;
use serde::Serialize;

use super::devices::{self, Device};
use super::pages::{self, Status};
use super::source::{self, File, Place};
use crate::logic::Logic;

#[derive(Debug, Serialize)]
pub struct Map {
    things: Vec<Thing>,
    /// References on pages, and what they stand for
    refs: BTreeMap<String, String>,
    pages: Vec<Page>,
    devices: Vec<Device>,
}

#[derive(Debug, Serialize)]
struct Thing {
    uuid: String,
    title: String,
    /// The room's name
    #[serde(skip_serializing_if = "Option::is_none")]
    room: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<String>,
    /// The reference to it on that page, if it is not there itself
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    /// Line ranges, its definition first
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lines: Vec<(usize, usize)>,
    /// What the draft does to it
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<Status>,
}

#[derive(Debug, Serialize)]
struct Page {
    uuid: String,
    title: String,
    /// The file that begins with it
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
}

/// `was` is the program without the draft. `place` finds a block in the source.
pub fn build(
    doc: &LoxoneDoc,
    was: Option<&LoxoneDoc>,
    logic: &Logic,
    files: &[File],
    place: impl Fn(&str) -> Option<Place>,
) -> Result<Map> {
    let mut pages = Vec::new();
    let mut refs = BTreeMap::new();
    // on a page: the block itself, or the first reference to it
    let mut own: HashMap<&str, String> = HashMap::new();
    let mut by: HashMap<String, (String, String)> = HashMap::new();
    let objects = doc.objects();
    for p in objects.iter().filter(|o| o.block_type == "Page") {
        let title = p.title.clone().unwrap_or_default();
        let at = page_source(files, &title);
        pages.push(Page {
            uuid: p.uuid.clone(),
            title,
            file: at.map(|(f, _)| f.to_string()),
            line: at.map(|(_, n)| n),
        });
        for o in &objects {
            if o.path.len() != p.path.len() + 1 || !o.path.starts_with(&p.path) {
                continue;
            }
            own.insert(&o.uuid, p.uuid.clone());
            let el = doc.element_at(&o.path);
            if let Some(real) = el.and_then(|e| e.attr("Ref")) {
                refs.insert(o.uuid.clone(), real.to_string());
                by.entry(real.to_string())
                    .or_insert_with(|| (p.uuid.clone(), o.uuid.clone()));
            }
        }
    }
    let now = pages::elements(doc);
    let before = was.map(pages::elements);
    let things = logic
        .blocks_in_order()
        .filter(|b| !b.is_ref())
        .filter_map(|b| {
            let (page, by) = match (own.get(b.uuid.as_str()), by.get(&b.uuid)) {
                (Some(p), _) => (Some(p.clone()), None),
                (None, Some((p, r))) => (Some(p.clone()), Some(r.clone())),
                (None, None) => (None, None),
            };
            let place = place(&b.uuid);
            // a rule has no ports, but source
            if place.is_none() && (page.is_none() || !b.has_ports) {
                return None;
            }
            let (file, lines) = match place {
                Some(p) => (Some(p.file.clone()), definition_first(files, p)),
                None => (None, Vec::new()),
            };
            Some(Thing {
                uuid: b.uuid.clone(),
                title: b.title.clone(),
                room: b.room.clone(),
                page,
                by,
                file,
                lines,
                status: pages::status(&now, before.as_ref(), &b.uuid),
            })
        })
        .collect();
    Ok(Map {
        things,
        refs,
        pages,
        devices: devices::all(doc, logic),
    })
}

/// The moods of a light are before it.
fn definition_first(files: &[File], p: Place) -> Vec<(usize, usize)> {
    let text = files.iter().find(|f| f.name == p.file).map(|f| &f.text);
    let lines: Vec<&str> = text.map(|t| t.lines().collect()).unwrap_or_default();
    let moods = |r: &(usize, usize)| {
        let first = lines.get(r.0.wrapping_sub(1));
        first.is_some_and(|l| l.starts_with("moods "))
    };
    let mut ranges = p.ranges;
    ranges.sort_by_key(moods);
    ranges
}

/// Where the source of a page begins. Decompiled files have the page's name.
fn page_source<'a>(files: &'a [File], title: &str) -> Option<(&'a str, usize)> {
    let statement = format!("page {title:?}");
    files.iter().find_map(|f| {
        if f.name == title {
            return Some((f.name.as_str(), 1));
        }
        let n = f.text.lines().position(|l| {
            l.strip_prefix(statement.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '(']))
        })?;
        Some((f.name.as_str(), n + 1))
    })
}

/// The slugs of a lockfile by UUID.
pub fn slugs(lock: &loxone_config::Lockfile) -> HashMap<String, String> {
    let objects = lock.objects.iter().map(|(s, o)| (o.uuid.to_string(), s));
    let externals = lock.externals.iter().map(|(s, o)| (o.uuid.to_string(), s));
    externals
        .chain(objects)
        .map(|(u, s)| (u, s.clone()))
        .collect()
}

/// The map of a project.
pub fn of_project(
    doc: &LoxoneDoc,
    was: Option<&LoxoneDoc>,
    lock: &loxone_config::Lockfile,
    files: &[File],
) -> Result<Map> {
    let logic = Logic::parse(&doc.to_bytes())?;
    let slugs = slugs(lock);
    build(doc, was, &logic, files, |uuid| {
        source::locate(files, slugs.get(uuid)?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<ControlList>
<C Type="Document" U="0f000000-0000-0000-ffff000000000000">
<C Type="Page" U="p1" Title="One">
<C Type="InputRef" U="r" Title="Key" Px="0" Py="0" Px2="2112" Py2="192" Ref="s"><Co K="Q" U="rq"/></C>
<C Type="Not" U="n" Title="Turned" Px="4800" Py="0" Px2="6144" Py2="504"><Co K="I" U="ni"><In Input="rq"/></Co><Co K="Q" U="nq"/></C>
</C>
<C Type="TreeSensor" U="s" Title="Key"><Co K="Q" U="sq"/></C>
<C Type="TreeSensor" U="t" Title="Nowhere"><Co K="Q" U="tq"/></C>
</C>
</ControlList>
"#;

    #[test]
    fn everything_has_its_place() {
        let doc = LoxoneDoc::parse(XML.as_bytes()).unwrap();
        let logic = Logic::parse(XML.as_bytes()).unwrap();
        let files = [File {
            name: "one.loxl".into(),
            text: "page \"One\" (room: \"Hall\")\n\nmoods m\nend\nn = Not(In: key.Q)\n".into(),
        }];
        let was = XML.replace("Turned", "Straight");
        let was = LoxoneDoc::parse(was.as_bytes()).unwrap();
        let m = build(&doc, Some(&was), &logic, &files, |u| {
            (u == "n").then(|| Place {
                file: "one.loxl".into(),
                ranges: vec![(3, 4), (5, 5)],
            })
        })
        .unwrap();
        let thing = |u: &str| m.things.iter().find(|t| t.uuid == u).unwrap();
        assert_eq!(thing("n").page.as_deref(), Some("p1"));
        assert_eq!(thing("n").status, Some(Status::Changed));
        assert_eq!(thing("s").status, None);
        assert_eq!(thing("n").lines, [(5, 5), (3, 4)]);
        assert_eq!(thing("s").by.as_deref(), Some("r"));
        assert_eq!(m.refs["r"], "s");
        assert!(m.things.iter().all(|t| t.uuid != "t"));
        let page = (m.pages[0].file.as_deref(), m.pages[0].line);
        assert_eq!(page, (Some("one.loxl"), Some(1)));
    }
}
