//! What an edit may change. An edit of the source is compiled and compared
//! with the program before it: more than was meant is refused.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use loxone_config::{LoxoneDoc, diff};

use crate::logic::Logic;

/// A connection: from an object, to an object, at that input.
pub type Wire = (String, String, String);

/// What an edit is meant to change.
#[derive(Debug, Default)]
pub struct Meant {
    pub connect: BTreeSet<Wire>,
    pub disconnect: BTreeSet<Wire>,
    /// Settings that may change: the object, and how its key starts
    pub settings: Vec<(String, String)>,
    /// Types of objects that may come or go
    pub objects: &'static [&'static str],
    /// Objects that anything may be connected to or cut off from
    pub wired: BTreeSet<String>,
    /// Objects that may get another name
    pub renamed: BTreeSet<String>,
}

fn wires(doc: &LoxoneDoc) -> Result<BTreeSet<Wire>> {
    Ok(Logic::parse(&doc.to_bytes())?
        .connections()
        .into_iter()
        .map(|[from, _, to, key]| (from, to, key))
        .collect())
}

/// An error unless `after` differs from `before` in what was meant.
pub fn only(before: &LoxoneDoc, after: &LoxoneDoc, meant: &Meant) -> Result<()> {
    let title = |uuid: &str| {
        [after, before]
            .iter()
            .flat_map(|d| d.objects())
            .find(|o| o.uuid == uuid)
            .map(|o| o.title.unwrap_or(o.block_type))
            .unwrap_or_else(|| uuid.to_string())
    };
    let refuse = |what: &str| -> Result<()> {
        bail!(
            "This would also change something else: {what}. loxli leaves it as it is. Change it in the source."
        )
    };
    let d = diff::diff(before, after);
    for o in d.added.iter().chain(&d.removed) {
        let plumbing = matches!(o.block_type.as_str(), "InputRef" | "OutputRef");
        if !plumbing && !meant.objects.contains(&o.block_type.as_str()) {
            return refuse(o.title.as_deref().unwrap_or(&o.block_type));
        }
    }
    let reference = |t: &str| matches!(t, "InputRef" | "OutputRef");
    for r in d.renamed.iter().filter(|r| !reference(&r.block_type)) {
        if !meant.renamed.contains(&r.uuid) {
            return refuse(&format!("the name {}", r.from.as_deref().unwrap_or("")));
        }
    }
    for p in &d.param_changes {
        let ok = meant
            .settings
            .iter()
            .any(|(uuid, key)| *uuid == p.object_uuid && p.port_key.starts_with(key.as_str()));
        if !ok && !reference(&p.block_type) {
            return refuse(&format!("{} of {}", p.port_key, title(&p.object_uuid)));
        }
    }
    if let Some(p) = d.placements.iter().find(|p| !reference(&p.block_type)) {
        return refuse(&format!("the room of {}", title(&p.object_uuid)));
    }
    if !d.access.is_empty() {
        return refuse("who may do what");
    }
    let (a, b) = (wires(before)?, wires(after)?);
    for (found, wanted) in [
        (b.difference(&a), &meant.connect),
        (a.difference(&b), &meant.disconnect),
    ] {
        let found: BTreeSet<&Wire> = found.filter(|w| !meant.wired.contains(&w.1)).collect();
        if let Some((from, to, _)) = found.iter().find(|w| !wanted.contains(**w)) {
            return refuse(&format!("what {} does to {}", title(from), title(to)));
        }
        if let Some((from, to, _)) = wanted.iter().find(|w| !found.contains(w)) {
            bail!(
                "loxli cannot connect {} and {} like that.",
                title(from),
                title(to)
            );
        }
    }
    Ok(())
}
