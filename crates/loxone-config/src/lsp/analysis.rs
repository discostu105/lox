//! What the language server knows about a module, independent of the
//! protocol: diagnostics, declarations, hover text and completions.
//! Positions are (line, byte column); the server converts them.
//!
//! The AST carries no source positions, so declarations are found
//! lexically — the language is line-oriented (language.md), and a
//! declaration always opens its line. An error message names what it is
//! about in backticks; the first name that is declared somewhere places
//! the diagnostic.

use crate::connectors::{
    BUILTIN_TYPES, PortDir, attr_params, bool_params, builtin, choice_values, text_params,
};
use crate::doc::{LoxoneDoc, ports};
use crate::logic::{
    CompileOptions, LintFinding, LintKind, Module, TemplateParam, compile, finish_lint,
    lint_access, lint_circuits, lint_dead_outputs, lint_implicit_zero, lint_source, lint_tiles,
    resolve_extern_uuids, validate_ports,
};
use crate::port_meta::port_meta;
use crate::{Error, Lockfile, MAX_ERRORS, Project};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
    pub message: String,
    /// A lint finding on a declaration: its kind and the declaration's
    /// line, where a `# lint: allow <kind>` comment would go above.
    pub allow: Option<(LintKind, usize)>,
}

/// A place in a file: line and byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub file: PathBuf,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

/// A name a statement declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decl {
    pub slug: String,
    /// `extern`, `block`, `instance`, `let`, `template`, `schedule`,
    /// `access`, `recipients`, `tiles`, `rule` or `moods`
    pub kind: &'static str,
    /// The block type (`extern`/`block`) or template (`instance`)
    pub ty: Option<String>,
    pub span: Span,
}

/// The files that make one module, and the project that compiles it.
#[derive(Debug, Clone)]
pub struct Unit {
    pub files: Vec<PathBuf>,
    /// The module is a directory of fragments
    pub fragments: bool,
    pub project: Option<Project>,
}

/// A file a rename rewrites: its text now and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub file: PathBuf,
    pub old: String,
    pub new: String,
}

/// The `X` of a diagnostic's "did you mean `X`?", when it is a name.
pub fn suggestion(message: &str) -> Option<&str> {
    let rest = &message[message.find("did you mean `")? + "did you mean `".len()..];
    let fix = &rest[..rest.find('`')?];
    is_name(fix).then_some(fix)
}

/// The `(new, old)` of a diagnostic's "write `NEW` instead of `OLD`" —
/// the exact replacement a v1 spelling names.
pub fn replacement(message: &str) -> Option<(&str, &str)> {
    let at = message
        .find("Write `")
        .or_else(|| message.find("write `"))?;
    let rest = &message[at + "write `".len()..];
    let (new, rest) = rest.split_once("` instead of `")?;
    let old = &rest[..rest.find('`')?];
    (!old.is_empty()).then_some((new, old))
}

/// Where `old`, a list of arguments (`Mode: 4, Month: 10`), stands in
/// `text` from byte `from` on, written over several lines: each `, `
/// matches a comma and any white space. The byte range, `None` when it
/// is not there.
pub fn find_arguments(text: &str, from: usize, old: &str) -> Option<(usize, usize)> {
    let parts: Vec<&str> = old.split(", ").collect();
    let mut search = from;
    while let Some(at) = text.get(search..)?.find(parts[0]) {
        let start = search + at;
        let mut end = start + parts[0].len();
        let fits = parts[1..].iter().all(|p| {
            let Some(rest) = text[end..].strip_prefix(',') else {
                return false;
            };
            let gap = rest.len() - rest.trim_start().len();
            if !rest[gap..].starts_with(p) {
                return false;
            }
            end += 1 + gap + p.len();
            true
        });
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        let whole = !text[..start].chars().next_back().is_some_and(word)
            && !text[end..].chars().next().is_some_and(word);
        if fits && whole {
            return Some((start, end));
        }
        search = start + 1;
    }
    None
}

/// The `CLAIM` of a diagnostic's "claim it with `CLAIM`": the statement
/// the replacement needs next to it.
pub fn claim_to_add(message: &str) -> Option<&str> {
    let rest = &message[message.find("claim it with `")? + "claim it with `".len()..];
    let claim = &rest[..rest.find('`')?];
    (!claim.is_empty()).then_some(claim)
}

/// The `page "…"` line of a diagnostic's "Start the file with `page
/// \"…\"`": the line to insert above the file's first statement.
pub fn page_to_insert(message: &str) -> Option<&str> {
    let rest =
        &message[message.find("Start the file with `page ")? + "Start the file with `".len()..];
    let line = &rest[..rest.find('`')?];
    (line != "page \"…\"").then_some(line)
}

/// `s` is one identifier.
pub fn is_name(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && c.all(|c| c.is_alphanumeric() || c == '_')
}

/// The declaration kinds rename and references take.
const RENAMEABLE: &[&str] = &["extern", "block", "signal", "instance", "let", "template"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    /// `port`, `type`, `template`, `keyword`, `value`, or a [`Decl::kind`]
    pub kind: &'static str,
    pub detail: Option<String>,
}

type BaseCache = Option<(PathBuf, SystemTime, Arc<LoxoneDoc>)>;

/// What analyses of the same files can share, because it takes long to find.
#[derive(Clone, Default)]
pub struct Cache(Arc<Cached>);

#[derive(Default)]
struct Cached {
    base: Mutex<BaseCache>,
    /// Per module path: the extern UUIDs of the last module that resolved,
    /// so hover still knows them while the text does not parse.
    resolved: Mutex<BTreeMap<PathBuf, BTreeMap<String, String>>>,
}

/// Compiles a module against the base config.
pub type Compiler<'a> = &'a dyn Fn(&LoxoneDoc, &Module, &Lockfile) -> crate::Result<LoxoneDoc>;

/// The open documents (their unsaved text wins over the disk) and what
/// the last analysis resolved.
#[derive(Default)]
pub struct Workspace {
    open: BTreeMap<PathBuf, String>,
    cache: Cache,
}

impl Workspace {
    pub fn new(cache: Cache) -> Workspace {
        Workspace {
            open: BTreeMap::new(),
            cache,
        }
    }

    pub fn open(&mut self, path: PathBuf, text: String) {
        self.open.insert(path, text);
    }

    pub fn close(&mut self, path: &Path) {
        self.open.remove(path);
    }

    /// The text of `path`: the editor's if open, else the disk's.
    pub fn text(&self, path: &Path) -> Option<String> {
        match self.open.get(path) {
            Some(t) => Some(t.clone()),
            None => std::fs::read_to_string(path).ok(),
        }
    }

    /// The module `path` belongs to: the module of the nearest `lox.toml`
    /// above it when that module is or contains the file, else the file
    /// on its own.
    pub fn unit(&self, path: &Path) -> Unit {
        let alone = Unit {
            files: vec![path.to_path_buf()],
            fragments: false,
            project: None,
        };
        let Some(file) = path.ancestors().skip(1).find_map(Project::find) else {
            return alone;
        };
        let Ok(project) = Project::load(&file) else {
            return alone;
        };
        let module = &project.module;
        if module.is_dir() {
            if !same_or_inside(path, module) {
                return alone;
            }
            let mut files = crate::cli::module_dir_files(module).unwrap_or_default();
            // A new file the editor has not saved yet.
            if !files.iter().any(|f| same_file(f, path)) {
                files.push(path.to_path_buf());
                files.sort();
            }
            // Open documents under their editor path, so diagnostics land
            // on the URI the editor knows.
            for f in &mut files {
                if let Some(p) = self.open.keys().find(|p| same_file(p, f)) {
                    *f = p.clone();
                }
            }
            Unit {
                files,
                fragments: true,
                project: Some(project),
            }
        } else if same_file(module, path) {
            Unit {
                files: vec![path.to_path_buf()],
                fragments: false,
                project: Some(project),
            }
        } else {
            alone
        }
    }

    /// Every declaration of the unit, files in order.
    pub fn decls(&self, unit: &Unit) -> Vec<Decl> {
        let mut decls: Vec<Decl> = unit
            .files
            .iter()
            .flat_map(|f| {
                let text = self.text(f).unwrap_or_default();
                scan(&text, f)
            })
            .collect();
        // A call of a template declared anywhere in the unit is an
        // instance; the scan alone cannot tell it from a block.
        let templates: std::collections::BTreeSet<String> = decls
            .iter()
            .filter(|d| d.kind == "template")
            .map(|d| d.slug.clone())
            .collect();
        for d in &mut decls {
            if d.kind == "block" && d.ty.as_deref().is_some_and(|t| templates.contains(t)) {
                d.kind = "instance";
            }
        }
        decls
    }

    /// The diagnostics of every file of `unit` (an empty list clears a
    /// file). `deep` also compiles against the project's base config —
    /// extern resolution, the lockfile, dead outputs — without writing
    /// anything.
    pub fn diagnostics(&self, unit: &Unit, deep: bool) -> BTreeMap<PathBuf, Vec<Diagnostic>> {
        let machine = |lock: &Lockfile| {
            let project = unit.project.as_ref();
            project
                .and_then(|p| p.serial.clone())
                .or_else(|| lock.target.miniserver_serial.clone())
                .and_then(|s| crate::uuid::parse_serial(&s).ok())
                .unwrap_or_default()
        };
        let compiler = |base: &LoxoneDoc, module: &Module, lock: &Lockfile| {
            let opts = CompileOptions {
                machine: machine(lock),
                mint_time_unix: 0,
                page_title: unit.project.as_ref().and_then(|p| p.page.clone()),
                allow_removals: false,
                accept_version: None,
                relayout: Vec::new(),
            };
            compile(base, module, &mut lock.clone(), &opts)
        };
        self.diagnostics_with(unit, deep.then_some(&compiler as Compiler))
    }

