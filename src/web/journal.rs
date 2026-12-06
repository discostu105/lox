//! The activity of the last 30 days. The Miniserver forgets its control
//! history when the program restarts, so the web UI keeps its own.

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::control_history::Entry;

const KEEP_SECS: i64 = 30 * 24 * 3600;
const MAX: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The control's UUID
    pub control: String,
    #[serde(flatten)]
    pub entry: Entry,
}

type Key = (String, i64, String, String);

fn key(r: &Record) -> Key {
    (
        r.control.clone(),
        r.entry.ts,
        r.entry.what.clone(),
        r.entry.trigger.clone(),
    )
}

pub struct Journal {
    path: PathBuf,
    /// Oldest first
    records: Vec<Record>,
    known: HashSet<Key>,
    dirty: bool,
}

impl Journal {
    pub fn open(path: PathBuf) -> Journal {
        let records: Vec<Record> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        Journal {
            known: records.iter().map(key).collect(),
            path,
            records,
            dirty: false,
        }
    }

    /// Add what is new for a control; returns it, oldest first.
    pub fn add(&mut self, control: &str, entries: Vec<Entry>, now: i64) -> Vec<Record> {
        let mut new: Vec<Record> = entries
            .into_iter()
            .filter(|e| e.ts > now - KEEP_SECS)
            .map(|entry| Record {
                control: control.to_string(),
                entry,
            })
            .filter(|r| self.known.insert(key(r)))
            .collect();
        if new.is_empty() {
            return new;
        }
        new.sort_by_key(|r| r.entry.ts);
        self.records.extend(new.iter().cloned());
        self.records.sort_by_key(|r| r.entry.ts);
        let old = self
            .records
            .partition_point(|r| r.entry.ts <= now - KEEP_SECS)
            .max(self.records.len().saturating_sub(MAX));
        for r in self.records.drain(..old) {
            self.known.remove(&key(&r));
        }
        self.dirty = true;
        new
    }

    /// Newest first, of these controls (all when `None`).
    pub fn latest(&self, controls: Option<&HashSet<String>>, limit: usize) -> Vec<&Record> {
        self.records
            .iter()
            .rev()
            .filter(|r| controls.is_none_or(|c| c.contains(&r.control)))
            .take(limit)
            .collect()
    }

    /// Write to disk if something changed. It tells when people are home, so
    /// only the owner can read the file.
    pub fn save(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let mut out = String::new();
        for r in &self.records {
            out.push_str(&serde_json::to_string(r)?);
            out.push('\n');
        }
        if let Some(dir) = self.path.parent() {
            loxone_client::private_file::create_dir_all(dir)?;
        }
        loxone_client::private_file::write(&self.path, out.as_bytes())?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(ts: i64, what: &str) -> Entry {
        Entry {
            ts,
            what: what.into(),
            trigger: String::new(),
            trigger_type: "logic".into(),
            trigger_uuid: None,
            impacts: Vec::new(),
        }
    }

    #[test]
    fn keeps_each_entry_once_across_restarts_and_forgets_old_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("web/activity.jsonl");
        let now = 100 * 24 * 3600;
        let mut j = Journal::open(path.clone());
        assert_eq!(j.add("a", vec![entry(now - 10, "on")], now).len(), 1);
        assert_eq!(
            j.add("a", vec![entry(now - KEEP_SECS, "old")], now).len(),
            0
        );
        j.save().unwrap();

        let mut j = Journal::open(path);
        let new = j.add("a", vec![entry(now - 10, "on"), entry(now - 5, "off")], now);
        assert_eq!(new.len(), 1);
        let whats: Vec<&str> = j
            .latest(None, 10)
            .iter()
            .map(|r| r.entry.what.as_str())
            .collect();
        assert_eq!(whats, ["off", "on"]);
        assert!(j.latest(Some(&HashSet::from(["b".into()])), 10).is_empty());

        j.add("b", vec![entry(now + KEEP_SECS, "later")], now + KEEP_SECS);
        assert_eq!(j.latest(None, 10).len(), 1);
    }
}
