//! Editing the source files by hand: storing the text in the draft, and what
//! the editor wants to know about the language.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{post, put};
use loxone_config::logic::{Item, Module, valid_slug};
use loxone_config::lsp::analysis::{self, Cache, Diagnostic, Severity, Span, Unit};
use loxone_config::lsp::text::{self, Encoding};
use loxone_config::{Lockfile, LoxoneDoc, diff};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::outside;
use super::source::{is_program, module_dir};
use super::workspace::{self, Changed, Compiled, Draft, Workspace};
use super::{Api, App, Failure, S, blocking, refused, set_draft};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/files", post(files))
        .route("/edit", put(write).delete(discard))
        .route("/language/{question}", post(language))
}

// ── The files ─────────────────────────────────────────────────────────────────

/// Counts the drafts, so that a page can tell an old answer from a new one.
/// It begins with the time: lox may have started again since.
static REVISION: LazyLock<AtomicU64> =
    LazyLock::new(|| AtomicU64::new(chrono::Utc::now().timestamp_millis() as u64));

pub fn revision() -> u64 {
    REVISION.load(Ordering::SeqCst)
}

pub fn next_revision() {
    REVISION.fetch_add(1, Ordering::SeqCst);
}

/// The right to change the draft. Somebody else may be changing it, which
/// takes a moment, or saving it, which takes longer.
async fn turn(app: &App) -> std::result::Result<tokio::sync::OwnedMutexGuard<()>, Failure> {
    let wait = tokio::time::timeout(Duration::from_secs(5), app.busy.clone().lock_owned());
    wait.await.map_err(|_| {
        Failure(
            StatusCode::CONFLICT,
            anyhow!("lox is busy saving. Try again in a moment."),
        )
    })
}

#[derive(Deserialize)]
struct FilesBody {
    /// The files that the page has, by name
    #[serde(default)]
    have: HashMap<String, String>,
}

#[derive(Serialize)]
struct FileView {
    name: String,
    /// Changes with the rest
    tag: String,
    /// `None`: the page has it
    text: Option<String>,
    /// What an unsaved edit began from
    before: Option<String>,
}

/// The source files. Those that the page has come without their text.
async fn files(State(app): S, Json(body): Json<FilesBody>) -> Api {
    // before the files: they may be newer, but not older
    let revision = revision();
    let draft = app.draft.lock().unwrap().clone();
    let (project, files) = super::files(&app).await?;
    let files: Vec<FileView> = files
        .into_iter()
        .map(|f| {
            let edit = draft.files.get(&f.name).filter(|e| e.after == f.text);
            let before = edit.map(|e| e.before.clone());
            let hash = Sha256::digest(json!([f.text, before]).to_string());
            let tag = hex::encode(&hash[..8]);
            let known = body.have.get(&f.name) == Some(&tag);
            FileView {
                name: f.name,
                text: (!known).then_some(f.text),
                before: before.filter(|_| !known),
                tag,
            }
        })
        .collect();
    Ok(Json(
        json!({"project": project, "revision": revision, "files": files}),
    ))
}

#[derive(Deserialize)]
struct WriteBody {
    file: String,
    /// The text that the edit began from
    before: String,
    after: String,
}

/// Put an edit into the draft. Answers with the file's text when somebody
/// else changed it.
async fn write(State(app): S, Json(body): Json<WriteBody>) -> Response {
    match try_write(&app, body).await {
        Ok(v) => v.into_response(),
        Err(Failure(status, e)) => match e.downcast::<Changed>() {
            Ok(c) => {
                let body = json!({"error": c.to_string(), "now": c.now});
                (StatusCode::PRECONDITION_FAILED, Json(body)).into_response()
            }
            Err(e) => Failure(status, e).into_response(),
        },
    }
}

async fn try_write(app: &App, body: WriteBody) -> Api {
    let project = app.project().map_err(refused)?;
    let _busy = turn(app).await?;
    let before = app.draft.lock().unwrap().clone();
    let draft = before.clone();
    let new = blocking(move || {
        workspace::write_file(&project, &draft, &body.file, &body.before, &body.after)
    })
    .await?;
    if new != before {
        set_draft(app, new)?;
    }
    Ok(Json(json!({"revision": revision()})))
}