    /// [`Self::diagnostics`], deep with the compiler of the caller, who may
    /// have the result at hand.
    pub fn diagnostics_with(
        &self,
        unit: &Unit,
        compiler: Option<Compiler>,
    ) -> BTreeMap<PathBuf, Vec<Diagnostic>> {
        let mut out = self.diagnostics_unsorted(unit, compiler);
        for list in out.values_mut() {
            list.sort_by_key(|d| (d.line, d.start));
        }
        out
    }

    /// Where an error message points, by the names it quotes.
    pub fn place_of(&self, unit: &Unit, message: &str) -> Option<Span> {
        self.try_locate(message, &self.decls(unit), unit)
    }

    /// The errors `e` stands for, each at its place (the first
    /// [`MAX_ERRORS`]). `file` is where a parse error is.
    fn errors_at(&self, unit: &Unit, decls: &[Decl], e: Error, file: &Path) -> Vec<(Span, String)> {
        e.into_list()
            .into_iter()
            .take(MAX_ERRORS)
            .map(|e| match &e {
                Error::Parse { line, msg } => {
                    let n = line.saturating_sub(1);
                    let text = self.text(file).unwrap_or_default();
                    let len = super::text::line(&text, n).len();
                    (span(file, n, 0, len), msg.clone())
                }
                _ => (
                    self.locate(&e.to_string(), decls, unit, file),
                    message_of(&e),
                ),
            })
            .collect()
    }

    /// [`Self::diagnostics`] in the order the checks find them.
    fn diagnostics_unsorted(
        &self,
        unit: &Unit,
        compiler: Option<Compiler>,
    ) -> BTreeMap<PathBuf, Vec<Diagnostic>> {
        let mut out: BTreeMap<PathBuf, Vec<Diagnostic>> =
            unit.files.iter().map(|f| (f.clone(), Vec::new())).collect();
        let decls = self.decls(unit);
        let report = |e: Error, file: &Path, out: &mut BTreeMap<PathBuf, Vec<Diagnostic>>| {
            for (span, message) in self.errors_at(unit, &decls, e, file) {
                push(out, span, Severity::Error, message);
            }
        };

        let mut fragments = Vec::new();
        let mut failed = false;
        for f in &unit.files {
            let text = self.text(f).unwrap_or_default();
            match Module::parse_fragment(&text).and_then(|mut m| {
                m.load_files_with(
                    f.parent().unwrap_or(Path::new(".")),
                    &|p| match self.open.get(p) {
                        Some(t) => Ok(t.clone()),
                        None => std::fs::read_to_string(p),
                    },
                )?;
                Ok(m)
            }) {
                Ok(m) => fragments.push(m),
                Err(e) => {
                    report(e, f, &mut out);
                    failed = true;
                }
            }
        }
        if failed {
            return out;
        }
        let module = Module::from_fragments(fragments);
        let first = unit.files[0].clone();
        let checked = module.with_expanded(|x| {
            x.validate()?;
            let (x, _) = x.desugar()?;
            x.validate()?;
            validate_ports(&x)
        });
        if let Err(e) = checked {
            report(e, &first, &mut out);
            return out;
        }
        let mut findings = lint_source(&module).unwrap_or_default();
        let mut project_lints = false;

        if let Some(project) = &unit.project
            && let Some(base) = self.base_doc(&project.base)
        {
            let lock = if project.lock.exists() {
                Lockfile::load(&project.lock).ok()
            } else {
                Some(Lockfile::new())
            };
            if let Some(lock) = lock {
                if let Ok(r) = resolve_extern_uuids(&base, &module, &lock) {
                    let mut all = self.cache.0.resolved.lock().unwrap();
                    all.insert(project.module.clone(), r);
                }
                if let Some(compiler) = compiler {
                    match compiler(&base, &module, &lock) {
                        Ok(compiled) => {
                            findings.extend(
                                lint_dead_outputs(&module, &lock, &compiled).unwrap_or_default(),
                            );
                            findings.extend(
                                lint_circuits(&module, &lock, &compiled).unwrap_or_default(),
                            );
                            findings.extend(
                                lint_implicit_zero(&module, &lock, &compiled).unwrap_or_default(),
                            );
                            findings.extend(lint_tiles(&module, &compiled));
                            findings.extend(lint_access(&compiled));
                            project_lints = true;
                        }
                        Err(e) => report(e, &first, &mut out),
                    }
                }
            }
        }
        let findings = finish_lint(&module, findings.clone(), project_lints).unwrap_or(findings);
        for f in findings {
            let (span, decl_line) = self.lint_span(&f, &decls, unit, &first);
            let allow = decl_line.map(|n| (f.kind, n));
            out.entry(span.file).or_default().push(Diagnostic {
                line: span.line,
                start: span.start,
                end: span.end,
                severity: Severity::Warning,
                message: format!("{}: {}", f.kind.label(), f.detail),
                allow,
            });
        }
        out
    }

    /// The base config of a project, parsed once per modification time.
    fn base_doc(&self, path: &Path) -> Option<Arc<LoxoneDoc>> {
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
        let mut cached = self.cache.0.base.lock().unwrap();
        if let Some((p, t, doc)) = &*cached
            && p == path
            && *t == mtime
        {
            return Some(doc.clone());
        }
        let doc = Arc::new(LoxoneDoc::parse(&std::fs::read(path).ok()?).ok()?);
        *cached = Some((path.to_path_buf(), mtime, doc.clone()));
        Some(doc)
    }

    /// Where an error message points. Of the names in backticks: a use
    /// `slug.port` of two of them (`extern \`w\` has no port \`Qx\``),
    /// else a name inside the declaration of another (an argument key),
    /// else the declaration of the first declared one, else the first use
    /// of one, else the top of `fallback`.
    fn locate(&self, message: &str, decls: &[Decl], unit: &Unit, fallback: &Path) -> Span {
        self.try_locate(message, decls, unit)
            .unwrap_or_else(|| span(fallback, 0, 0, 0))
    }

    /// [`Self::locate`] without the fallback.
    fn try_locate(&self, message: &str, decls: &[Decl], unit: &Unit) -> Option<Span> {
        // "`defaults Type(…)` …": that statement.
        if let Some(rest) = message.split("`defaults ").nth(1)
            && let Some(ty) = rest.split('(').next()
            && let Some(s) = self.first_text(&format!("defaults {ty}"), unit)
        {
            return Some(s);
        }
        // "write `a.Q` instead of `a_ein.Q`": the old spelling, so the quick
        // fix applies.
        if let Some((_, old)) = replacement(message)
            && let Some(s) = self.first_text(old, unit)
        {
            return Some(s);
        }
        // "duplicate name `x`": the second declaration.
        if let Some(rest) = message.split("duplicate name `").nth(1)
            && let Some(name) = rest.split('`').next()
            && let Some(d) = decls.iter().filter(|d| d.slug == name).nth(1)
        {
            return Some(d.span.clone());
        }
        let spans: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
        // A quoted statement (`b.I2 <- sw.Q`, `g.Gg = …`): where it is
        // written.
        if let Some(stmt) = spans.first().filter(|s| s.contains(' '))
            && let Some(text) = stmt.split('…').next().map(str::trim)
            && let Some(s) = self.first_text(text, unit)
        {
            return Some(s);
        }
        let names: Vec<&str> = spans
            .iter()
            .map(|n| n.split('.').next().unwrap_or(n))
            .collect();
        let declared: Vec<&Decl> = names
            .iter()
            .filter_map(|n| decls.iter().find(|d| d.slug == *n))
            .collect();
        for d in &declared {
            for other in names.iter().filter(|n| **n != d.slug) {
                if let Some(s) = self.port_use(&d.slug, other, unit) {
                    return Some(s);
                }
                if let Some(s) = self.inside_decl(d, other) {
                    return Some(s);
                }
            }
        }
        if let Some(d) = declared.first() {
            return Some(d.span.clone());
        }
        names.iter().find_map(|n| self.first_use(n, unit))
    }

    /// The first occurrence of `needle` in the unit's code (not in a
    /// comment), not inside a longer name.
    fn first_text(&self, needle: &str, unit: &Unit) -> Option<Span> {
        let name_char = |c: char| c.is_alphanumeric() || c == '_';
        unit.files.iter().find_map(|f| {
            let text = self.text(f)?;
            text.split('\n').enumerate().find_map(|(n, line)| {
                let code = code(line);
                code.match_indices(needle).find_map(|(s, _)| {
                    let e = s + needle.len();
                    let before = code[..s].chars().next_back();
                    let after = code[e..].chars().next();
                    (!before.is_some_and(|c| name_char(c) || c == '.')
                        && !after.is_some_and(name_char))
                    .then(|| span(f, n, s, e))
                })
            })
        })
    }

    /// The first `slug.port` in the unit, as the span of `port`.
    fn port_use(&self, slug: &str, port: &str, unit: &Unit) -> Option<Span> {
        unit.files.iter().find_map(|f| {
            let text = self.text(f)?;
            text.split('\n').enumerate().find_map(|(n, line)| {
                let ws: Vec<(usize, usize)> = words(code(line)).collect();
                ws.windows(2).find_map(|w| {
                    let ((s0, e0), (s1, e1)) = (w[0], w[1]);
                    (&line[s0..e0] == slug
                        && s1 == e0 + 1
                        && &line[e0..s1] == "."
                        && &line[s1..e1] == port)
                        .then(|| span(f, n, s1, e1))
                })
            })
        })
    }

