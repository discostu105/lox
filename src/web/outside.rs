//! What changed outside of this web UI, and what becomes of it.

use std::cell::OnceCell;
use std::path::Path;

use anyhow::Result;
use loxone_config::{Project, archive};
use serde::Serialize;

use super::upstream::{self, Choices, Clash};
use super::workspace::Draft;
use crate::config_push::Miniserver;

/// The result of a look, for the pages.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Outside {
    /// When, unix seconds
    pub checked: Option<i64>,
    /// What stops a save and cannot be settled here
    pub blocked: Vec<String>,
    /// What came in from git
    pub brought: Vec<String>,
    /// Files the draft and somebody else changed in the same place
    pub files: Vec<Clash>,
    /// Why it may not be everything
    pub warning: Option<String>,
}

impl Outside {
    /// Whether a save can go ahead.
    pub fn settled(&self) -> bool {
        self.blocked.is_empty() && self.files.is_empty()
    }
}

/// Look for changes from outside. Brings in those from git, so the draft may
/// come back changed: it belongs on top of them.
pub fn look(
    ms: &dyn Miniserver,
    project_file: &Path,
    draft: &Draft,
    choices: &Choices,
) -> Result<(Outside, Draft)> {
    let mut out = Outside {
        checked: Some(chrono::Utc::now().timestamp()),
        ..Outside::default()
    };
    let root = Project::load(project_file)?.root;
    out.warning = upstream::fetch(&root).err().map(|e| format!("{e:#}"));
    let live: OnceCell<(String, Vec<u8>)> = OnceCell::new();
    let download = || -> Result<Vec<u8>> {
        let (_, zip) = match live.get() {
            Some(l) => l,
            None => {
                let got = ms.download_newest()?;
                live.get_or_init(|| got)
            }
        };
        Ok(archive::extract_and_decompress(zip)?)
    };
    match upstream::bring_in(project_file, draft, choices, &download) {
        Ok(b) => {
            out.brought = b.commits;
            out.files = b.clashes;
            Ok((out, b.draft))
        }
        Err(e) => {
            out.blocked.push(format!("{e:#}"));
            Ok((out, draft.clone()))
        }
    }
}