#[derive(Deserialize)]
struct DiscardBody {
    file: String,
    /// The draft of it that somebody looked at
    now: String,
}

/// Take the edits of one file out of the draft.
async fn discard(State(app): S, Json(body): Json<DiscardBody>) -> Response {
    let draft = app.draft.lock().unwrap().clone();
    let before = match draft.files.get(&body.file) {
        Some(e) => e.before.clone(),
        None => {
            let e = anyhow!("{} has no unsaved changes.", body.file);
            return refused(e).into_response();
        }
    };
    let body = WriteBody {
        file: body.file,
        before: body.now,
        after: before,
    };
    write(State(app), Json(body)).await
}

// ── The language ──────────────────────────────────────────────────────────────

/// What takes long to find, for the next question.
static CACHE: LazyLock<Cache> = LazyLock::new(Cache::default);

const COLUMNS: Encoding = Encoding::Utf16;

/// The project, open for questions about the language.
struct Desk {
    ws: Workspace,
    language: analysis::Workspace,
    dir: PathBuf,
}

/// A place in a file. Lines count from 1, columns from 0 as in JavaScript.
#[derive(Debug, Serialize, PartialEq)]
struct Place {
    file: String,
    line: usize,
    from: u32,
    to: u32,
}

#[derive(Serialize)]
struct Problem {
    #[serde(flatten)]
    place: Place,
    error: bool,
    message: String,
    /// What to write there instead
    fix: Option<String>,
}

impl Desk {
    /// `now` is a file's name and its text in the editor.
    fn open(project_file: &Path, draft: &Draft, now: Option<(&str, &str)>) -> Result<Desk> {
        let mut ws = Workspace::open(project_file, draft)?;
        let mut open: Vec<String> = draft.files.keys().cloned().collect();
        if let Some((name, text)) = now {
            *ws.files
                .get_mut(name)
                .with_context(|| format!("The project has no file {name}."))? = text.into();
            open.push(name.into());
        }
        let mut language = analysis::Workspace::new(CACHE.clone());
        for name in open {
            language.open(ws.path(&name), ws.files[&name].clone());
        }
        Ok(Desk {
            dir: module_dir(&ws.project),
            ws,
            language,
        })
    }

    /// All the files.
    fn unit(&self) -> Result<Unit> {
        let first = self.ws.files.keys().find(|n| !is_program(n));
        let first = first.context("The project has no files.")?;
        Ok(self.language.unit(&self.ws.path(first)))
    }

    fn place(&self, s: &Span) -> Place {
        let text = self.language.text(&s.file).unwrap_or_default();
        let line = text::line(&text, s.line);
        Place {
            file: s
                .file
                .strip_prefix(&self.dir)
                .unwrap_or(&s.file)
                .to_string_lossy()
                .replace('\\', "/"),
            line: s.line + 1,
            from: COLUMNS.column(line, s.start),
            to: COLUMNS.column(line, s.end),
        }
    }

    /// What is wrong with the source. `deep` compiles it.
    fn problems(&self, deep: bool) -> Result<Vec<Problem>> {
        let unit = self.unit()?;
        let compiler = |_: &LoxoneDoc, _: &Module, _: &Lockfile| match self.ws.compile() {
            Ok(c) => Ok(c.doc.clone()),
            Err(e) => Err(e
                .downcast::<loxone_config::Error>()
                .unwrap_or_else(|e| loxone_config::Error::Compile(format!("{e:#}")))),
        };
        let found = self
            .language
            .diagnostics_with(&unit, deep.then_some(&compiler as analysis::Compiler));
        Ok(found
            .into_iter()
            .flat_map(|(file, list)| list.into_iter().map(move |d| (file.clone(), d)))
            .map(|(file, d)| self.problem(file, d))
            .collect())
    }

    fn problem(&self, file: PathBuf, d: Diagnostic) -> Problem {
        let text = self.language.text(&file).unwrap_or_default();
        let marked = text::line(&text, d.line).get(d.start..d.end);
        let fix = match analysis::replacement(&d.message) {
            Some((new, old)) if marked == Some(old) => Some(new),
            _ => analysis::suggestion(&d.message).filter(|_| marked.is_some_and(analysis::is_name)),
        };
        Problem {
            fix: fix.map(str::to_string),
            place: self.place(&Span {
                file,
                line: d.line,
                start: d.start,
                end: d.end,
            }),
            error: d.severity == Severity::Error,
            message: d.message,
        }
    }

