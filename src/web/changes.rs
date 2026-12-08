//! What a draft changes, in plain words.

use std::collections::HashSet;

use serde::Serialize;

use super::moods::LightChange;
use crate::logic::DiffLine;

/// What changes about one thing.
#[derive(Debug, Serialize)]
pub struct Group {
    pub title: String,
    /// Its page
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Its block
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub lines: Vec<String>,
    /// It in the name of a save
    #[serde(skip)]
    pub subject: String,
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

#[derive(Debug, Default, Serialize)]
pub struct Changes {
    pub lights: Vec<LightChange>,
    pub groups: Vec<Group>,
    /// Everything else, as `loxli config diff` words it
    pub other: Vec<String>,
    /// The block of each line in `other`
    pub other_at: Vec<Option<String>>,
}

impl Changes {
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