    /// `name` within the statement `d` declares (to its closing `)`).
    fn inside_decl(&self, d: &Decl, name: &str) -> Option<Span> {
        let text = self.text(&d.span.file)?;
        for (n, line) in text.split('\n').enumerate().skip(d.span.line).take(64) {
            let code = code(line);
            let from = if n == d.span.line { d.span.end } else { 0 };
            if let Some((s, e)) = words(code).find(|&(s, e)| s >= from && &code[s..e] == name) {
                return Some(span(&d.span.file, n, s, e));
            }
            // A one-line statement ends on its line, a call that spans lines
            // at the `)` that opens a line.
            let ends = if n == d.span.line {
                code.matches('(').count() <= code.matches(')').count()
            } else {
                code.trim_start().starts_with(')')
            };
            if ends {
                break;
            }
        }
        None
    }

    /// Where a lint finding shows, and the line of its declaration when an
    /// allow comment above that line would cover it.
    fn lint_span(
        &self,
        f: &LintFinding,
        decls: &[Decl],
        unit: &Unit,
        fallback: &Path,
    ) -> (Span, Option<usize>) {
        let decl = decls.iter().find(|d| d.slug == f.slug);
        // An unused allow shows on the comment, so its quick fix removes it.
        if f.kind == LintKind::UnusedAllow
            && let Some(s) = self.allow_comment(&f.detail, decl, unit)
        {
            return (s, None);
        }
        // A `defaults` finding is named by its type.
        let defaults = || {
            self.first_text(&format!("defaults {}", f.slug), unit)
                .filter(|s| s.start == self.indent(s))
        };
        let (at, allowable) = match decl {
            Some(d) => (Some(d.span.clone()), ALLOWABLE.contains(&d.kind)),
            None => (defaults(), true),
        };
        let decl_line = at
            .as_ref()
            .filter(|_| allowable && f.kind != LintKind::UnusedAllow)
            .map(|s| s.line);
        // "write `Time: 5min` instead of `Time: 300`": the old text in the
        // statement, so the quick fix applies.
        if let (Some(at), Some((_, old))) = (&at, replacement(&f.detail))
            && let Some(s) = self.text_in_statement(at, old)
        {
            return (s, decl_line);
        }
        // A port assignment (`x.Time = 300`) is its own statement, away
        // from the extern's declaration.
        if let Some((_, old)) = replacement(&f.detail)
            && old.contains(" = ")
            && let Some(s) = self.first_text(old, unit)
        {
            return (s, decl_line);
        }
        match at {
            Some(s) => (s, decl_line),
            None => (
                self.first_use(&f.slug, unit)
                    .unwrap_or_else(|| span(fallback, 0, 0, 0)),
                None,
            ),
        }
    }

    /// The byte length of the indentation of `s`'s line.
    fn indent(&self, s: &Span) -> usize {
        let text = self.text(&s.file).unwrap_or_default();
        let line = super::text::line(&text, s.line);
        line.len() - line.trim_start().len()
    }

    /// The `# lint: allow …` comment an `unused-allow` finding quotes
    /// (`` `# lint: allow …` covers no finding ``): the nearest one above
    /// its declaration, or the first in the unit.
    fn allow_comment(&self, detail: &str, decl: Option<&Decl>, unit: &Unit) -> Option<Span> {
        let quoted = detail.strip_prefix("`#")?;
        let quoted = quoted[..quoted.find('`')?].trim();
        let hit = |f: &Path, n: usize, line: &str| {
            let t = line.trim_start();
            (t.strip_prefix('#').map(str::trim) == Some(quoted))
                .then(|| span(f, n, line.len() - t.len(), line.len()))
        };
        if let Some(d) = decl
            && let Some(text) = self.text(&d.span.file)
        {
            let lines: Vec<&str> = text.split('\n').collect();
            if let Some(s) = (0..d.span.line.min(lines.len()))
                .rev()
                .find_map(|n| hit(&d.span.file, n, lines[n]))
            {
                return Some(s);
            }
        }
        unit.files.iter().find_map(|f| {
            let text = self.text(f)?;
            text.split('\n')
                .enumerate()
                .find_map(|(n, line)| hit(f, n, line))
        })
    }

    /// `needle` in the statement that starts at `at`, not inside a longer
    /// name: on its line after `at`, or on the lines of its argument list.
    fn text_in_statement(&self, at: &Span, needle: &str) -> Option<Span> {
        let text = self.text(&at.file)?;
        for (n, line) in text.split('\n').enumerate().skip(at.line).take(200) {
            let code = code(line);
            let from = if n == at.line { at.end } else { 0 };
            let hit = code.match_indices(needle).find(|&(s, _)| {
                s >= from
                    && !code[..s].chars().next_back().is_some_and(is_ident)
                    && !code[s + needle.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| is_ident(c) || c == '.')
            });
            if let Some((s, _)) = hit {
                return Some(span(&at.file, n, s, s + needle.len()));
            }
            let ends = if n == at.line {
                code.matches('(').count() <= code.matches(')').count()
            } else {
                code.trim_start().starts_with(')')
            };
            if ends {
                break;
            }
        }
        None
    }

    fn first_use(&self, name: &str, unit: &Unit) -> Option<Span> {
        if name.is_empty() {
            return None;
        }
        unit.files.iter().find_map(|f| {
            let text = self.text(f)?;
            text.split('\n').enumerate().find_map(|(n, line)| {
                words(code(line))
                    .find(|&(s, e)| &line[s..e] == name)
                    .map(|(s, e)| span(f, n, s, e))
            })
        })
    }

    /// The module-level name at (`line`, `byte`) in `path` that rename
    /// and references take, with its range: a constant, extern, block,
    /// template or instance declared outside a template body.
    pub fn name_at(&self, path: &Path, line: usize, byte: usize) -> Option<(String, Span)> {
        let text = self.text(path)?;
        let l = super::text::line(&text, line);
        let Word::Name { name, start, end } = word_at(l, byte)? else {
            return None;
        };
        if l[end..].trim_start().starts_with(':') && !l[end..].trim_start().starts_with("::") {
            return None; // an argument key
        }
        if local_in(&text, line, name) {
            return None;
        }
        let unit = self.unit(path);
        let decls = self.decls(&unit);
        decls.iter().find(|d| {
            d.slug == name && RENAMEABLE.contains(&d.kind) && {
                let t = self.text(&d.span.file).unwrap_or_default();
                !in_template_body(&t, d.span.line)
            }
        })?;
        Some((name.to_string(), span(path, line, start, end)))
    }

    /// Every use of the module-level name at (`line`, `byte`) across the
    /// module, its declaration included: the name outside strings and
    /// comments, not as a port (`x.name`) or an argument key (`name:`),
    /// and not inside a template body that declares a name of its own
    /// (a parameter or a block) by it.
    pub fn references(&self, path: &Path, line: usize, byte: usize) -> Vec<Span> {
        let Some((name, _)) = self.name_at(path, line, byte) else {
            return Vec::new();
        };
        let unit = self.unit(path);
        let mut out = Vec::new();
        for f in &unit.files {
            let text = self.text(f).unwrap_or_default();
            let bodies = template_bodies(&text);
            for (n, l) in text.split('\n').enumerate() {
                if bodies
                    .iter()
                    .any(|(lines, locals)| lines.contains(&n) && locals.contains(&name))
                {
                    continue;
                }
                let c = code(l);
                for (s, e) in words(c) {
                    let after = c[e..].trim_start();
                    if c[s..e] == name
                        && !c[..s].ends_with('.')
                        && !(after.starts_with(':') && !after.starts_with("::"))
                    {
                        out.push(span(f, n, s, e));
                    }
                }
            }
        }
        out
    }

    /// The files a rename of the name at (`line`, `byte`) to `new`
    /// changes, with their current and new text. In a project, `loxl
    /// rename`'s verified plan: the fragments and the lockfile (the
    /// compiled output is left to the next compile). A file on its own:
    /// the file.
    pub fn rename(
        &self,
        path: &Path,
        line: usize,
        byte: usize,
        new: &str,
    ) -> Result<Vec<FileEdit>, String> {
        let (old, _) = self
            .name_at(path, line, byte)
            .ok_or("not a name rename takes (a constant, extern, block, template or instance)")?;
        let unit = self.unit(path);
        let sources: Vec<(PathBuf, String)> = unit
            .files
            .iter()
            .map(|f| (f.clone(), self.text(f).unwrap_or_default()))
            .collect();
        let current = |f: &Path| {
            sources
                .iter()
                .find(|(p, _)| p == f)
                .map(|(_, t)| t.clone())
                .unwrap_or_default()
        };
        if let Some(project) = &unit.project {
            let r =
                crate::cli::plan_rename(project, &sources, &old, new).map_err(|e| e.to_string())?;
            let mut out: Vec<FileEdit> = r
                .files
                .into_iter()
                .map(|(file, text)| FileEdit {
                    old: current(&file),
                    file,
                    new: text,
                })
                .collect();
            let lock = r.lock.to_json();
            let disk = std::fs::read_to_string(&project.lock).unwrap_or_default();
            if lock != disk {
                out.push(FileEdit {
                    file: project.lock.clone(),
                    old: self.text(&project.lock).unwrap_or(disk),
                    new: lock,
                });
            }
            return Ok(out);
        }
        crate::logic::valid_slug(new).map_err(|e| message_of(&e))?;
        let text = current(path);
        let mut m = Module::parse_fragment(&text).map_err(|e| e.to_string())?;
        if scan(&text, path).iter().any(|d| d.slug == new) {
            return Err(format!("`{new}` is already declared. Pick another name."));
        }
        crate::logic::rename_slug(&mut m, &old, new);
        m.validate()
            .map_err(|e| format!("after rename: {}", message_of(&e)))?;
        Ok(vec![FileEdit {
            file: path.to_path_buf(),
            old: text,
            new: m.to_text(),
        }])
    }