    /// The draft with another name for what is at a place. The program stays
    /// the same.
    fn rename(mut self, path: &Path, line: usize, byte: usize, new: &str) -> Result<Draft> {
        valid_slug(new)?;
        let (old, _) = self
            .language
            .name_at(path, line, byte)
            .context("This has no name that can be changed.")?;
        let unit = self.unit()?;
        let decls = self.language.decls(&unit);
        if decls.iter().any(|d| d.slug == new) {
            bail!("{new} exists already.");
        }
        let decl = decls
            .iter()
            .find(|d| d.slug == old)
            .context("Cannot find where the name comes from.")?;
        let before = self.ws.compile().context("Fix the mistakes first")?;

        let mut by_file: BTreeMap<PathBuf, Vec<Span>> = BTreeMap::new();
        for s in self.language.references(path, line, byte) {
            by_file.entry(s.file.clone()).or_default().push(s);
        }
        for (file, mut spans) in by_file {
            let place = self.place(&spans[0]);
            let text = self.language.text(&file).unwrap_or_default();
            let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
            spans.sort_by_key(|s| std::cmp::Reverse((s.line, s.start)));
            for s in spans {
                lines[s.line].replace_range(s.start..s.end, new);
            }
            self.ws.files.insert(place.file, lines.join("\n"));
        }
        // the Miniserver's blocks stay the same ones
        let lock = match self.ws.project.lock.exists() {
            true => Lockfile::load(&self.ws.project.lock)?,
            false => Lockfile::new(),
        };
        let moved: Vec<String> = match decl.kind {
            "instance" => self
                .template(decl.ty.as_deref().unwrap_or_default())?
                .into_iter()
                .filter(|b| lock.objects.contains_key(&format!("{old}_{b}")))
                .map(|b| format!("moved {old}.{b} -> {new}.{b}\n"))
                .collect(),
            _ if lock.objects.contains_key(&old) => vec![format!("moved {old} -> {new}\n")],
            _ => Vec::new(),
        };
        if !moved.is_empty() {
            let home = self.place(&decl.span).file;
            let text = self.ws.files.get_mut(&home).context("no such file")?;
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&moved.concat());
        }
        let after = self.ws.compile().context("lox cannot rename this here")?;
        let d = diff::diff(&before.doc, &after.doc);
        // what the draft adds gets new ids with every compile
        let base = before.base.index().by_uuid;
        let same = d.added.len() == d.removed.len()
            && d.removed.iter().all(|o| !base.contains_key(&o.uuid))
            && d.param_changes.is_empty();
        if !same {
            bail!("Another name would change the program.");
        }
        Ok(self.ws.draft())
    }

    /// The blocks in a template.
    fn template(&self, name: &str) -> Result<Vec<String>> {
        let fragments = self.ws.fragments()?;
        let t = fragments
            .into_iter()
            .flat_map(|(_, m)| m.items)
            .find_map(|i| match i {
                Item::Template(t) if t.name == name => Some(t),
                _ => None,
            });
        Ok(t.into_iter()
            .flat_map(|t| t.body)
            .filter_map(|i| match i {
                Item::Block(b) => Some(b.slug),
                Item::Signal(s) => Some(s.slug),
                _ => None,
            })
            .collect())
    }
}

/// What a draft changes about doors, alarms, heating and the like.
pub fn delicate(c: &Compiled) -> Result<Vec<String>> {
    let lines = crate::logic::diff_lines(&c.base.to_bytes(), &c.doc.to_bytes())?;
    Ok(lines
        .iter()
        .map(|l| outside::plain(l))
        .filter(|l| outside::careful(l))
        .collect())
}

/// Why a draft does not compile, without how lox found out.
pub fn plain_error(e: &anyhow::Error) -> String {
    let text = format!("{e:#}");
    let text = text
        .strip_prefix("Compiling the module failed: ")
        .unwrap_or(&text);
    text.strip_prefix("compile error: ")
        .unwrap_or(text)
        .to_string()
}

