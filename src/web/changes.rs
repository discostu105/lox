//! What a draft changes, in plain words.

use std::collections::HashSet;

use serde::Serialize;

use super::moods::LightChange;
use super::outside::{careful, plain};
use crate::logic::{DiffLine, Logic};

/// What changes about one thing.
#[derive(Debug, Serialize)]
pub struct Group {
    pub title: String,
    /// Its page
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub lines: Vec<String>,
    /// It in the name of a save
    #[serde(skip)]
    pub subject: String,
    /// Saving it needs an extra yes: it may be about safety
    #[serde(skip)]
    pub careful: bool,
}

/// Lines of the diff that groups say in better words.
#[derive(Debug, Default)]
pub struct Said {
    /// Whole lines
    pub lines: HashSet<String>,
    /// Parameters: object and key
    pub params: Vec<(String, String)>,
    /// Everything about these objects
    pub objects: HashSet<String>,
}

impl Said {
    pub fn covers(&self, line: &DiffLine) -> bool {
        let Some(block) = &line.block else {
            return false;
        };
        self.lines.contains(line.text.trim())
            || self.objects.contains(block)
            || (self.params.iter())
                .any(|(b, key)| b == block && line.text.contains(&format!(" · {key}")))
    }
}

/// Whether what hangs on an object may be about safety.
pub fn leads_to_safety(logic: &Logic, uuid: &str) -> bool {
    let ends = logic.trace(uuid, false, 6);
    std::iter::once(uuid)
        .chain(ends.iter().map(|n| n.block.as_str()))
        .filter_map(|u| logic.blocks.get(u))
        .any(|b| careful(&format!("{} {}", b.title, b.typ)))
}

#[derive(Debug, Default, Serialize)]
pub struct Changes {
    pub lights: Vec<LightChange>,
    pub groups: Vec<Group>,
    /// Everything else, as `lox config diff` words it
    pub other: Vec<String>,
    /// What may be about safety: saving needs an extra yes
    pub careful: Vec<String>,
}

impl Changes {
    pub fn new(lights: Vec<LightChange>, groups: Vec<Group>, other: Vec<String>) -> Changes {
        let lines = groups.iter().flat_map(|g| {
            (g.lines.iter())
                .filter(|_| g.careful)
                .map(|l| format!("{}: {l}", g.title))
        });
        Changes {
            careful: lines
                .chain(other.iter().map(|o| plain(o)).filter(|o| careful(o)))
                .collect(),
            lights,
            groups,
            other,
        }
    }

    /// What a save of them is called.
    pub fn subject(&self) -> String {
        let mut all: Vec<String> = Vec::new();
        let lights: Vec<&str> = self.lights.iter().map(|l| l.title.as_str()).collect();
        match lights[..] {
            [] => {}
            [one] => all.push(format!("Moods of {one}")),
            [a, b] => all.push(format!("Moods of {a} and {b}")),
            [a, ..] => all.push(format!("Moods of {a} and {} more", lights.len() - 1)),
        }
        for g in &self.groups {
            if !all.contains(&g.subject) {
                all.push(g.subject.clone());
            }
        }
        let more = all.len() > 1 || !self.other.is_empty();
        match all.first() {
            None => "Change the config".into(),
            Some(s) if more => format!("{s} and more"),
            Some(s) => s.clone(),
        }
    }
}
