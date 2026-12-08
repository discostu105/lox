//! The project's source with the draft's edits on top, and what it compiles to.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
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

/// A file is not what the edit began from.
#[derive(Debug)]
pub struct Changed {
    pub name: String,
    /// Its text, as drafted or on disk
    pub now: String,
}

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} changed somewhere else.", self.name)
    }
}

impl std::error::Error for Changed {}

/// The draft with a new text of a `.loxl` file or C program. `expected` is the
/// text the edit began from; the error is [`Changed`] when the file says
/// something else by now. Does not compile it. Hold `App.busy` from reading
/// the draft to storing it.
pub fn write_file(
    project_file: &Path,
    draft: &Draft,
    name: &str,
    expected: &str,
    text: &str,
) -> Result<Draft> {
    let mut ws = Workspace::open(project_file, draft)?;
    let Some(now) = ws.files.get_mut(name) else {
        bail!("The project has no file {name}.");
    };
    if now != expected && now != text {
        return Err(Changed {
            name: name.into(),
            now: now.clone(),
        }
        .into());
    }
    *now = text.into();
    Ok(ws.draft())
}

pub struct Workspace {
    pub project: Project,
    /// The files on disk
    disk: BTreeMap<String, String>,
    /// With the edits: the `.loxl` files and the C programs
    pub files: BTreeMap<String, String>,
}

/// The latest results of [`Workspace::compile`], which takes seconds for a
/// big house: the program as it is, and with the draft.
static COMPILED: Mutex<Vec<(u64, Arc<Compiled>)>> = Mutex::new(Vec::new());
const KEPT: usize = 4;

/// One at a time: several pages ask for the same.
static COMPILING: Mutex<()> = Mutex::new(());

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
            .chain(source::programs(&project)?)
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
            .filter(|(name, _)| !source::is_program(name))
            .map(|(name, text)| {
                let m = Module::parse_fragment(text).with_context(|| name.clone())?;
                Ok((name.clone(), m))
            })
            .collect()
    }

    pub fn module(&self) -> Result<Module> {
        let edited: BTreeMap<PathBuf, &String> = self
            .files
            .iter()
            .map(|(name, text)| (lexical(&self.path(name)), text))
            .collect();
        let mut fragments = Vec::new();
        for (name, mut m) in self.fragments()? {
            let path = self.path(&name);
            m.load_files_with(path.parent().unwrap_or(Path::new("")), &|p| match edited
                .get(&lexical(p))
            {
                Some(text) => Ok((*text).clone()),
                None => std::fs::read_to_string(p),
            })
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
        // the one used last comes first, so that the program as it is stays
        let known = |all: &mut Vec<(u64, Arc<Compiled>)>| {
            let at = all.iter().position(|(k, _)| *k == key)?;
            all[..=at].rotate_right(1);
            Some(all[0].1.clone())
        };
        if let Some(c) = known(&mut COMPILED.lock().unwrap()) {
            return Ok(c);
        }
        let _one = COMPILING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = known(&mut COMPILED.lock().unwrap()) {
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

/// A path without `.` and `..`.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(dir: &Path) -> PathBuf {
        std::fs::create_dir(dir.join("pages")).unwrap();
        std::fs::write(dir.join("pages/a.loxl"), "a = Not()\n").unwrap();
        std::fs::write(dir.join("pages/a.c"), "int a;\n").unwrap();
        let toml = dir.join("lox.toml");
        std::fs::write(&toml, "base = \"b.Loxone\"\nmodule = \"pages\"\n").unwrap();
        toml
    }

    #[test]
    fn an_edit_begins_from_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path());
        let none = Draft::default();
        // source that does not compile is kept, too
        let one = write_file(&p, &none, "a.loxl", "a = Not()\n", "a = \n").unwrap();
        let two = write_file(&p, &one, "a.c", "int a;\n", "int b;\n").unwrap();
        assert_eq!(two.files["a.loxl"].after, "a = \n");
        assert_eq!(two.files["a.c"].before, "int a;\n");

        let e = write_file(&p, &two, "a.c", "int a;\n", "int c;\n").unwrap_err();
        assert_eq!(e.downcast_ref::<Changed>().unwrap().now, "int b;\n");
        // the same edit twice, as after a lost answer
        assert_eq!(
            write_file(&p, &two, "a.c", "int a;\n", "int b;\n").unwrap(),
            two
        );
        // back to what is on disk
        let back = write_file(&p, &two, "a.loxl", "a = \n", "a = Not()\n").unwrap();
        assert_eq!(back.files.keys().collect::<Vec<_>>(), ["a.c"]);
    }

    #[test]
    fn only_files_of_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path());
        for name in ["../lox.toml", "b.loxl", "/etc/passwd", "./a.loxl"] {
            let e = write_file(&p, &Draft::default(), name, "", "x").unwrap_err();
            assert!(e.to_string().contains("has no file"), "{name}: {e}");
        }
    }

    #[test]
    fn paths_without_dots() {
        assert_eq!(lexical(Path::new("/p/a/../b/./c.c")), Path::new("/p/b/c.c"));
    }
}