    /// The declaration of the name at (`line`, `byte`) in `path`. On
    /// `inst.block` or `inst.block.Port`, the block in the template body.
    pub fn definition(&self, path: &Path, line: usize, byte: usize) -> Option<Span> {
        let text = self.text(path)?;
        let word = word_at(super::text::line(&text, line), byte)?;
        let unit = self.unit(path);
        let decls = self.decls(&unit);
        let target = match word {
            Word::Name { name, .. } => name.to_string(),
            // The cursor on `block` of `inst.block`: the scoped block,
            // else the owner of the port.
            Word::Port { slug, port, .. } => {
                let scoped = format!("{slug}.{port}");
                if self.resolve(&decls, &scoped, path).is_some() {
                    scoped
                } else {
                    slug.to_string()
                }
            }
        };
        self.resolve(&decls, &target, path).map(|d| d.span)
    }

    /// The declaration `name` stands for: a module-level name, or
    /// `inst.block`, block `block` of the template `inst` instantiates.
    /// A scoped block comes back under its compiled slug (`inst_block`)
    /// with the span of its declaration in the template body.
    fn resolve(&self, decls: &[Decl], name: &str, path: &Path) -> Option<Decl> {
        let Some((inst, block)) = name.split_once('.') else {
            return find_decl(decls, name, path).cloned();
        };
        let inst_decl = find_decl(decls, inst, path).filter(|d| d.kind == "instance")?;
        let template = decls
            .iter()
            .find(|d| d.kind == "template" && Some(d.slug.as_str()) == inst_decl.ty.as_deref())?;
        let text = self.text(&template.span.file)?;
        let (body, _) = template_bodies(&text)
            .into_iter()
            .find(|(lines, _)| lines.start == template.span.line)?;
        let d = decls.iter().find(|d| {
            d.slug == block
                && d.span.file == template.span.file
                && d.span.line > body.start
                && body.contains(&d.span.line)
        })?;
        Some(Decl {
            slug: format!("{inst}_{block}"),
            ..d.clone()
        })
    }

    /// The block whose ports `decl.Port` names: for an instance, the
    /// block its first output reads (`licht.Q` is an output of the
    /// template), else `decl` itself.
    fn port_owner(&self, decls: &[Decl], decl: &Decl, path: &Path) -> Option<Decl> {
        if decl.kind != "instance" {
            return Some(decl.clone());
        }
        let t = self.template(decls, decl.ty.as_deref()?)?;
        let first = t.outputs.first()?;
        self.resolve(decls, &format!("{}.{}", decl.slug, first.port.slug), path)
    }

    /// Hover text (Markdown) for the name at (`line`, `byte`).
    pub fn hover(&self, path: &Path, line: usize, byte: usize) -> Option<(String, Span)> {
        let text = self.text(path)?;
        let l = super::text::line(&text, line);
        let word = word_at(l, byte)?;
        let unit = self.unit(path);
        let decls = self.decls(&unit);
        let (start, end) = word.range();
        let here = span(path, line, start, end);
        let decl = match word {
            Word::Name { name, .. } => self.resolve(&decls, name, path),
            Word::Port { slug, port, .. } => {
                match self.resolve(&decls, &format!("{slug}.{port}"), path) {
                    // `inst.block`: the scoped block itself.
                    Some(d) => Some(d),
                    None => {
                        let owner = self.resolve(&decls, slug, path)?;
                        let owner = self.port_owner(&decls, &owner, path)?;
                        return Some((self.port_hover(&unit, &owner, port)?, here));
                    }
                }
            }
        };
        let Some(decl) = decl else {
            // A block type: its ports.
            return match word {
                Word::Name { name, .. } if builtin(name).is_some() => {
                    Some((type_hover(name), here))
                }
                _ => None,
            };
        };
        let decl_text = super::text::line(&self.text(&decl.span.file)?, decl.span.line)
            .trim()
            .to_string();
        let mut md = format!("```loxl\n{decl_text}\n```\n");
        if let Word::Port { slug, port, .. } = word {
            md.push_str(&format!(
                "\nBlock `{port}` of instance `{slug}`, compiled as `{}`.\n",
                decl.slug
            ));
        }
        if decl.kind == "block"
            && let Some(taken) = self.defaults_taken(&unit, &decl)
        {
            md.push_str(&taken);
        }
        if let Some(obj) = self.object(&unit, &decl) {
            md.push_str(&obj);
        }
        Some((md, here))
    }

    /// The parameters block `decl` takes from its type's `defaults`
    /// statement: the ones it does not bind itself. A block of a template
    /// body takes them in every instance.
    fn defaults_taken(&self, unit: &Unit, decl: &Decl) -> Option<String> {
        use crate::logic::Item;
        let ty = decl.ty.as_deref()?;
        let items: Vec<Item> = unit
            .files
            .iter()
            .filter_map(|f| Module::parse_fragment(&self.text(f)?).ok())
            .flat_map(|m| m.items)
            .collect();
        let d = items.iter().find_map(|i| match i {
            Item::Defaults(d) if d.block_type == ty => Some(d),
            _ => None,
        })?;
        // The template whose body holds the declaration, if one does.
        let text = self.text(&decl.span.file)?;
        let lines: Vec<&str> = text.split('\n').collect();
        let template = template_bodies(&text)
            .into_iter()
            .find(|(body, _)| body.start < decl.span.line && body.contains(&decl.span.line))
            .and_then(|(body, _)| {
                let head = code(lines.get(body.start)?)
                    .trim_start()
                    .strip_prefix("template ")?;
                Some(head.split(|c: char| !is_ident(c)).next()?.to_string())
            });
        let scope: &[Item] = match &template {
            Some(name) => items.iter().find_map(|i| match i {
                Item::Template(t) if &t.name == name => Some(t.body.as_slice()),
                _ => None,
            })?,
            None => &items,
        };
        let block = scope.iter().find_map(|i| match i {
            Item::Block(b) if b.slug == decl.slug => Some(b),
            _ => None,
        })?;
        let lines: Vec<String> = crate::logic::defaults_taken(d, block)
            .map(|(p, v)| format!("\t{p}: {v},\n"))
            .collect();
        if lines.is_empty() {
            return None;
        }
        Some(format!(
            "\nFrom `defaults {ty}(…)`:\n```loxl\n{}```\n",
            lines.concat()
        ))
    }

    /// The base object a declaration stands for: an extern's resolved
    /// object, a managed block's pinned one.
    fn object(&self, unit: &Unit, decl: &Decl) -> Option<String> {
        let project = unit.project.as_ref()?;
        let uuid = match decl.kind {
            "extern" => self
                .cache
                .0
                .resolved
                .lock()
                .unwrap()
                .get(&project.module)?
                .get(&decl.slug)?
                .clone(),
            "block" | "signal" => {
                let lock = Lockfile::load(&project.lock).ok()?;
                match lock.objects.get(&decl.slug) {
                    Some(o) => o.uuid.clone(),
                    None => return Some("\nNot compiled yet: the next compile creates it.".into()),
                }
            }
            _ => return None,
        };
        let base = self.base_doc(&project.base)?;
        Some(match describe(&base, &uuid) {
            Some(d) => format!("\n{d}\n\n`{uuid}`"),
            None => format!("\n`{uuid}` (not in the base config)"),
        })
    }

    fn port_hover(&self, unit: &Unit, decl: &Decl, port: &str) -> Option<String> {
        let ty = decl.ty.as_deref()?;
        if let Some(spec) = builtin(ty).and_then(|s| s.iter().find(|p| p.name == port)) {
            let mut md = format!("**{ty}.{port}** — {}", dir_name(spec.dir));
            if let Some(d) = crate::port_doc::describe(ty, port) {
                md.push_str(&format!("\n\n{d}\n"));
            }
            let meta = port_meta(ty, port);
            let gui = crate::gui_defaults::gui_default(ty, port);
            for (k, v) in [
                ("label", meta.and_then(|m| m.label)),
                ("unit", meta.and_then(|m| m.unit)),
                ("min", meta.and_then(|m| m.min)),
                ("max", meta.and_then(|m| m.max)),
                ("default", gui.or_else(|| meta.and_then(|m| m.default))),
            ] {
                if let Some(v) = v {
                    md.push_str(&format!("\n- {k}: `{v}`"));
                }
            }
            if gui.is_some() {
                md.push_str(
                    "\n\nA new block gets the default when the source leaves the port out. \
                     A block that already exists has 0 there unless it has a value.",
                );
            }
            return Some(md);
        }
        self.base_ports(unit, decl)?
            .iter()
            .any(|k| k == port)
            .then(|| format!("**{ty}.{port}** — a connector of the base object"))
    }

