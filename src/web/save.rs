//! Saving a draft: write the source, push it to the Miniserver, commit it.
//! Undo is a save too, of the files as they were.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use loxone_config::Project;
use serde::Serialize;

use super::moods;
use super::source;
use super::workspace::{Draft, Edit, Workspace};
use crate::config_push::{APP_CHANGES_FILE, Miniserver, PushOptions, push_saying};

/// Marks the commits of the web UI.
const TRAILER: &str = "Lox-Web: save";
const UNDOES: &str = "Lox-Web-Undoes";

#[derive(Debug, Clone, Serialize)]
pub struct Saved {
    pub commit: Option<String>,
    /// What did not work after the Miniserver had the change
    pub warning: Option<String>,
}

/// A save in the project's git history.
#[derive(Debug, Serialize)]
pub struct Save {
    pub commit: String,
    pub ts: i64,
    pub subject: String,
    /// Nothing changed the same files since
    pub can_undo: bool,
    pub undone: bool,
}

/// Run git in the project, output as it is.
pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "commit.gpgsign=false", "-c", "core.quotepath=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .context("Cannot run git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    String::from_utf8(out.stdout).context("git printed something other than text")
}

/// Files with changes that are not committed.
pub fn uncommitted(root: &Path, below: &str) -> Result<Vec<String>> {
    let status = git(
        root,
        &["status", "--porcelain", "--untracked-files=no", "--", below],
    )?;
    Ok(status
        .lines()
        .filter_map(|l| l.get(3..))
        .map(str::to_string)
        .collect())
}

/// Nobody else may be at work on the project's files.
pub fn check_clean(root: &Path) -> Result<()> {
    git(root, &["rev-parse", "--git-dir"])
        .map_err(|_| anyhow!("The project is not a git repository. Run `git init` in {} and commit your files, so changes can be undone.", root.display()))?;
    let dirty = uncommitted(root, ".")?;
    if !dirty.is_empty() {
        bail!(
            "Somebody is working on the project's files in {}: {}. Commit or discard that first.",
            root.display(),
            dirty.join(", ")
        );
    }
    Ok(())
}

/// Push the draft to the Miniserver and commit it. On an error the source is
/// as it was before.
pub fn save(
    ms: &dyn Miniserver,
    project_file: &Path,
    draft: &Draft,
    subject: &str,
    undoes: Option<&str>,
    say: &dyn Fn(&str),
) -> Result<Saved> {
    let ws = Workspace::open(project_file, draft)?;
    let root = ws.project.root.clone();
    check_clean(&root)?;
    // a mistake shows before anything is written
    say("Checking the change");
    ws.compile()?;

    let uploaded = std::cell::Cell::new(false);
    let warned = std::cell::RefCell::new(None);
    let pushed = write(&ws, draft, |e| &e.after).and_then(|()| {
        let opts = PushOptions {
            project: root.clone(),
            force: true,
            reboot: false,
            patched_from: None,
            allow_removals: false,
            accept_version: None,
            backup_dir: None,
            discard_custom_changes: false,
            allow_app_changes: false,
        };
        push_saying(ms, &opts, &|msg| {
            if msg.starts_with("Uploading") {
                uploaded.set(true);
            }
            if let Some(w) = msg.strip_prefix("Warning: cannot record") {
                *warned.borrow_mut() = Some(format!("Cannot record{w}"));
            }
            if let Some(step) = step(msg) {
                say(step);
            }
        })
    });
    if let Err(e) = pushed {
        write(&ws, draft, |e| &e.before).context("Cannot put the source back")?;
        return Err(if uploaded.get() {
            e.context("The upload had started, so the Miniserver may already run the change")
        } else {
            e
        });
    }

    // The Miniserver runs the change: from here on nothing may undo it.
    say("Recording the change");
    let committed = commit_save(&ws, project_file, draft, subject, undoes);
    let commit = (committed.is_ok())
        .then(|| git(&root, &["rev-parse", "HEAD"]).ok())
        .flatten()
        .map(|c| c.trim().to_string());
    let warning = committed
        .and_then(|()| publish(&root))
        .err()
        .map(|e| format!("{e:#}"))
        .or(warned.into_inner());
    Ok(Saved { commit, warning })
}

/// A push's progress, in words for everyone.
fn step(msg: &str) -> Option<&'static str> {
    Some(match msg {
        m if m.starts_with("Downloading the live") => "Asking the Miniserver what it runs",
        m if m.starts_with("Uploading") => "Uploading",
        m if m.starts_with("Restarting") => "Restarting the program",
        m if m.starts_with("Downloading the config again") => "Making sure it worked",
        // the hub leaves a restarted Miniserver alone for a while
        m if m.starts_with("Verified. Reading") => {
            "Your change is active. Waiting for the Miniserver"
        }
        _ => return None,
    })
}

