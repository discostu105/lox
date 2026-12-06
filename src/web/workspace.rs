//! The project's source with the draft's edits on top, and what it compiles to.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use loxone_config::logic::Module;
use loxone_config::{Lockfile, LoxoneDoc, Project};
use serde::{Deserialize, Serialize};

use super::source;

/// Unsaved edits.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
pub struct Draft {
    /// By file name
    pub files: BTreeMap<String, Edit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Edit {
    /// The file as it was when the edit began
    pub before: String,
    pub after: String,
}

impl Draft {
    /// The kept draft. An unreadable one is an error: it holds unsaved work.
    pub fn load(path: &Path) -> Result<Draft> {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b)
                .with_context(|| format!("Cannot read the draft {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Draft::default()),
            Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
        }
    }

    pub fn store(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            loxone_client::private_file::create_dir_all(dir)?;
        }
        loxone_client::private_file::write(path, &serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("Cannot write {}", path.display()))
    }
}

pub struct Workspace {
    pub project: Project,
    /// The files on disk
    disk: BTreeMap<String, String>,
    /// With the edits
    pub files: BTreeMap<String, String>,
}

/// The latest results of [`Workspace::compile`], which takes seconds for a
/// big house: the program as it is, and with the draft.
static COMPILED: Mutex<Vec<(u64, Arc<Compiled>)>> = Mutex::new(Vec::new());
const KEPT: usize = 4;

pub struct Compiled {
    pub base: LoxoneDoc,
    pub doc: LoxoneDoc,
    pub lock: Lockfile,
}

impl Workspace {
    pub fn open(project_file: &Path, draft: &Draft) -> Result<Workspace> {
        let project = Project::load(project_file)?;
        let disk: BTreeMap<String, String> = source::project_files(&project)?
            .into_iter()
            .map(|f| (f.name, f.text))
            .collect();
        let mut files = disk.clone();
        for (name, edit) in &draft.files {
            // a running save has written the edit already
            let now = disk.get(name);
            if now != Some(&edit.before) && now != Some(&edit.after) {
                bail!(
                    "{name} changed on disk since you edited it here. Discard your changes to continue."
                );
            }
            files.insert(name.clone(), edit.after.clone());
        }
        Ok(Workspace {
            project,
            disk,
            files,
        })
    }

    /// What differs from the disk.
    pub fn draft(&self) -> Draft {
        Draft {
            files: self
                .files
                .iter()
                .filter(|(name, text)| self.disk.get(*name) != Some(text))
                .map(|(name, text)| {
                    let edit = Edit {
                        before: self.disk.get(name).cloned().unwrap_or_default(),
                        after: text.clone(),
                    };
                    (name.clone(), edit)
                })
                .collect(),
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        source::module_dir(&self.project).join(name)
    }

    /// Each file parsed, without resolving names across files.
    pub fn fragments(&self) -> Result<Vec<(String, Module)>> {
        self.files
            .iter()
            .map(|(name, text)| {
                let m = Module::parse_fragment(text).with_context(|| name.clone())?;
                Ok((name.clone(), m))
            })
            .collect()
    }

    pub fn module(&self) -> Result<Module> {
        let mut fragments = Vec::new();
        for (name, mut m) in self.fragments()? {
            let path = self.path(&name);
            m.load_files(path.parent().unwrap_or(Path::new("")))
                .with_context(|| name)?;
            fragments.push(m);
        }
        Ok(Module::from_fragments(fragments))
    }

    /// Compile against the project's base. Writes nothing.
    pub fn compile(&self) -> Result<Arc<Compiled>> {
        self.compile_with(self.lock()?)
    }

    /// Compile a later version of what `c` is. What is new in both keeps its
    /// UUID, so that they can be compared.
    pub fn compile_after(&self, c: &Compiled) -> Result<Arc<Compiled>> {
        let saved = self.lock()?;
        let module = self.module()?;
        let mut lock = c.lock.clone();
        lock.rules.retain(|slug, _| {
            saved.rules.contains_key(slug) || module.rule_decls().any(|r| r.slug == *slug)
        });
        // what was never saved and is gone again needs no `removed`
        self.compile_with(lock).or_else(|_| self.compile())
    }

    fn lock(&self) -> Result<Lockfile> {
        let p = &self.project.lock;
        if p.exists() {
            Ok(Lockfile::load(p)?)
        } else {
            Ok(Lockfile::new())
        }
    }

    fn compile_with(&self, mut lock: Lockfile) -> Result<Arc<Compiled>> {
        let p = &self.project;
        let module = self.module()?;
        let bytes = std::fs::read(&p.base)
            .with_context(|| format!("Cannot read the base {}", p.base.display()))?;
        // Debug covers the files a module loads, too.
        let mut key = std::hash::DefaultHasher::new();
        (format!("{p:?}{module:?}{lock:?}"), &bytes).hash(&mut key);
        let key = key.finish();
        let known = |all: &Vec<(u64, Arc<Compiled>)>| {
            all.iter().find(|(k, _)| *k == key).map(|(_, c)| c.clone())
        };
        if let Some(c) = known(&COMPILED.lock().unwrap()) {
            return Ok(c);
        }
        let base = LoxoneDoc::parse(&bytes)?;
        let doc = crate::config_push::compile_module(p, &module, &base, &mut lock, false, None)?;
        let c = Arc::new(Compiled { base, doc, lock });
        let mut all = COMPILED.lock().unwrap();
        all.insert(0, (key, c.clone()));
        all.truncate(KEPT);
        Ok(c)
    }
}
