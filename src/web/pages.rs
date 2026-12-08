//! The pages of Loxone Config: where each block is, and what it is wired to.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Result;
use loxone_config::LoxoneDoc;
use loxone_config::layout::{PageGeometry, Shape, Side};
use loxone_config::xml::{Element, Node};
use serde::Serialize;

use crate::logic::{BlockRef, Logic};

/// A page in the list: enough for a small picture.
#[derive(Debug, Serialize)]
pub struct Summary {
    uuid: String,
    title: String,
    blocks: Vec<Spot>,
    /// How many blocks the draft changes
    changes: usize,
}

#[derive(Debug, Serialize)]
struct Spot {
    uuid: String,
    /// What a reference stands for
    #[serde(skip_serializing_if = "Option::is_none")]
    real: Option<String>,
    title: String,
    color: String,
    tag: bool,
    /// x, y, width, height
    at: [i64; 4],
}

#[derive(Debug, Serialize)]
pub struct Page {
    uuid: String,
    title: String,
    blocks: Vec<Block>,
    wires: Vec<Wire>,
    far: Vec<Far>,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Tag,
    Small,
    Large,
    Note,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    New,
    Changed,
    Gone,
}

#[derive(Debug, Serialize)]
struct Block {
    uuid: String,
    #[serde(rename = "type")]
    typ: String,
    title: String,
    kind: Kind,
    color: String,
    x: i64,
    y: i64,
    w: i64,
    /// What a reference stands for
    #[serde(skip_serializing_if = "Option::is_none")]
    real: Option<BlockRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<Status>,
    ports: Vec<Port>,
}

#[derive(Debug, Serialize)]
struct Port {
    key: String,
    right: bool,
    row: i64,
}

/// Block and port, both as an index.
type End = [usize; 2];

#[derive(Debug, Serialize)]
struct Wire {
    from: End,
    to: End,
    /// The connector the value comes from, past references
    source: String,
    new: bool,
}

/// A wire to a block of another page.
#[derive(Debug, Serialize)]
struct Far {
    at: End,
    block: BlockRef,
    source: String,
    new: bool,
}

/// `Cl="1,2,3"` as a CSS color.
fn color(e: Option<&Element>) -> String {
    let rgb: Vec<u8> = e
        .and_then(|e| e.attr("Cl"))
        .into_iter()
        .flat_map(|c| c.split(','))
        .filter_map(|n| n.trim().parse::<u8>().ok())
        .collect();
    match rgb[..] {
        [r, g, b] => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "#eeeeee".into(),
    }
}

/// The elements by UUID.
pub fn elements(doc: &LoxoneDoc) -> HashMap<String, &Element> {
    doc.objects()
        .into_iter()
        .filter_map(|o| Some((o.uuid, doc.element_at(&o.path)?)))
        .collect()
}

/// Whether two blocks do the same, wherever they are.
fn same(a: &Element, b: &Element) -> bool {
    let own = |e: &Element| -> BTreeMap<String, String> {
        e.attrs
            .iter()
            .filter(|a| !matches!(a.name.as_str(), "Px" | "Py" | "Px2" | "Py2" | "WF" | "LtE"))
            .filter_map(|a| Some((a.name.clone(), e.attr_decoded(&a.name)?.into_owned())))
            .collect()
    };
    let inner = |e: &Element| -> Vec<Node> {
        let is_block = |n: &Node| matches!(n, Node::Element(e) if e.name == "C");
        e.children
            .iter()
            .filter(|n| !is_block(n))
            .cloned()
            .collect()
    };
    own(a) == own(b) && inner(a) == inner(b)
}

pub fn status(
    now: &HashMap<String, &Element>,
    was: Option<&HashMap<String, &Element>>,
    uuid: &str,
) -> Option<Status> {
    match (now.get(uuid)?, was?.get(uuid)) {
        (_, None) => Some(Status::New),
        (a, Some(b)) if !same(a, b) => Some(Status::Changed),
        _ => None,
    }
}

fn page_uuids(doc: &LoxoneDoc) -> Vec<String> {
    doc.objects()
        .into_iter()
        .filter(|o| o.block_type == "Page")
        .map(|o| o.uuid)
        .collect()
}

