//! The project's git upstream: what another computer pushed.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use loxone_config::Project;
use serde::{Deserialize, Serialize};

use super::save::{git, uncommitted};
use super::workspace::{Draft, Edit};

/// Which side wins where both changed the same lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// "Keep mine"
    Keep,
    /// "Take over"
    Take,
}

pub type Choices = BTreeMap<String, Side>;

/// A file the draft and somebody else changed in the same place.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Clash {
    pub name: String,
    pub before: String,
    pub mine: String,
    /// `None`: they deleted the file
    pub theirs: Option<String>,
}

/// What [`bring_in`] did.
#[derive(Debug, Default, PartialEq)]
pub struct Brought {
    /// The draft, on top of the files as they are now
    pub draft: Draft,
    /// With any of these, nothing changed
    pub clashes: Vec<Clash>,
    /// Subjects of the commits that came in, newest first
    pub commits: Vec<String>,
}

fn upstream(root: &Path) -> bool {
    git(root, &["rev-parse", "--verify", "--quiet", "@{upstream}"]).is_ok()
}

/// Ask the git server, if there is one, what is new.
pub fn fetch(root: &Path) -> Result<()> {
    if upstream(root) {
        git(root, &["fetch", "--quiet"]).context("Cannot ask the git server for changes")?;
    }
    Ok(())
}

fn subjects(root: &Path, range: &str) -> Result<Vec<String>> {
    Ok(git(root, &["log", "--format=%s", range])?
        .lines()
        .map(str::to_string)
        .collect())
}

/// Bring in what [`fetch`] found, and fit the draft to it. `live` is the
/// program the Miniserver runs, with and without the app's changes: the project may build on it, and git does not
/// have it.
pub fn bring_in(
    project_file: &Path,
    draft: &Draft,
    choices: &Choices,
    live: &dyn Fn() -> Result<Vec<Vec<u8>>>,
) -> Result<Brought> {
    let project = Project::load(project_file)?;
    let root = &project.root;
    let (theirs, ours) = if upstream(root) {
        (
            subjects(root, "HEAD..@{upstream}")?,
            subjects(root, "@{upstream}..HEAD")?,
        )
    } else {
        Default::default()
    };
    if theirs.is_empty() {
        let dir = super::source::module_dir(&project);
        // whoever works here by hand may have changed the files, too
        let (fitted, clashes) = fit(draft, choices, &|name| read(&dir.join(name)))?;
        if clashes.is_empty() {
            find_base(&project, None, live)?;
        }
        return Ok(Brought {
            draft: if clashes.is_empty() {
                fitted
            } else {
                draft.clone()
            },
            clashes,
            commits: Vec::new(),
        });
    }
    if !ours.is_empty() {
        bail!(
            "The project here and the one on the git server went different ways: {} here, {} there. Bring them together in {}, for example with `git pull --rebase` and `git push`. Then check again.",
            commits(ours.len()),
            commits(theirs.len()),
            root.display()
        );
    }
    let dirty = uncommitted(root, ":/")?;
    if !dirty.is_empty() {
        bail!(
            "There are new changes on the git server, but somebody is working on the files in {}: {}. Commit or discard that first.",
            root.display(),
            dirty.join(", ")
        );
    }
    let file = |path: &Path| -> Result<Option<String>> {
        let Ok(rel) = path.strip_prefix(root) else {
            bail!("{} is not in the project", path.display());
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if git(root, &["ls-tree", "--name-only", "@{upstream}", "--", &rel])?
            .trim()
            .is_empty()
        {
            return Ok(None);
        }
        git(root, &["show", &format!("@{{upstream}}:./{rel}")]).map(Some)
    };
    let toml = file(project_file)?.context("On the git server, the project has no lox.toml")?;
    let new = Project::parse(&toml, root)?;
    let dir = super::source::module_dir(&new);
    let (fitted, clashes) = fit(draft, choices, &|name| file(&dir.join(name)))?;
    if !clashes.is_empty() {
        return Ok(Brought {
            draft: draft.clone(),
            clashes,
            commits: Vec::new(),
        });
    }
    if file(&new.base)?.is_none() {
        find_base(&new, file(&new.lock)?, live)?;
    }
    git(root, &["merge", "--ff-only", "--quiet", "@{upstream}"])
        .context("Cannot bring in the changes from the git server")?;
    Ok(Brought {
        draft: fitted,
        clashes,
        commits: theirs,
    })
}

fn commits(n: usize) -> String {
    match n {
        1 => "1 change".into(),
        n => format!("{n} changes"),
    }
}

pub fn read(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
    }
}