    /// An extern's connectors in the base config.
    fn base_ports(&self, unit: &Unit, decl: &Decl) -> Option<Vec<String>> {
        let project = unit.project.as_ref()?;
        let uuid = self
            .cache
            .0
            .resolved
            .lock()
            .unwrap()
            .get(&project.module)?
            .get(&decl.slug)?
            .clone();
        let base = self.base_doc(&project.base)?;
        let path = base.index().by_uuid.get(&uuid)?.clone();
        let ty = decl.ty.as_deref().unwrap_or("");
        Some(
            ports(base.element_at(&path)?)
                .into_iter()
                .map(|p| crate::port_names::name_of(ty, &p.key).to_string())
                .collect(),
        )
    }

    /// Completions at (`line`, `byte`): the ports after `slug.`, the block
    /// types after `name =`, the declared names elsewhere.
    pub fn completion(&self, path: &Path, line: usize, byte: usize) -> Vec<Completion> {
        let Some(text) = self.text(path) else {
            return Vec::new();
        };
        let l = super::text::line(&text, line);
        let byte = byte.min(l.len());
        let before = &l[..byte];
        let partial = before.len()
            - before
                .chars()
                .rev()
                .take_while(|c| is_ident(*c))
                .map(char::len_utf8)
                .sum::<usize>();
        if code(before).len() < before.len() {
            return Vec::new(); // a comment
        }
        let unit = self.unit(path);
        let decls = self.decls(&unit);
        if let Some(quote) = open_quote(before) {
            return self.text_completions(&unit, &text, line, &before[..quote]);
        }
        if before[..partial].ends_with('.') {
            let slug_end = partial - 1;
            // `slug.` or `inst.block.`
            let slug_start = before[..slug_end]
                .char_indices()
                .rev()
                .take_while(|(_, c)| is_ident(*c) || *c == '.')
                .last()
                .map_or(slug_end, |(i, _)| i);
            let slug = &before[slug_start..slug_end];
            let Some(decl) = self.resolve(&decls, slug, path) else {
                return Vec::new();
            };
            if decl.kind == "instance" {
                return self.instance_completions(&unit, &decls, &decl);
            }
            return self.port_completions(&unit, &decl);
        }
        if let Some((callee, open)) = key_position(&text, line, &before[..partial]) {
            // A key the call binds already is not offered again.
            let bound = bound_keys(&text, open, (line, partial));
            return self
                .key_completions(&unit, &decls, &callee)
                .into_iter()
                .filter(|c| !bound.contains(&c.label))
                .collect();
        }
        if is_type_position(&before[..partial]) {
            let mut out: Vec<Completion> = BUILTIN_TYPES
                .iter()
                .map(|t| Completion {
                    label: t.to_string(),
                    kind: "type",
                    detail: crate::blockdoc::summary(t).map(str::to_string),
                })
                .collect();
            out.extend(
                decls
                    .iter()
                    .filter(|d| d.kind == "template")
                    .map(|d| Completion {
                        label: d.slug.clone(),
                        kind: "template",
                        detail: None,
                    }),
            );
            return out;
        }
        let mut out = Vec::new();
        if partial == 0 {
            out.extend(KEYWORDS.iter().map(|(word, what)| Completion {
                label: word.to_string(),
                kind: "keyword",
                detail: Some(what.to_string()),
            }));
        }
        if let Some((key, ty)) = value_position(&text, line, &before[..partial])
            && bool_params(&ty).contains(&key.as_str())
        {
            out.extend(["on", "off"].map(|word| Completion {
                label: word.to_string(),
                kind: "value",
                detail: None,
            }));
        }
        // What the template around it declares, then every name: not the
        // insides of other templates.
        let bodies = template_bodies(&text);
        let here = bodies.iter().find(|(lines, _)| lines.contains(&line));
        for name in here.iter().flat_map(|(_, locals)| locals) {
            if !decls.iter().any(|d| d.slug == *name) {
                out.push(Completion {
                    label: name.clone(),
                    kind: "let",
                    detail: Some("parameter".to_string()),
                });
            }
        }
        let mut inner: BTreeMap<&Path, Vec<std::ops::Range<usize>>> = BTreeMap::new();
        for f in &unit.files {
            let t = if f == path {
                text.clone()
            } else {
                self.text(f).unwrap_or_default()
            };
            let lines = template_bodies(&t).into_iter().map(|(lines, _)| lines);
            inner.insert(f, lines.collect());
        }
        let visible = |d: &Decl| {
            let body = inner
                .get(d.span.file.as_path())
                .and_then(|all| all.iter().find(|l| l.contains(&d.span.line)));
            body.is_none_or(|l| l.start == d.span.line || d.span.file == path && l.contains(&line))
        };
        let mut seen = std::collections::BTreeSet::new();
        out.extend(
            decls
                .iter()
                .filter(|d| d.kind != "template" && visible(d) && seen.insert(d.slug.clone()))
                .map(|d| Completion {
                    label: d.slug.clone(),
                    kind: d.kind,
                    detail: d.ty.clone(),
                }),
        );
        out
    }

    /// Inside a string: the rooms or categories after `room`, the words a
    /// setting takes. `before` ends at the quote.
    fn text_completions(
        &self,
        unit: &Unit,
        text: &str,
        line: usize,
        before: &str,
    ) -> Vec<Completion> {
        let value = |label: String| Completion {
            label,
            kind: "value",
            detail: None,
        };
        let key = before.trim_end().trim_end_matches([':', '=']).trim_end();
        let word = &key[key.len() - key.chars().rev().take_while(|c| is_ident(*c)).count()..];
        let ty = match word {
            "room" => "Place",
            "category" => "Category",
            _ => {
                return value_position(text, line, before)
                    .and_then(|(key, ty)| choice_values(&ty, &key))
                    .unwrap_or_default()
                    .iter()
                    .map(|(word, _)| value(word.to_string()))
                    .collect();
            }
        };
        let Some(base) = unit.project.as_ref().and_then(|p| self.base_doc(&p.base)) else {
            return Vec::new();
        };
        let titles: std::collections::BTreeSet<String> = base
            .objects()
            .into_iter()
            .filter(|o| o.block_type == ty)
            .filter_map(|o| o.title)
            .collect();
        titles.into_iter().map(value).collect()
    }

    /// Where the word or text that [`Self::completion`] completes begins.
    pub fn completion_start(line: &str, byte: usize) -> usize {
        let before = &line[..byte.min(line.len())];
        match open_quote(before) {
            Some(quote) => quote + 1,
            None => {
                let word = before.chars().rev().take_while(|c| is_ident(*c));
                before.len() - word.count()
            }
        }
    }

    /// The argument keys a call takes: a `defaults` statement its type's
    /// parameters, a block its inputs and parameters, an instance its
    /// template's parameters.
    fn key_completions(&self, unit: &Unit, decls: &[Decl], callee: &Callee) -> Vec<Completion> {
        let (ty, dirs): (&str, &[PortDir]) = match callee {
            Callee::Defaults(ty) => (ty, &[PortDir::Param]),
            Callee::Block(ty) if builtin(ty).is_some() || !attr_params(ty).is_empty() => {
                (ty, &[PortDir::Input, PortDir::Param])
            }
            // a template is named like a type
            Callee::Block(name) | Callee::Template(name) => {
                let Some(t) = self.template(decls, name) else {
                    return Vec::new();
                };
                return t
                    .params
                    .iter()
                    .map(|p| {
                        let (name, detail) = match p {
                            TemplateParam::Object { name, block_type } => {
                                (name, block_type.clone())
                            }
                            TemplateParam::Value {
                                name,
                                kind,
                                default,
                                ..
                            } => (
                                name,
                                match default {
                                    Some(d) => format!("{} = {d}", kind.keyword()),
                                    None => kind.keyword().to_string(),
                                },
                            ),
                            TemplateParam::Input { name } => (name, "input".to_string()),
                            TemplateParam::Set { name, kind, .. } => {
                                (name, kind.keyword().to_string())
                            }
                        };
                        Completion {
                            label: name.clone(),
                            kind: "port",
                            detail: Some(detail),
                        }
                    })
                    .collect();
            }
        };
        let block = Decl {
            slug: String::new(),
            kind: "block",
            ty: Some(ty.to_string()),
            span: span(Path::new(""), 0, 0, 0),
        };
        let keep: Vec<&str> = builtin(ty)
            .unwrap_or_default()
            .iter()
            .filter(|p| dirs.contains(&p.dir))
            .map(|p| p.name)
            .collect();
        let mut out: Vec<Completion> = self
            .port_completions(unit, &block)
            .into_iter()
            .filter(|c| keep.contains(&c.label.as_str()))
            .filter(|c| !crate::logic::calendar::is_raw_date(ty, &c.label))
            .collect();
        // A calendar entry's mode and date, not its stored attributes.
        if ty == crate::logic::calendar::BLOCK_TYPE {
            out.extend(
                crate::logic::calendar::SOURCE_KEYS
                    .iter()
                    .map(|(key, detail)| Completion {
                        label: (*key).to_string(),
                        kind: "port",
                        detail: Some((*detail).to_string()),
                    }),
            );
        }
        // Settings the block's element holds (`Desc:`, `At:` …).
        if matches!(callee, Callee::Block(_)) {
            out.extend(
                attr_params(ty)
                    .into_iter()
                    .filter(|a| !crate::logic::calendar::is_raw_date(ty, a))
                    .map(|a| Completion {
                        label: a.to_string(),
                        kind: "port",
                        detail: Some(setting_detail(ty, a)),
                    }),
            );
        }
        out
    }

