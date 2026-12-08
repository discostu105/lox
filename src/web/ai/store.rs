//! The conversations of the last 30 days, each in a file that only the owner
//! of the data directory can read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::workspace::Edit;

const KEEP_SECS: i64 = 30 * 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    /// The last message, in Unix time
    pub updated: i64,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Running,
    Done,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Part {
    /// Markdown
    Text { text: String },
    /// Something the assistant did
    Step { text: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub ts: i64,
    pub parts: Vec<Part>,
    pub status: Status,
    /// Why it stopped
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub change: Option<Change>,
}

/// What a message changed in the draft.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    /// As the Changes page shows it
    pub changes: Value,
    /// The same for the model
    pub words: Vec<String>,
    /// It touches doors, alarms and the like
    pub careful: bool,
    /// The files before and after
    pub files: BTreeMap<String, Edit>,
    pub undone: bool,
    /// The Miniserver runs it
    #[serde(default)]
    pub applied: bool,
    /// The save that applied it
    #[serde(default)]
    pub commit: Option<String>,
    /// The draft lost it some other way, such as Discard
    #[serde(default)]
    pub dropped: bool,
}

impl Change {
    /// It waits in the draft.
    pub fn open(&self) -> bool {
        !self.undone && !self.applied && !self.dropped
    }
}

impl Message {
    pub fn new(role: Role, text: Option<&str>) -> Message {
        Message {
            role,
            ts: now(),
            parts: text
                .map(|t| Part::Text { text: t.into() })
                .into_iter()
                .collect(),
            status: match role {
                Role::User => Status::Done,
                Role::Assistant => Status::Running,
            },
            note: None,
            change: None,
        }
    }

    /// What it says, without the steps.
    pub fn text(&self) -> String {
        let texts: Vec<&str> = self
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text } => Some(text.trim()),
                Part::Step { .. } => None,
            })
            .collect();
        texts.join("\n\n")
    }
}

impl Chat {
    /// The first words of the user.
    pub fn title(&self) -> String {
        let text = self.messages.first().map(Message::text).unwrap_or_default();
        text.chars().take(80).collect()
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// All conversations. Old ones are deleted, and what ran when loxli ended has
/// stopped.
pub fn load(dir: &Path) -> BTreeMap<String, Chat> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Some(mut chat) = std::fs::read(e.path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Chat>(&b).ok())
        else {
            continue;
        };
        if path(dir, &chat.id) != e.path() {
            continue;
        }
        for m in &mut chat.messages {
            if m.status == Status::Running {
                m.status = Status::Stopped;
                m.note = Some("loxli was restarted. Nothing was changed.".into());
            }
        }
        out.insert(chat.id.clone(), chat);
    }
    prune(dir, &mut out);
    out
}

pub fn prune(dir: &Path, chats: &mut BTreeMap<String, Chat>) {
    chats.retain(|id, c| {
        let keep = c.updated > now() - KEEP_SECS;
        if !keep {
            remove(dir, id);
        }
        keep
    });
}

pub fn remove(dir: &Path, id: &str) {
    let _ = std::fs::remove_file(path(dir, id));
}

pub fn save(dir: &Path, chat: &Chat) -> Result<()> {
    loxone_client::private_file::create_dir_all(dir)?;
    loxone_client::private_file::write(&path(dir, &chat.id), &serde_json::to_vec(chat)?)
        .with_context(|| format!("Cannot write to {}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_30_days_and_ends_what_ran() {
        let dir = tempfile::tempdir().unwrap();
        let chat = |id: &str, age: i64| Chat {
            id: id.into(),
            updated: now() - age * 24 * 3600,
            messages: vec![
                Message::new(Role::User, Some("Hi")),
                Message::new(Role::Assistant, None),
            ],
        };
        save(dir.path(), &chat("a", 29)).unwrap();
        save(dir.path(), &chat("b", 31)).unwrap();
        std::fs::write(dir.path().join("c.json"), "broken").unwrap();
        let all = load(dir.path());
        assert_eq!(all.keys().collect::<Vec<_>>(), ["a"]);
        assert_eq!(all["a"].title(), "Hi");
        assert_eq!(all["a"].messages[1].status, Status::Stopped);
        assert!(!dir.path().join("b.json").exists());
    }
}