/// All pages. `was` is the program without the draft.
pub fn list(now: &LoxoneDoc, was: Option<&LoxoneDoc>) -> Vec<Summary> {
    let els = elements(now);
    let old = was.map(elements);
    page_uuids(now)
        .iter()
        .filter_map(|p| PageGeometry::of(now, p))
        .map(|g| {
            let gone = was
                .and_then(|w| PageGeometry::of(w, &g.page_uuid))
                .map_or(0, |w| {
                    let lost = |o: &&loxone_config::layout::GeoObject| !els.contains_key(&o.uuid);
                    w.objects.iter().filter(lost).count()
                });
            let changed = |o: &&loxone_config::layout::GeoObject| {
                status(&els, old.as_ref(), &o.uuid).is_some()
            };
            Summary {
                changes: gone + g.objects.iter().filter(changed).count(),
                blocks: g
                    .objects
                    .iter()
                    .map(|o| {
                        let e = els.get(&o.uuid).copied();
                        Spot {
                            uuid: o.uuid.clone(),
                            real: e.and_then(|e| e.attr("Ref")).map(String::from),
                            title: o.title.clone(),
                            color: color(e),
                            tag: o.shape == Shape::Tag,
                            at: [o.rect.px, o.rect.py, o.rect.w(), o.rect.h()],
                        }
                    })
                    .collect(),
                uuid: g.page_uuid,
                title: g.title,
            }
        })
        .collect()
}

/// One page, or `None` if there is none with this UUID.
pub fn page(now: &LoxoneDoc, was: Option<&LoxoneDoc>, uuid: &str) -> Result<Option<Page>> {
    let Some(geo) = PageGeometry::of(now, uuid) else {
        return Ok(None);
    };
    let logic = Logic::parse(&now.to_bytes())?;
    let els = elements(now);
    let old = was.map(elements);
    let feeds = feeds(now);
    let old_wires: Option<HashSet<(String, String)>> = was.map(|w| {
        let wires = w.wires().into_iter();
        wires.map(|w| (w.from_port, w.to_port)).collect()
    });
    let is_new = |from: &str, to: &str| {
        old_wires
            .as_ref()
            .is_some_and(|o| !o.contains(&(from.to_string(), to.to_string())))
    };

    let mut ends: HashMap<&str, End> = HashMap::new();
    for (o, b) in geo.objects.iter().enumerate() {
        for (p, port) in b.ports.iter().enumerate() {
            ends.insert(&port.uuid, [o, p]);
        }
    }
    let uuid_of = |[o, p]: End| geo.objects[o].ports[p].uuid.as_str();
    let wires = geo
        .wires
        .iter()
        .map(|w| {
            let (from, to) = ([w.from.0, w.from.1], [w.to.0, w.to.1]);
            let (f, t) = (uuid_of(from), uuid_of(to));
            Wire {
                source: origin(&feeds, &els, &logic, f),
                new: is_new(f, t) && is_new(t, f),
                from,
                to,
            }
        })
        .collect();

    let mut far: Vec<Far> = Vec::new();
    for w in now.wires() {
        let (at, other) = match (ends.get(w.from_port.as_str()), ends.get(w.to_port.as_str())) {
            (Some(at), None) => (*at, &w.to_port),
            (None, Some(at)) => (*at, &w.from_port),
            _ => continue,
        };
        // a reference is the picture of its other end
        if geo.objects[at[0]].is_ref() {
            continue;
        }
        let Some(owner) = logic.owner_of_port(other) else {
            continue;
        };
        let block = logic.block_ref(owner, None);
        if far.iter().any(|f| f.at == at && f.block.uuid == block.uuid) {
            continue;
        }
        far.push(Far {
            at,
            block,
            source: origin(&feeds, &els, &logic, &w.from_port),
            new: is_new(&w.from_port, &w.to_port),
        });
    }

    let block = |o: &loxone_config::layout::GeoObject, status| {
        let e = if status == Some(Status::Gone) {
            old.as_ref().and_then(|o2| o2.get(&o.uuid).copied())
        } else {
            els.get(&o.uuid).copied()
        };
        let note = o.block_type == "Text";
        let text = e.and_then(|e| e.attr_decoded("Text"));
        Block {
            uuid: o.uuid.clone(),
            typ: o.block_type.clone(),
            title: match text.filter(|_| note) {
                Some(t) => t.into_owned(),
                None => o.title.clone(),
            },
            kind: match o.shape {
                _ if note => Kind::Note,
                Shape::Tag => Kind::Tag,
                Shape::Small => Kind::Small,
                Shape::Large => Kind::Large,
            },
            color: color(e),
            x: o.rect.px,
            y: o.rect.py,
            w: o.rect.w(),
            real: e
                .and_then(|e| e.attr("Ref"))
                .map(|r| logic.block_ref(r, None)),
            status,
            ports: o
                .ports
                .iter()
                .map(|p| Port {
                    key: p.key.clone(),
                    right: p.side == Side::Right,
                    row: p.row,
                })
                .collect(),
        }
    };
    let mut blocks: Vec<Block> = geo
        .objects
        .iter()
        .map(|o| block(o, status(&els, old.as_ref(), &o.uuid)))
        .collect();
    if let Some(w) = was.and_then(|w| PageGeometry::of(w, uuid)) {
        let lost = w.objects.iter().filter(|o| !els.contains_key(&o.uuid));
        blocks.extend(lost.map(|o| block(o, Some(Status::Gone))));
    }
    Ok(Some(Page {
        uuid: geo.page_uuid.clone(),
        title: geo.title.clone(),
        blocks,
        wires,
        far,
    }))
}