    /// After `instance.`: the template's outputs (`licht.Q`) and its
    /// blocks (`licht.taster`).
    fn instance_completions(&self, _unit: &Unit, decls: &[Decl], inst: &Decl) -> Vec<Completion> {
        let Some(t) = inst.ty.as_deref().and_then(|ty| self.template(decls, ty)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for o in &t.outputs {
            out.push(Completion {
                label: o.name.clone(),
                kind: "port",
                detail: Some(o.port.to_string()),
            });
        }
        for item in &t.body {
            let (slug, ty) = match item {
                crate::logic::Item::Block(b) => (&b.slug, Some(b.block_type.as_str())),
                crate::logic::Item::Instance(b) => (&b.slug, Some(b.block_type.as_str())),
                crate::logic::Item::Signal(s) => (&s.slug, s.expr.top_block_type()),
                _ => continue,
            };
            out.push(Completion {
                label: slug.clone(),
                kind: "block",
                detail: ty.map(str::to_string),
            });
        }
        out
    }

    /// The template `name`, parsed from its declaration to its `end`.
    fn template(&self, decls: &[Decl], name: &str) -> Option<crate::logic::TemplateDecl> {
        let d = decls
            .iter()
            .find(|d| d.kind == "template" && d.slug == name)?;
        let text = self.text(&d.span.file)?;
        let lines: Vec<&str> = text.split('\n').skip(d.span.line).collect();
        let end = lines.iter().position(|l| code(l).trim() == "end")?;
        let m = Module::parse_fragment(&lines[..=end].join("\n")).ok()?;
        m.items.into_iter().find_map(|i| match i {
            crate::logic::Item::Template(t) => Some(t),
            _ => None,
        })
    }

    fn port_completions(&self, unit: &Unit, decl: &Decl) -> Vec<Completion> {
        let ty = decl.ty.as_deref().unwrap_or("");
        let detail = |key: &str, dir: Option<PortDir>| {
            let label = port_meta(ty, key).and_then(|m| m.label);
            let head = match (dir, label) {
                (Some(d), Some(l)) => format!("{} ({l})", dir_name(d)),
                (Some(d), None) => dir_name(d).to_string(),
                (None, _) => return None,
            };
            Some(match crate::port_doc::describe(ty, key) {
                Some(doc) => format!("{head} — {doc}"),
                None => head,
            })
        };
        let spec = builtin(ty);
        let keys: Vec<String> = match (decl.kind, self.base_ports(unit, decl)) {
            ("extern", Some(keys)) => keys,
            _ => spec
                .map(|s| s.iter().map(|p| p.name.to_string()).collect())
                .unwrap_or_default(),
        };
        keys.into_iter()
            .map(|key| {
                let dir = spec.and_then(|s| s.iter().find(|p| p.name == key).map(|p| p.dir));
                Completion {
                    detail: detail(&key, dir),
                    label: key,
                    kind: "port",
                }
            })
            .collect()
    }

    /// The declarations of one file, for the outline.
    pub fn symbols(&self, path: &Path) -> Vec<Decl> {
        scan(&self.text(path).unwrap_or_default(), path)
    }
}

/// The file and 1-based line a module error is about, found the way the
/// language server places its diagnostics: by the names the message
/// quotes. `None` when no file of the module mentions them.
pub fn locate_error(files: &[PathBuf], message: &str) -> Option<(PathBuf, usize)> {
    let ws = Workspace::default();
    let unit = Unit {
        files: files.to_vec(),
        fragments: files.len() > 1,
        project: None,
    };
    let decls = ws.decls(&unit);
    ws.try_locate(message, &decls, &unit)
        .map(|s| (s.file, s.line + 1))
}

/// The file at `path` in canonical form (`loxl fmt`), if it parses. Its
/// operating modes are spelled by the slugs the whole unit gives them.
pub fn format(ws: &Workspace, path: &Path) -> Option<String> {
    let mut module = Module::parse_fragment(&ws.text(path)?).ok()?;
    let unit = ws.unit(path);
    let siblings: Vec<Module> = unit
        .files
        .iter()
        .filter(|f| f.as_path() != path)
        .filter_map(|f| Module::parse_fragment(&ws.text(f)?).ok())
        .collect();
    let spellings =
        crate::logic::ModeSpellings::of(siblings.iter().chain(std::iter::once(&module)));
    spellings.apply(&mut module);
    Some(module.to_text())
}

/// The declarations a `# lint: allow` comment right above covers.
const ALLOWABLE: &[&str] = &["extern", "block", "instance", "signal", "let", "template"];

fn push(
    out: &mut BTreeMap<PathBuf, Vec<Diagnostic>>,
    span: Span,
    severity: Severity,
    message: String,
) {
    out.entry(span.file).or_default().push(Diagnostic {
        line: span.line,
        start: span.start,
        end: span.end,
        severity,
        message,
        allow: None,
    });
}

/// The message without the error-kind prefix the CLI shows.
fn message_of(e: &Error) -> String {
    match e {
        Error::Compile(m) => m.clone(),
        other => other.to_string(),
    }
}

fn span(file: &Path, line: usize, start: usize, end: usize) -> Span {
    Span {
        file: file.to_path_buf(),
        line,
        start,
        end,
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

fn same_or_inside(path: &Path, dir: &Path) -> bool {
    if path.starts_with(dir) {
        return true;
    }
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    // The file may not exist yet: compare its directory.
    let parent = path
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .unwrap_or_default();
    parent.starts_with(&dir)
}

/// The declaration of `slug`, the one in `path` first.
fn find_decl<'d>(decls: &'d [Decl], slug: &str, path: &Path) -> Option<&'d Decl> {
    decls
        .iter()
        .find(|d| d.slug == slug && d.span.file == path)
        .or_else(|| decls.iter().find(|d| d.slug == slug))
}

fn dir_name(d: PortDir) -> &'static str {
    match d {
        PortDir::Input => "input",
        PortDir::Output => "output",
        PortDir::Param => "parameter",
        PortDir::Api => "api",
    }
}

fn type_hover(ty: &str) -> String {
    let mut md = format!("**{ty}**\n");
    if let Some(s) = crate::blockdoc::summary(ty) {
        md.push_str(&format!("\n{s}\n"));
    }
    if let Some(url) = crate::blockdoc::kb_url(ty) {
        md.push_str(&format!("\n[Loxone documentation]({url})\n"));
    }
    for p in builtin(ty).unwrap_or_default() {
        md.push_str(&format!("\n- `{}` {}", p.name, dir_name(p.dir)));
        if let Some(l) = port_meta(ty, p.key).and_then(|m| m.label) {
            md.push_str(&format!(" ({l})"));
        }
    }
    for a in attr_params(ty) {
        md.push_str(&format!("\n- `{a}` {}", setting_detail(ty, a)));
    }
    md
}

/// What a setting takes: its words, text, on/off or a value.
fn setting_detail(ty: &str, param: &str) -> String {
    if let Some(choices) = choice_values(ty, param) {
        format!("setting: {}", crate::connectors::choice_list(choices))
    } else if bool_params(ty).contains(&param) {
        "setting: on or off".to_string()
    } else if text_params(ty).contains(&param) {
        "setting: text".to_string()
    } else {
        "setting".to_string()
    }
}

/// Type, title, room and page of the object `uuid` in `doc`.
fn describe(doc: &LoxoneDoc, uuid: &str) -> Option<String> {
    let index = doc.index();
    let path = index.by_uuid.get(uuid)?;
    let el = doc.element_at(path)?;
    let title_of = |u: &str| {
        let p = index.by_uuid.get(u)?;
        doc.element_at(p)?
            .attr_decoded("Title")
            .map(|t| t.into_owned())
    };
    let mut parts = vec![format!(
        "`{}` \"{}\"",
        el.attr("Type").unwrap_or("?"),
        el.attr_decoded("Title").unwrap_or_default()
    )];
    if let Some(room) = el
        .child_elements()
        .find(|c| c.name == "IoData")
        .and_then(|io| io.attr("Pr"))
        .and_then(title_of)
    {
        parts.push(format!("room \"{room}\""));
    }
    if let Some(page) = (0..path.len()).rev().find_map(|k| {
        let e = doc.element_at(&path[..k])?;
        (e.name == "C" && e.attr("Type") == Some("Page"))
            .then(|| e.attr_decoded("Title").unwrap_or_default().into_owned())
    }) {
        parts.push(format!("page \"{page}\""));
    }
    Some(parts.join(", "))
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The part of `line` before a comment.
fn code(line: &str) -> &str {
    let mut in_str = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if in_str => escaped = true,
            '"' => in_str = !in_str,
            '#' if !in_str => return &line[..i],
            _ => {}
        }
    }
    line
}

/// The identifiers of `code` outside strings, as byte ranges.
fn words(code: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut out = Vec::new();
    let mut in_str = false;
    let mut escaped = false;
    let mut start: Option<usize> = None;
    for (i, c) in code.char_indices() {
        if in_str {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        if is_ident(c) {
            start.get_or_insert(i);
            continue;
        }
        if let Some(s) = start.take() {
            out.push((s, i));
        }
        if c == '"' {
            in_str = true;
        }
    }
    if let Some(s) = start {
        out.push((s, code.len()));
    }
    out.into_iter()
        .filter(|&(s, _)| !code[s..].starts_with(|c: char| c.is_ascii_digit()))
}

/// The name under the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Word<'a> {
    Name {
        name: &'a str,
        start: usize,
        end: usize,
    },
    /// `slug.port`, the cursor on the port; `slug` may be a scoped
    /// `inst.block`
    Port {
        slug: &'a str,
        port: &'a str,
        start: usize,
        end: usize,
    },
}