fn write(ws: &Workspace, draft: &Draft, text: impl Fn(&Edit) -> &String) -> Result<()> {
    for (name, edit) in &draft.files {
        let path = ws.path(name);
        std::fs::write(&path, text(edit))
            .with_context(|| format!("Cannot write {}", path.display()))?;
    }
    Ok(())
}

fn commit_save(
    ws: &Workspace,
    project_file: &Path,
    draft: &Draft,
    subject: &str,
    undoes: Option<&str>,
) -> Result<()> {
    let root = &ws.project.root;
    let new: Vec<PathBuf> = draft
        .files
        .keys()
        .map(|n| ws.path(n))
        .chain([
            ws.project.lock.clone(),
            project_file.to_path_buf(),
            root.join(APP_CHANGES_FILE),
        ])
        .collect();
    let mut message = format!("{subject}\n\n{TRAILER}\n");
    if let Some(hash) = undoes {
        message.push_str(&format!("{UNDOES}: {hash}\n"));
    }
    commit(root, &new, &message).context("The Miniserver runs the change, but it is not committed")
}

/// Commit what changed in the project, and files that may be `new`.
pub fn commit(root: &Path, new: &[PathBuf], message: &str) -> Result<()> {
    git(root, &["add", "--update", "--", "."])?;
    for path in new.iter().filter(|p| p.exists()) {
        // an ignored file is none of the repository's business
        let _ = git(root, &["add", "--", &path.to_string_lossy()]);
    }
    if git(root, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(());
    }
    git(root, &["commit", "--quiet", "-m", message])?;
    Ok(())
}

/// Push the commit, when the branch has a remote.
pub fn publish(root: &Path) -> Result<()> {
    if git(root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_err() {
        return Ok(());
    }
    git(root, &["push", "--quiet"]).context("The change is not on the git server yet")?;
    Ok(())
}

/// The latest saves, newest first.
pub fn list(project: &Project) -> Result<Vec<Save>> {
    let root = &project.root;
    if git(root, &["rev-parse", "--verify", "HEAD"]).is_err() {
        return Ok(Vec::new());
    }
    let format = format!("--format=%H%x1f%ct%x1f%s%x1f%(trailers:key={UNDOES},valueonly)%x1e");
    let log = git(
        root,
        &[
            "log",
            "-n30",
            "--fixed-strings",
            &format!("--grep={TRAILER}"),
            &format,
            "--",
            ".",
        ],
    )?;
    let mut out: Vec<Save> = Vec::new();
    let mut undone = std::collections::HashSet::new();
    for entry in log.split('\u{1e}') {
        let mut f = entry.trim().split('\u{1f}');
        let (Some(commit), Some(ts), Some(subject)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if let Some(h) = f.next().map(str::trim).filter(|h| !h.is_empty()) {
            undone.insert(h.to_string());
        }
        let undone = undone.contains(commit);
        out.push(Save {
            can_undo: !undone && undo(project, commit).is_ok(),
            commit: commit.to_string(),
            ts: ts.parse().unwrap_or(0),
            subject: subject.to_string(),
            undone,
        });
    }
    Ok(out)
}

/// The edits that take a save back.
pub fn undo(project: &Project, commit: &str) -> Result<Draft> {
    if commit.len() != 40 || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("not a save");
    }
    let root = &project.root;
    let dir = source::module_dir(project);
    let names = git(
        root,
        &[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--name-only",
            "--relative",
            commit,
        ],
    )?;
    let mut draft = Draft::default();
    for path in names.lines() {
        let full = root.join(path);
        let Ok(name) = full.strip_prefix(&dir) else {
            continue;
        };
        let name = name.to_string_lossy().replace('\\', "/");
        let program = source::is_program(&name);
        if !program && !name.ends_with(".loxl") {
            continue;
        }
        let after = git(root, &["show", &format!("{commit}:./{path}")])?;
        let before = git(root, &["show", &format!("{commit}^:./{path}")])?;
        if std::fs::read_to_string(&full).ok().as_ref() != Some(&after) {
            bail!("{path} changed since. Undo the later change first.");
        }
        draft.files.insert(
            name,
            Edit {
                after: if program {
                    before
                } else {
                    moods::undo_renames(&before, &after)?
                },
                before: after,
            },
        );
    }
    if draft.files.is_empty() {
        bail!("This save changed no source");
    }
    Ok(draft)
}

/// The subject of a save's commit.
pub fn subject(project: &Project, commit: &str) -> Result<String> {
    Ok(git(&project.root, &["log", "-1", "--format=%s", commit])?
        .trim()
        .to_string())
}
