//! The Lox Logic source behind a control: from a project, or decompiled from
//! the Miniserver's program file.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use loxone_config::project::Project;
use serde::Serialize;

use crate::logic::Logic;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct File {
    pub name: String,
    pub text: String,
}

/// Where a control is in the source: line ranges, 1-based and inclusive.
#[derive(Debug, Serialize, PartialEq)]
pub struct Place {
    pub file: String,
    pub ranges: Vec<(usize, usize)>,
}

/// The directory a project's files are named from.
pub fn module_dir(p: &Project) -> PathBuf {
    if p.module.is_dir() {
        p.module.clone()
    } else {
        p.module.parent().unwrap_or(Path::new("")).to_path_buf()
    }
}

/// The `.loxl` files of a project, by path below its module directory.
pub fn project_files(p: &Project) -> Result<Vec<File>> {
    files_named(p, "loxl")
}

/// The C programs of a project's `Program` blocks (`Code: file("x.c")`).
pub fn programs(p: &Project) -> Result<Vec<File>> {
    if p.module.is_dir() {
        files_named(p, "c")
    } else {
        Ok(Vec::new())
    }
}

pub fn is_program(name: &str) -> bool {
    name.ends_with(".c")
}

fn files_named(p: &Project, ending: &str) -> Result<Vec<File>> {
    fn walk(dir: &Path, ending: &str, out: &mut Vec<PathBuf>) -> Result<()> {
        for e in std::fs::read_dir(dir).with_context(|| format!("Cannot read {}", dir.display()))? {
            let e = e?;
            // not through links, which can lead out of the project or in circles
            if e.file_type()?.is_dir() {
                walk(&e.path(), ending, out)?;
            } else if e.file_type()?.is_file() && e.path().extension().is_some_and(|x| x == ending)
            {
                out.push(e.path());
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    if p.module.is_dir() {
        walk(&p.module, ending, &mut paths)?;
    } else {
        paths.push(p.module.clone());
    }
    paths.sort();
    let base = module_dir(p);
    paths
        .iter()
        .map(|f| {
            Ok(File {
                name: f
                    .strip_prefix(&base)
                    .unwrap_or(f)
                    .to_string_lossy()
                    .replace('\\', "/"),
                text: std::fs::read_to_string(f)
                    .with_context(|| format!("Cannot read {}", f.display()))?,
            })
        })
        .collect()
}

/// The slug a project's lockfile gives the object with this UUID.
pub fn lock_slug(lock: &serde_json::Value, uuid: &str) -> Option<String> {
    ["objects", "externals"].iter().find_map(|section| {
        lock[*section]
            .as_object()?
            .iter()
            .find(|(_, o)| o["uuid"] == uuid)
            .map(|(slug, _)| slug.clone())
    })
}

/// A block of a program file in the decompiled pages. Its own page comes first;
/// other pages may only mention it (`extern`).
pub fn locate_decompiled(logic: &Logic, files: &[File], uuid: &str) -> Option<Place> {
    let uuid = logic.resolve_center(uuid);
    let page = logic.blocks.get(uuid)?.page.as_deref();
    let slug = logic.source_slug(uuid)?;
    let (own, other): (Vec<&File>, Vec<&File>) =
        files.iter().partition(|f| Some(f.name.as_str()) == page);
    own.into_iter().chain(other).find_map(|f| place(f, slug))
}

fn place(f: &File, slug: &str) -> Option<Place> {
    let ranges = statements(&f.text, slug);
    (!ranges.is_empty()).then(|| Place {
        file: f.name.clone(),
        ranges,
    })
}

/// The statements about a slug. A block from a template has the slug of its
/// instance plus a suffix (`hall_lc` for `hall`).
pub fn locate(files: &[File], slug: &str) -> Option<Place> {
    let mut slug = slug;
    loop {
        if let Some(p) = files.iter().find_map(|f| place(f, slug)) {
            return Some(p);
        }
        slug = &slug[..slug.rfind(['_', '.'])?];
    }
}

/// The definition of a slug, its attributes (`slug.room = …`) and the moods it
/// uses. Empty without a definition.
fn statements(text: &str, slug: &str) -> Vec<(usize, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let Some(def) = lines.iter().position(|l| {
        l.strip_prefix(slug).is_some_and(|r| r.starts_with(" = "))
            || l.strip_prefix("extern ")
                .and_then(|l| l.strip_prefix(slug))
                .is_some_and(|r| r.starts_with(" = "))
    }) else {
        return Vec::new();
    };
    let Some(def) = statement(text, def + 1) else {
        return Vec::new();
    };
    let body = lines[def.0 - 1..def.1].join("\n");
    let mut out = vec![def];
    for (i, l) in lines.iter().enumerate() {
        let attribute = l.strip_prefix(slug).is_some_and(|r| r.starts_with('.'));
        let moods = l
            .strip_prefix("moods ")
            .and_then(|r| r.split_whitespace().next())
            .is_some_and(|m| m == slug || names(&body, m));
        if (attribute || moods)
            && let Some(r) = statement(text, i + 1)
        {
            out.push(r);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Whether `name` is a whole identifier in `text`.
fn names(text: &str, name: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|w| w == name)
}

/// The lines of the statement that starts at `line`.
fn statement(text: &str, line: usize) -> Option<(usize, usize)> {
    let mut lines = text.lines().skip(line - 1);
    let first = lines.next()?;
    let close = if first.starts_with("moods ") {
        "end"
    } else if code(first).ends_with('(') {
        ")"
    } else {
        return Some((line, line));
    };
    let n = lines.position(|l| code(l) == close)?;
    Some((line, line + n + 1))
}

/// A line without its comment.
fn code(line: &str) -> &str {
    let mut quoted = false;
    let mut escaped = false;
    let end = line.find(|c| {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ => {}
        }
        c == '#' && !quoted
    });
    line[..end.unwrap_or(line.len())].trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALL: &str = "page \"Hall\"

moods hall_moods # two of them
\t\"Bright\": all on
end

hall = Licht(
\ttitel: \"Hall light\",
\tstimmungen: hall_moods,
)

hall.room = \"Hall\"
hall_2 = Not(\"Other\")
";

    fn files() -> Vec<File> {
        vec![File {
            name: "hall.loxl".into(),
            text: HALL.into(),
        }]
    }

    #[test]
    fn finds_the_definition_its_attributes_and_moods() {
        let p = locate(&files(), "hall").unwrap();
        assert_eq!(p.file, "hall.loxl");
        assert_eq!(p.ranges, [(3, 5), (7, 10), (12, 12)]);
    }

    #[test]
    fn a_template_block_is_at_its_instance() {
        assert_eq!(locate(&files(), "hall_lc"), locate(&files(), "hall"));
        assert_eq!(locate(&files(), "hall_2").unwrap().ranges, [(13, 13)]);
        assert_eq!(locate(&files(), "cellar_lc"), None);
    }

    #[test]
    fn the_lockfile_knows_the_slug() {
        let lock = serde_json::json!({"objects": {"hall_lc": {"uuid": "u1"}}, "externals": {"x": {"uuid": "u2"}}});
        assert_eq!(lock_slug(&lock, "u1").as_deref(), Some("hall_lc"));
        assert_eq!(lock_slug(&lock, "u2").as_deref(), Some("x"));
        assert_eq!(lock_slug(&lock, "u3"), None);
    }

    #[test]
    fn a_comment_after_the_bracket_is_no_part_of_the_code() {
        let text = "extern i1 = Sensor( # Switch #1
\ttitle: \"I1\",
)
extern i1_2 = Sensor( # Switch #2
\ttitle: \"I1\",
)
extern pump = Actor(title: \"Pump\") # periphery
hall = Light( # Hall
\ttitle: \"Hall #1 (\",
\tOn: i1.Q,
)
hall_not = Not(title: \"Hall #1 (\")
";
        let files = [File {
            name: "Hall".into(),
            text: text.into(),
        }];
        assert_eq!(locate(&files, "hall").unwrap().ranges, [(8, 11)]);
        assert_eq!(locate(&files, "pump").unwrap().ranges, [(7, 7)]);
    }

    #[test]
    fn finds_the_c_programs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("pages")).unwrap();
        let toml = "base = \"b.Loxone\"\nmodule = \"pages\"\n";
        std::fs::write(dir.path().join("lox.toml"), toml).unwrap();
        let p = Project::load(dir.path()).unwrap();
        std::fs::write(p.module.join("hall.loxl"), "").unwrap();
        std::fs::write(p.module.join("lamp.c"), "int x;").unwrap();
        let names = |f: Vec<File>| f.into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert_eq!(names(project_files(&p).unwrap()), ["hall.loxl"]);
        assert_eq!(names(programs(&p).unwrap()), ["lamp.c"]);
    }
}