impl Word<'_> {
    fn range(&self) -> (usize, usize) {
        match *self {
            Word::Name { start, end, .. } | Word::Port { start, end, .. } => (start, end),
        }
    }
}

fn word_at(line: &str, byte: usize) -> Option<Word<'_>> {
    let code = code(line);
    let list: Vec<(usize, usize)> = words(code).collect();
    let i = list.iter().position(|&(s, e)| s <= byte && byte <= e)?;
    let (s, e) = list[i];
    if s > 0 && code[..s].ends_with('.') && i > 0 && list[i - 1].1 == s - 1 {
        // `inst.block.Port`: the owner is `inst.block`.
        let mut ps = list[i - 1].0;
        if i > 1 && ps > 0 && list[i - 2].1 == ps - 1 && code[..ps].ends_with('.') {
            ps = list[i - 2].0;
        }
        let pe = list[i - 1].1;
        return Some(Word::Port {
            slug: &code[ps..pe],
            port: &code[s..e],
            start: s,
            end: e,
        });
    }
    Some(Word::Name {
        name: &code[s..e],
        start: s,
        end: e,
    })
}

/// The template bodies of `text`: the lines from `template` to its `end`,
/// and the names the template declares (its parameters and blocks).
fn template_bodies(text: &str) -> Vec<(std::ops::Range<usize>, Vec<String>)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut n = 0;
    while n < lines.len() {
        let c = code(lines[n]);
        let Some(rest) = c.trim_start().strip_prefix("template ") else {
            n += 1;
            continue;
        };
        let start = n;
        let mut locals: Vec<String> = Vec::new();
        // `template Name(p: Type, q: number = 3)`: the word before a `:` or `=`.
        if let Some((_, params)) = rest.split_once('(') {
            let params = params.split(')').next().unwrap_or("");
            for p in params.split(',') {
                if let Some((name, _)) = p.split_once([':', '=']) {
                    locals.push(name.trim().to_string());
                }
            }
        }
        n += 1;
        while n < lines.len() && code(lines[n]).trim() != "end" {
            n += 1;
        }
        let body = lines[start + 1..n.min(lines.len())].join("\n");
        locals.extend(scan(&body, Path::new("")).into_iter().map(|d| d.slug));
        out.push((start..n + 1, locals));
        n += 1;
    }
    out
}

fn in_template_body(text: &str, line: usize) -> bool {
    template_bodies(text)
        .iter()
        .any(|(lines, _)| lines.start < line && lines.contains(&line))
}

/// `name` at `line` is a template's own (a parameter or a block of the
/// body it is in).
fn local_in(text: &str, line: usize, name: &str) -> bool {
    template_bodies(text)
        .iter()
        .any(|(lines, locals)| lines.contains(&line) && locals.iter().any(|l| l == name))
}

/// The call an argument list belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Callee {
    /// `defaults Type(`
    Defaults(String),
    /// `name = Type(`
    Block(String),
    /// `name = template(`
    Template(String),
}

/// `code` with the inside of its strings blanked, byte for byte, so
/// parentheses in a label do not count.
fn blank_strings(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let (mut in_str, mut escaped) = (false, false);
    for c in code.chars() {
        let keep = match c {
            _ if escaped => {
                escaped = false;
                false
            }
            '\\' if in_str => {
                escaped = true;
                false
            }
            '"' => {
                in_str = !in_str;
                true
            }
            _ => !in_str,
        };
        if keep {
            out.push(c);
        } else {
            out.extend(std::iter::repeat_n(' ', c.len_utf8()));
        }
    }
    out
}

/// The call whose argument key goes at the end of `before` (the start of
/// line `line` of `text` up to the word being typed): `before` is blank
/// or ends after `(` or `,`, inside the argument list of a `defaults`
/// statement, a block or an instance. With it, where its `(` is (line,
/// byte).
fn key_position(text: &str, line: usize, before: &str) -> Option<(Callee, (usize, usize))> {
    let t = before.trim_end();
    if !(t.trim_start().is_empty() || t.ends_with('(') || t.ends_with(',')) {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut depth = 0usize;
    for n in (line.saturating_sub(200)..=line).rev() {
        let blanked = blank_strings(code(lines.get(n)?));
        let part = if n == line {
            &blanked[..before.len().min(blanked.len())]
        } else {
            &blanked[..]
        };
        for (i, c) in part.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' if depth > 0 => depth -= 1,
                '(' => return callee(&part[..i]).map(|c| (c, (n, i))),
                _ => {}
            }
        }
    }
    None
}

/// The key and block type whose value goes at the end of `before`:
/// `Key: ` inside the argument list of a block.
fn value_position(text: &str, line: usize, before: &str) -> Option<(String, String)> {
    let head = before.trim_end().strip_suffix(':')?;
    let start = head.len() - head.chars().rev().take_while(|c| is_ident(*c)).count();
    match key_position(text, line, &head[..start])?.0 {
        Callee::Block(ty) | Callee::Defaults(ty) => Some((head[start..].to_string(), ty)),
        Callee::Template(_) => None,
    }
}

/// Where the string is opened that `before` ends in.
fn open_quote(before: &str) -> Option<usize> {
    let mut open = None;
    let mut escaped = false;
    for (i, c) in before.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if open.is_some() => escaped = true,
            '"' if open.is_some() => open = None,
            '"' => open = Some(i),
            '#' if open.is_none() => return None,
            _ => {}
        }
    }
    open
}

/// The keys bound in the argument list opened at `open` (line, byte of the
/// `(`), up to its `)`, except one that starts at `typing` (the word being
/// completed).
fn bound_keys(
    text: &str,
    open: (usize, usize),
    typing: (usize, usize),
) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut depth = 0usize;
    for (n, l) in text.split('\n').enumerate().skip(open.0) {
        let blanked = blank_strings(code(l));
        let from = if n == open.0 { open.1 } else { 0 };
        let b = blanked.as_bytes();
        let mut i = from;
        while i < b.len() {
            match b[i] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return out;
                    }
                }
                c if depth == 1
                    && is_ident(c as char)
                    && (i == 0 || !is_ident(b[i - 1] as char)) =>
                {
                    let start = i;
                    while i < b.len() && is_ident(b[i] as char) {
                        i += 1;
                    }
                    let rest = blanked[i..].trim_start();
                    if rest.starts_with(':') && (n, start) != typing {
                        out.insert(blanked[start..i].to_string());
                    }
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
    }
    out
}

/// The callee `head` (a line up to its `(`) opens: `defaults Type`,
/// `[extern] name = Type` or `name = template`.
fn callee(head: &str) -> Option<Callee> {
    let head = head.trim_end();
    let start = head.len()
        - head
            .chars()
            .rev()
            .take_while(|c| is_ident(*c))
            .map(char::len_utf8)
            .sum::<usize>();
    let name = &head[start..];
    if name.is_empty() {
        return None;
    }
    let rest = head[..start].trim();
    if rest == "defaults" {
        return Some(Callee::Defaults(name.to_string()));
    }
    // An extern's arguments match an object; they are not its ports.
    let lhs = rest.strip_suffix('=')?.trim();
    if lhs.is_empty() || !lhs.chars().all(is_ident) {
        return None;
    }
    Some(if name.starts_with(|c: char| c.is_ascii_uppercase()) {
        Callee::Block(name.to_string())
    } else {
        Callee::Template(name.to_string())
    })
}

/// `before` ends where a block type or template name goes: `name = `.
fn is_type_position(before: &str) -> bool {
    let t = before.trim_start();
    let t = t.strip_prefix("extern ").unwrap_or(t);
    let Some((name, rest)) = t.split_once('=') else {
        return false;
    };
    let name = name.trim();
    !name.is_empty()
        && name.chars().all(is_ident)
        && rest.trim().is_empty()
        && !rest.starts_with('=')
}

/// The words a statement begins with, and what it is for.
const KEYWORDS: &[(&str, &str)] = &[
    ("access", "Who may use something"),
    ("defaults", "What every block of a type starts with"),
    ("extern", "Something the config already has"),
    ("let", "A name for a value"),
    ("moods", "The moods of a light"),
    (
        "moved",
        "Another name for a block, which stays the same block",
    ),
    ("page", "The page this file's blocks are on"),
    ("recipients", "Who gets a notification"),
    ("removed", "Deletes a block that is gone from the source"),
    ("rule", "An automatic rule"),
    ("schedule", "The times of a schedule"),
    ("template", "Blocks to use several times"),
    ("test", "Checks what the logic does"),
    ("tiles", "The tiles of a Touch Pure Flex"),
];

const KEYWORD_DECLS: &[&str] = &[
    "extern",
    "let",
    "template",
    "schedule",
    "access",
    "recipients",
    "tiles",
    "rule",
    "moods",
];