/// The base is a program file, which git does not have. The Miniserver has
/// it, unless somebody saved since.
fn find_base(
    project: &Project,
    lock: Option<String>,
    live: &dyn Fn() -> Result<Vec<Vec<u8>>>,
) -> Result<()> {
    let base = &project.base;
    if base.exists() {
        return Ok(());
    }
    let inside = base
        .strip_prefix(&project.root)
        .is_ok_and(|rel| rel.components().all(|c| matches!(c, Component::Normal(_))));
    let lock = match lock {
        Some(l) => Some(l),
        None => read(&project.lock)?,
    };
    let want = lock
        .and_then(|l| serde_json::from_str::<serde_json::Value>(&l).ok())
        .and_then(|l| {
            Some(
                l["target"]["source_config_sha256"]
                    .as_str()?
                    .to_ascii_lowercase(),
            )
        });
    if inside && let Some(want) = want {
        use sha2::{Digest, Sha256};
        let programs = live().context("The project needs the program of the Miniserver")?;
        let fits = |xml: &Vec<u8>| hex::encode(Sha256::digest(xml)) == want;
        if let Some(xml) = programs.into_iter().find(fits) {
            if let Some(dir) = base.parent().filter(|d| *d != project.root) {
                crate::config_push::prepare_backup_dir(dir)?;
            }
            return std::fs::write(base, xml)
                .with_context(|| format!("Cannot write {}", base.display()));
        }
    }
    bail!(
        "The project needs the program file {}. It is not on this computer, and the Miniserver runs another one. Copy the file from the computer that saved last, then check again.",
        base.strip_prefix(&project.root).unwrap_or(base).display()
    )
}

/// The draft on top of files that changed under it. `now` is a file's text,
/// `None` when it is gone.
pub fn fit(
    draft: &Draft,
    choices: &Choices,
    now: &dyn Fn(&str) -> Result<Option<String>>,
) -> Result<(Draft, Vec<Clash>)> {
    let mut out = Draft::default();
    let mut clashes = Vec::new();
    for (name, edit) in &draft.files {
        let theirs = now(name)?;
        let choice = choices.get(name).copied();
        let after = match &theirs {
            Some(t) if *t == edit.before => Some(edit.after.clone()),
            Some(t) if *t == edit.after => Some(edit.after.clone()),
            Some(t) => merge(edit, t, choice)?,
            // nothing to put the edit on
            None if choice == Some(Side::Take) => continue,
            None => None,
        };
        match (theirs, after) {
            (Some(before), Some(after)) => {
                if before != after {
                    out.files.insert(name.clone(), Edit { before, after });
                }
            }
            (theirs, _) => clashes.push(Clash {
                name: name.clone(),
                before: edit.before.clone(),
                mine: edit.after.clone(),
                theirs,
            }),
        }
    }
    Ok((out, clashes))
}

/// Both changes of a file. `None` when they touch the same lines and nobody
/// chose a side.
pub fn merge(edit: &Edit, theirs: &str, choice: Option<Side>) -> Result<Option<String>> {
    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Dir(std::env::temp_dir().join(format!("loxli-{}", uuid::Uuid::new_v4().simple())));
    loxone_client::private_file::create_dir_all(&dir.0)?;
    for (name, text) in [
        ("mine", edit.after.as_str()),
        ("before", &edit.before),
        ("theirs", theirs),
    ] {
        std::fs::write(dir.0.join(name), text)?;
    }
    let mut cmd = Command::new("git");
    cmd.current_dir(&dir.0).args(["merge-file", "-p", "-q"]);
    match choice {
        Some(Side::Keep) => drop(cmd.arg("--ours")),
        Some(Side::Take) => drop(cmd.arg("--theirs")),
        None => {}
    }
    let out = cmd
        .args(["mine", "before", "theirs"])
        .output()
        .context("Cannot run git")?;
    match out.status.code() {
        Some(0) => Ok(Some(String::from_utf8(out.stdout)?)),
        // the number of conflicts
        Some(1..=127) => Ok(None),
        _ => bail!(
            "git merge-file: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}