/// Connector → the connectors that feed it.
fn feeds(doc: &LoxoneDoc) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for w in doc.wires() {
        out.entry(w.to_port).or_default().push(w.from_port);
    }
    out
}

/// Where the value at an output comes from: a reference only passes it on.
fn origin(
    feeds: &HashMap<String, Vec<String>>,
    els: &HashMap<String, &Element>,
    logic: &Logic,
    port: &str,
) -> String {
    let passed = || -> Option<String> {
        let e = els.get(logic.owner_of_port(port)?)?;
        if !matches!(e.attr("Type"), Some("InputRef")) {
            return None;
        }
        let key = |p: &str| -> Option<&str> {
            let co = |c: &&Element| c.name == "Co" && c.attr("U") == Some(p);
            e.child_elements().find(co)?.attr("K")
        };
        // AI goes to AQ, and I to Q
        let input = match key(port)? {
            "AQ" => "AI",
            "Q" => "I",
            _ => return None,
        };
        let co = e
            .child_elements()
            .find(|c| c.name == "Co" && c.attr("K") == Some(input))?;
        feeds.get(co.attr("U")?)?.first().cloned()
    };
    passed().unwrap_or_else(|| port.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<ControlList>
<C Type="Document" U="0f000000-0000-0000-ffff000000000000">
<C Type="Page" U="p1" Title="One">
<C Type="InputRef" U="r" Title="Key" Px="0" Py="0" Px2="2112" Py2="192" Cl="0,0,0" Ref="s"><Co K="I" U="ri"><In Input="sq"/></Co><Co K="Q" U="rq"/></C>
<C Type="Not" U="n" Title="Turned" Px="4800" Py="0" Px2="6144" Py2="504" Cl="141,255,112"><Co K="I" U="ni"><In Input="rq"/></Co><Co K="Q" U="nq"/></C>
</C>
<C Type="Page" U="p2" Title="Two">
<C Type="Not" U="m" Title="Back" Px="0" Py="0" Px2="1344" Py2="504"><Co K="I" U="mi"><In Input="nq"/></Co><Co K="Q" U="mq"/></C>
</C>
<C Type="TreeSensor" U="s" Title="Key"><Co K="Q" U="sq"/></C>
</C>
</ControlList>
"#;

    fn doc(xml: &str) -> LoxoneDoc {
        LoxoneDoc::parse(xml.as_bytes()).unwrap()
    }

    #[test]
    fn wires_and_where_they_lead() {
        let d = doc(XML);
        let p = page(&d, None, "p1").unwrap().unwrap();
        assert_eq!((p.blocks.len(), p.wires.len()), (2, 1));
        assert_eq!(p.wires[0].source, "sq", "past the reference");
        assert_eq!(p.far.len(), 1);
        assert_eq!(p.far[0].block.title, "Back");
        assert_eq!(p.blocks[1].color, "#8dff70");
        assert!(p.blocks.iter().all(|b| b.status.is_none()));
        assert!(page(&d, None, "n").unwrap().is_none());
        let l = list(&d, None);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].blocks[0].real.as_deref(), Some("s"));
    }

    #[test]
    fn the_draft_shows() {
        let was = doc(XML);
        let now = doc(&XML
            .replace(
                "Title=\"Turned\" Px=\"4800\"",
                "Title=\"Turned\" Px=\"4896\"",
            )
            .replace("Title=\"Back\"", "Title=\"Front\""));
        let status = |uuid| -> Vec<Option<Status>> {
            let p = page(&now, Some(&was), uuid).unwrap().unwrap();
            p.blocks.iter().map(|b| b.status).collect()
        };
        assert_eq!(status("p1"), [None, None], "only moved");
        assert_eq!(status("p2"), [Some(Status::Changed)]);

        let at = XML.find("<C Type=\"InputRef\"").unwrap();
        let end = at + XML[at..].find("</C>").unwrap() + 4;
        let less = doc(&format!("{}{}", &XML[..at], &XML[end..]).replace("<In Input=\"rq\"/>", ""));
        let p = page(&less, Some(&was), "p1").unwrap().unwrap();
        let all: Vec<_> = p
            .blocks
            .iter()
            .map(|b| (b.uuid.as_str(), b.status))
            .collect();
        assert_eq!(
            all,
            [("n", Some(Status::Changed)), ("r", Some(Status::Gone))]
        );
        let p = page(&was, Some(&less), "p1").unwrap().unwrap();
        assert!(p.wires[0].new);
        assert_eq!(p.blocks[0].status, Some(Status::New));
        assert_eq!(list(&less, Some(&was))[0].changes, 2);
    }
}