/// Where in the source an error of [`Workspace::compile`] is.
pub fn mistake(project_file: &Path, draft: &Draft, message: &str) -> Option<Value> {
    let desk = Desk::open(project_file, draft, None).ok()?;
    for (name, text) in desk.ws.files.iter().filter(|f| !is_program(f.0)) {
        let Err(e) = Module::parse_fragment(text) else {
            continue;
        };
        if let Some(loxone_config::Error::Parse { line, .. }) = e.into_list().first() {
            return Some(json!({"file": name, "line": line}));
        }
    }
    let span = desk.language.place_of(&desk.unit().ok()?, message)?;
    let place = desk.place(&span);
    Some(json!({"file": place.file, "line": place.line}))
}

#[derive(Deserialize)]
struct Question {
    /// `None`: the whole project
    file: Option<String>,
    /// The file in the editor; what is drafted if it is missing
    text: Option<String>,
    /// From 1
    #[serde(default)]
    line: usize,
    /// From 0, as in JavaScript
    #[serde(default)]
    column: u32,
    /// The new name
    #[serde(default)]
    name: String,
}

async fn language(
    State(app): S,
    UrlPath(question): UrlPath<String>,
    Json(q): Json<Question>,
) -> Api {
    let project = app.project().map_err(refused)?;
    if question == "rename" {
        let _busy = turn(&app).await?;
        let draft = app.draft.lock().unwrap().clone();
        let new = blocking(move || {
            let (desk, path, line, byte) = at(&project, &draft, &q)?;
            desk.rename(&path, line, byte, &q.name)
        })
        .await?;
        set_draft(&app, new)?;
        return Ok(Json(json!({"revision": revision()})));
    }
    let draft = app.draft.lock().unwrap().clone();
    let revision = revision();
    let answer = blocking(move || {
        if let "check" | "lint" = question.as_str() {
            let now = q.file.as_deref().zip(q.text.as_deref());
            let problems = Desk::open(&project, &draft, now)?.problems(question == "lint")?;
            return Ok(json!({"problems": problems, "revision": revision}));
        }
        let (desk, path, line, byte) = at(&project, &draft, &q)?;
        let l = &desk.language;
        Ok(match question.as_str() {
            "complete" => {
                let text = l.text(&path).unwrap_or_default();
                let here = text::line(&text, line);
                let start = analysis::Workspace::completion_start(here, byte);
                let typed = here.get(start..byte).unwrap_or_default().to_lowercase();
                let items: Vec<Value> = l
                    .completion(&path, line, byte)
                    .into_iter()
                    .filter(|c| within(&typed, &c.label.to_lowercase()))
                    .map(|c| json!({"label": c.label, "kind": c.kind, "detail": c.detail}))
                    .collect();
                json!({"from": COLUMNS.column(here, start), "items": items})
            }
            "hover" => match l.hover(&path, line, byte) {
                Some((text, span)) => json!({"text": text, "place": desk.place(&span)}),
                None => Value::Null,
            },
            "definition" => json!(l.definition(&path, line, byte).map(|s| desk.place(&s))),
            "references" => {
                let all = l.references(&path, line, byte);
                let name = l.name_at(&path, line, byte).map(|(name, _)| name);
                let places: Vec<Place> = all.iter().map(|s| desk.place(s)).collect();
                json!({"name": name, "places": places})
            }
            "format" => {
                let text =
                    analysis::format(l, &path).context("The file has a mistake. Fix it first.")?;
                json!({"text": text})
            }
            _ => bail!("not a question"),
        })
    })
    .await?;
    Ok(Json(answer))
}

/// Whether the letters of `typed` are in `label`, in this order.
fn within(typed: &str, label: &str) -> bool {
    let mut letters = label.chars();
    typed.chars().all(|t| letters.any(|l| l == t))
}

/// The file and place that a question is about.
fn at(project: &Path, draft: &Draft, q: &Question) -> Result<(Desk, PathBuf, usize, usize)> {
    let file = q.file.as_deref().unwrap_or_default();
    let desk = Desk::open(project, draft, q.text.as_deref().map(|t| (file, t)))?;
    if !desk.ws.files.contains_key(file) || is_program(file) {
        bail!("{file} is not Lox Logic.");
    }
    let path = desk.ws.path(file);
    let text = desk.language.text(&path).unwrap_or_default();
    let line = q.line.saturating_sub(1);
    let byte = COLUMNS.byte(text::line(&text, line), q.column);
    Ok((desk, path, line, byte))
}