/// The declarations in `text` (of `file`).
pub fn scan(text: &str, file: &Path) -> Vec<Decl> {
    let mut out = Vec::new();
    for (n, line) in text.split('\n').enumerate() {
        let code = code(line);
        let ws: Vec<(usize, usize)> = words(code).collect();
        let word = |i: usize| ws.get(i).map(|&(s, e)| &code[s..e]);
        let after = |i: usize| ws.get(i).map_or("", |&(_, e)| code[e..].trim_start());
        let Some(first) = word(0) else { continue };
        if code[..ws[0].0].trim() != "" {
            continue;
        }
        let decl = |i: usize, kind: &'static str, ty: Option<&str>| {
            let (s, e) = ws[i];
            Decl {
                slug: code[s..e].to_string(),
                kind,
                ty: ty.map(str::to_string),
                span: span(file, n, s, e),
            }
        };
        if let Some(kw) = KEYWORD_DECLS.iter().find(|k| **k == first)
            && ws.len() > 1
            && code[ws[0].1..ws[1].0].trim().is_empty()
        {
            let ty = (*kw == "extern" && after(1).starts_with('='))
                .then(|| word(2))
                .flatten();
            out.push(decl(1, kw, ty));
            continue;
        }
        // `name = Type(` or `name = template(`.
        let rest = after(0);
        if rest.starts_with('=')
            && !rest.starts_with("==")
            && let Some(callee) = word(1)
            && after(1).starts_with('(')
            && code[ws[0].1..ws[1].0].trim() == "="
        {
            let kind = if callee.starts_with(|c: char| c.is_ascii_uppercase()) {
                "block"
            } else {
                "instance"
            };
            out.push(decl(0, kind, Some(callee)));
        } else if rest.starts_with('=')
            && !rest.starts_with("==")
            && let Ok(m) = crate::logic::Module::parse_fragment(code.trim())
            && let [crate::logic::Item::Signal(x)] = m.items.as_slice()
        {
            // `name = <expression>` — a named signal (D81); its type is
            // the block its top operator becomes.
            out.push(decl(0, "signal", x.expr.top_block_type()));
        }
    }
    // A call of a template this file declares is an instance.
    let templates: std::collections::BTreeSet<String> = out
        .iter()
        .filter(|d| d.kind == "template")
        .map(|d| d.slug.clone())
        .collect();
    for d in &mut out {
        if d.kind == "block" && d.ty.as_deref().is_some_and(|t| templates.contains(t)) {
            d.kind = "instance";
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"# Pool
let solltemp = 27
extern wasser = VirtualIn(iname: "VI1")  # Wasser
page "Pool"
heizen = Less(
	"Wasser # kein Kommentar",
	Input1: wasser.Q,
	Input2: solltemp,
)
pumpe.On <- heizen.Q
template Licht(t: Switch) -> (Q: g.Q)
	g = Or(I1: t.Q)
end
a = Licht(t: pumpe)
x = heizen.Q == 1
"#;

    #[test]
    fn references_skip_ports_keys_and_template_locals() {
        let src = "let t = 3\nextern pumpe = Switch(title: \"P\")\n\
                   template Licht(t: Switch, n: number = 2)\n\tg = Or(I1: t.Q)\nend\n\
                   a = Licht(t: pumpe)\nb = Less(Input1: pumpe.t, Input2: t)\n";
        let path = Path::new("/nowhere/a.loxl");
        let mut ws = Workspace::default();
        ws.open(path.to_path_buf(), src.to_string());
        let lines = |line, byte| -> Vec<(usize, usize)> {
            ws.references(path, line, byte)
                .iter()
                .map(|s| (s.line, s.start))
                .collect()
        };
        // `t` the constant: not the template's parameter, not the
        // instance's argument key `t:`, not the port `pumpe.t`.
        assert_eq!(lines(0, 4), [(0, 4), (6, 34)]);
        // The parameter is the template's own: no rename.
        assert!(ws.name_at(path, 3, 12).is_none());
        assert!(ws.name_at(path, 3, 1).is_none());
        assert_eq!(lines(1, 8), [(1, 7), (5, 13), (6, 17)]);
        let edits = ws.rename(path, 0, 4, "schwelle").unwrap();
        assert!(
            edits[0].new.contains("Input2: schwelle"),
            "{}",
            edits[0].new
        );
        assert!(edits[0].new.contains("t.Q"), "{}", edits[0].new);
    }

    #[test]
    fn hover_on_a_block_shows_the_defaults_it_takes() {
        let src = "defaults Monoflop(Time: 2s, Reset: 1)\n\
                   a = Monoflop(Reset: 0)\nb = Monoflop(Time: 3s, Reset: 0)\n";
        let path = Path::new("/nowhere/a.loxl");
        let mut ws = Workspace::default();
        ws.open(path.to_path_buf(), src.to_string());
        let (md, _) = ws.hover(path, 1, 0).unwrap();
        assert!(
            md.contains("From `defaults Monoflop(…)`:\n```loxl\n\tTime: 2s,\n```"),
            "{md}"
        );
        let (md, _) = ws.hover(path, 2, 0).unwrap();
        assert!(!md.contains("From `defaults"), "{md}");

        // A template body's block takes them in every instance.
        let src = "defaults Monoflop(Time: 2s, Reset: 1)\n\
                   template T() -> (Q: m.Q)\n\
                   \tm = Monoflop(Reset: 0)\n\
                   end\n";
        ws.open(path.to_path_buf(), src.to_string());
        let (md, _) = ws.hover(path, 2, 1).unwrap();
        assert!(
            md.contains("From `defaults Monoflop(…)`:\n```loxl\n\tTime: 2s,\n```"),
            "{md}"
        );
    }

    #[test]
    fn key_completion_leaves_out_bound_keys() {
        let src = "m = Monoflop(\n\tTime: 2s,\n\t\n\tReset: 0,\n)\nn = Monoflop(Time: 1s, )\n";
        let path = Path::new("/nowhere/a.loxl");
        let mut ws = Workspace::default();
        ws.open(path.to_path_buf(), src.to_string());
        let labels = |line, byte| -> Vec<String> {
            ws.completion(path, line, byte)
                .into_iter()
                .map(|c| c.label)
                .collect()
        };
        let in_m = labels(2, 1);
        assert!(!in_m.is_empty());
        assert!(
            !in_m.iter().any(|l| l == "Time" || l == "Reset"),
            "{in_m:?}"
        );
        let in_n = labels(5, 23);
        assert!(!in_n.iter().any(|l| l == "Time"), "{in_n:?}");
        assert!(in_n.iter().any(|l| l == "Reset"), "{in_n:?}");
    }

    fn complete(src: &str) -> Vec<String> {
        let path = Path::new("/nowhere/a.loxl");
        let at = src.find('|').unwrap();
        let (line, byte) = (
            src[..at].matches('\n').count(),
            at - src[..at].rfind('\n').map_or(0, |i| i + 1),
        );
        let mut ws = Workspace::default();
        ws.open(path.to_path_buf(), src.replacen('|', "", 1));
        let all = ws.completion(path, line, byte).into_iter();
        all.map(|c| c.label).collect()
    }

    #[test]
    fn completes_by_place() {
        let has = |src: &str, label: &str| complete(src).iter().any(|l| l == label);
        assert!(has("|", "extern"));
        assert!(has("ex|", "extern"));
        assert!(!has("a = And(\n\t|\n)\n", "extern"));
        assert!(has("m = Memory(Type: \"|\")\n", "analog"));
        assert!(has("v = VirtualIn(Analog: |)\n", "off"));
        assert!(!has("v = Not(I: |)\n", "off"));
        // nothing in a comment or an ordinary text
        assert!(complete("a = Not()\n# a|").is_empty());
        assert!(complete("a = Not(\"a|\")\n").is_empty());

        let t = "template Licht(taste: any, n: number = 2) -> (Q: g.Q)\n\tg = Or(In1: |)\nend\n\
                 x = Licht()\n";
        let inside = complete(t);
        for name in ["taste", "n", "g", "x"] {
            assert!(inside.iter().any(|l| l == name), "{name}: {inside:?}");
        }
        let t = t.replace('|', "taste");
        // a block of a template is the template's own
        assert!(!has(&format!("{t}y = Not(I: |)\n"), "g"));
        assert_eq!(complete(&format!("{t}y = Licht(|)\n")), ["taste", "n"]);
    }

    #[test]
    fn declarations_are_found_lexically() {
        let d = scan(SRC, Path::new("a.loxl"));
        let got: Vec<(&str, &str, Option<&str>, usize)> = d
            .iter()
            .map(|d| (d.slug.as_str(), d.kind, d.ty.as_deref(), d.span.line))
            .collect();
        assert_eq!(
            got,
            [
                ("solltemp", "let", None, 1),
                ("wasser", "extern", Some("VirtualIn"), 2),
                ("heizen", "block", Some("Less"), 4),
                ("Licht", "template", None, 10),
                ("g", "block", Some("Or"), 11),
                ("a", "instance", Some("Licht"), 13),
                ("x", "signal", Some("Equal"), 14),
            ]
        );
        assert_eq!((d[1].span.start, d[1].span.end), (7, 13));
    }

    #[test]
    fn the_word_under_the_cursor_knows_ports_strings_and_comments() {
        let l = "\tInput1: wasser.Q, # wasser.Q";
        let at = |s: &str| word_at(l, l.find(s).unwrap());
        assert_eq!(
            at("wasser"),
            Some(Word::Name {
                name: "wasser",
                start: 9,
                end: 15
            })
        );
        assert!(matches!(
            at("Q"),
            Some(Word::Port {
                slug: "wasser",
                port: "Q",
                ..
            })
        ));
        assert_eq!(word_at(l, l.len() - 2), None);
        assert_eq!(word_at("\t\"Wasser\",", 3), None);
    }

    #[test]
    fn type_positions() {
        assert!(is_type_position("heizen = "));
        assert!(is_type_position("extern w = "));
        assert!(!is_type_position("x.On = "));
        assert!(!is_type_position("x == "));
        assert!(!is_type_position("\tInput1: "));
    }
}
