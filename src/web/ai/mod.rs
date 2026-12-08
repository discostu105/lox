//! The assistant: the user says what they wish for, a language model changes
//! the draft. It never saves; the user reviews and saves. It can also switch
//! harmless things at once.
//!
//! A run works on a copy of the draft. Only when it ends well and the result
//! compiles does the copy become the draft.

pub mod llm;
mod redact;
mod speech;
mod store;
mod switch;
mod tools;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post};
use axum::{Router, middleware};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::trace::Span;
use super::workspace::{Draft, Edit, Workspace};
use super::{Api, App, Failure, S, blocking, idle, refused, require_login, set_draft, upstream};
use llm::{Client, Trouble};
use store::{Change, Chat, Message, Part, Role, Status};
use tools::Turn;

/// What a run may take at most.
#[derive(Clone, Copy)]
pub struct Limits {
    /// Questions to the model
    pub asks: usize,
    pub tokens: u64,
    pub time: Duration,
    /// Before asking again after a passing problem
    pub pause: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            asks: 40,
            tokens: 1_000_000,
            time: Duration::from_secs(8 * 60),
            pause: Duration::from_secs(3),
        }
    }
}

/// Asked again this often after a passing problem.
const RETRIES: u32 = 2;
/// How often the model may try to fix what does not compile at the end.
const FIXES: usize = 2;
const MAX_MESSAGE: usize = 4000;
/// How much of the conversation the model gets to see.
const MAX_HISTORY: usize = 24;
/// Between two updates of the pages while text comes in.
const PACE: Duration = Duration::from_millis(120);

pub struct Assistant {
    client: Client,
    /// Understands speech
    speech: Option<Client>,
    limits: Limits,
    dir: PathBuf,
    chats: Mutex<BTreeMap<String, Chat>>,
    /// One at a time
    run: Mutex<Option<Run>>,
}

struct Run {
    chat: String,
    stop: Option<oneshot::Sender<()>>,
}

impl Assistant {
    pub fn new(settings: llm::Settings, dir: PathBuf, limits: Limits) -> Result<Assistant> {
        Ok(Assistant {
            speech: (settings.speech.clone())
                .map(|model| {
                    Client::new(llm::Settings {
                        model,
                        ..settings.clone()
                    })
                })
                .transpose()?,
            client: Client::new(settings)?,
            limits,
            chats: Mutex::new(store::load(&dir)),
            dir,
            run: Mutex::new(None),
        })
    }

    /// Change the last message of a conversation.
    fn update(&self, app: &App, chat: &str, f: impl FnOnce(&mut Message)) {
        let mut chats = self.chats.lock().unwrap();
        let Some(m) = chats.get_mut(chat).and_then(|c| c.messages.last_mut()) else {
            return;
        };
        f(m);
        let m = m.clone();
        let n = chats[chat].messages.len() - 1;
        drop(chats);
        self.show(app, chat, n, &m);
    }

    fn show(&self, app: &App, chat: &str, n: usize, m: &Message) {
        let draft = app.draft.lock().unwrap().clone();
        app.hub.send(
            "ai",
            &json!({"chat": chat, "n": n, "message": view(m, &draft)}),
        );
    }

    fn save(&self, chat: &str) {
        let Some(c) = self.chats.lock().unwrap().get(chat).cloned() else {
            return;
        };
        if let Err(e) = store::save(&self.dir, &c) {
            eprintln!("loxli web: {e:#}");
        }
    }
}

/// A message for the pages.
fn view(m: &Message, draft: &Draft) -> Value {
    let mut v = json!(m);
    if let Some(c) = &m.change {
        v["change"] = json!({
            "changes": c.changes,
            "careful": c.careful,
            "undone": c.undone,
            // not once it is saved or discarded
            "can_undo": !c.undone && c.files.keys().all(|f| draft.files.contains_key(f)),
        });
    }
    v
}

// ── API ───────────────────────────────────────────────────────────────────────

pub fn routes(app: &Arc<App>) -> Router<Arc<App>> {
    Router::new()
        .route("/ai", get(list))
        .route("/ai/chats", post(say))
        .route("/ai/chats/{id}", get(chat).delete(forget))
        .route("/ai/chats/{id}/undo/{n}", post(undo))
        .route("/ai/stop", post(stop))
        .route("/ai/speech", post(speech::write))
        .layer(middleware::from_fn_with_state(app.clone(), require_login))
}

fn assistant(app: &App) -> Result<&Assistant, Failure> {
    app.ai
        .as_ref()
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, anyhow!("There is no assistant.")))
}

async fn list(State(app): S) -> Json<Value> {
    let Some(ai) = &app.ai else {
        return Json(json!({"on": false}));
    };
    let mut chats: Vec<Value> = ai
        .chats
        .lock()
        .unwrap()
        .values()
        .map(|c| json!({"id": c.id, "title": c.title(), "updated": c.updated}))
        .collect();
    chats.sort_by_key(|c| std::cmp::Reverse(c["updated"].as_i64()));
    let running = ai.run.lock().unwrap().as_ref().map(|r| r.chat.clone());
    let speech = ai.speech.is_some();
    Json(json!({"on": true, "speech": speech, "running": running, "chats": chats}))
}

async fn chat(State(app): S, Path(id): Path<String>) -> Api {
    let ai = assistant(&app)?;
    let draft = app.draft.lock().unwrap().clone();
    let chats = ai.chats.lock().unwrap();
    let c = chats.get(&id).ok_or_else(gone)?;
    let messages: Vec<Value> = c.messages.iter().map(|m| view(m, &draft)).collect();
    Ok(Json(json!({"id": c.id, "messages": messages})))
}

fn gone() -> Failure {
    Failure(
        StatusCode::NOT_FOUND,
        anyhow!("This conversation is gone. loxli keeps them for 30 days."),
    )
}

fn working() -> Failure {
    Failure(
        StatusCode::CONFLICT,
        anyhow!("The assistant is still working on something."),
    )
}

async fn forget(State(app): S, Path(id): Path<String>) -> Api {
    let ai = assistant(&app)?;
    let run = ai.run.lock().unwrap();
    if run.as_ref().is_some_and(|r| r.chat == id) {
        return Err(working());
    }
    if ai.chats.lock().unwrap().remove(&id).is_some() {
        store::remove(&ai.dir, &id);
    }
    Ok(Json(json!({"ok": true})))
}

/// What the user looks at.
pub struct Seen {
    pub page: Option<String>,
    /// A block
    pub about: Option<String>,
}

#[derive(Deserialize)]
struct Say {
    /// `None` starts a conversation
    chat: Option<String>,
    text: String,
    /// The page the user is on
    page: Option<String>,
    /// The block they look at there
    about: Option<String>,
}

async fn say(State(app): S, Json(body): Json<Say>) -> Api {
    let ai = assistant(&app)?;
    let text = body.text.trim().to_string();
    if text.is_empty() || text.chars().count() > MAX_MESSAGE {
        return Err(refused(anyhow!(
            "Say it in one to {MAX_MESSAGE} characters."
        )));
    }
    let mut run = ai.run.lock().unwrap();
    if run.is_some() {
        return Err(working());
    }
    let id = {
        let mut chats = ai.chats.lock().unwrap();
        store::prune(&ai.dir, &mut chats);
        let id = match body.chat {
            Some(id) if chats.contains_key(&id) => id,
            Some(_) => return Err(gone()),
            None => uuid::Uuid::new_v4().simple().to_string(),
        };
        let c = chats.entry(id.clone()).or_insert_with(|| Chat {
            id: id.clone(),
            updated: 0,
            messages: Vec::new(),
        });
        c.updated = store::now();
        c.messages.push(Message::new(Role::User, Some(&text)));
        c.messages.push(Message::new(Role::Assistant, None));
        id
    };
    let (stop, stopped) = oneshot::channel();
    *run = Some(Run {
        chat: id.clone(),
        stop: Some(stop),
    });
    drop(run);
    ai.save(&id);
    // it goes on when the page closes
    let seen = Seen {
        page: body.page,
        about: body.about,
    };
    tokio::spawn(work(app.clone(), id.clone(), seen, stopped));
    app.hub.send("ai", &json!({"chat": id}));
    Ok(Json(json!({"chat": id})))
}

async fn stop(State(app): S) -> Api {
    let ai = assistant(&app)?;
    if let Some(s) = ai.run.lock().unwrap().as_mut().and_then(|r| r.stop.take()) {
        let _ = s.send(());
    }
    Ok(Json(json!({"ok": true})))
}

/// Take back what a message changed, and nothing else.
async fn undo(State(app): S, Path((id, n)): Path<(String, usize)>) -> Api {
    let ai = assistant(&app)?;
    let change = {
        let chats = ai.chats.lock().unwrap();
        let m = chats.get(&id).and_then(|c| c.messages.get(n));
        m.and_then(|m| m.change.clone())
            .filter(|c| !c.undone)
            .ok_or_else(|| refused(anyhow!("There is nothing to undo.")))?
    };
    let project = app.project().map_err(refused)?;
    let _busy = idle(&app)?;
    let draft = app.draft.lock().unwrap().clone();
    let new = blocking(move || {
        let mut ws = Workspace::open(&project, &draft)?;
        for (name, e) in &change.files {
            let now = draft
                .files
                .get(name)
                .context("This is saved already, or discarded. Undo a save on Changes.")?;
            let back = Edit {
                before: e.after.clone(),
                after: e.before.clone(),
            };
            let text = if now.after == e.after {
                e.before.clone()
            } else {
                upstream::merge(&back, &now.after, None)?
                    .context("The same lines changed again since. Undo that first.")?
            };
            ws.files.insert(name.clone(), text);
        }
        let new = ws.draft();
        if !new.files.is_empty() {
            ws.compile().context("The rest does not work without it")?;
        }
        Ok(new)
    })
    .await?;
    set_draft(&app, new)?;
    let m = {
        let mut chats = ai.chats.lock().unwrap();
        let m = chats.get_mut(&id).and_then(|c| c.messages.get_mut(n));
        m.map(|m| {
            if let Some(c) = &mut m.change {
                c.undone = true;
            }
            m.clone()
        })
    };
    // a hint that the answer was wrong
    let span = app.trace.start("agent.undo", "CHAIN");
    span.set("session.id", id.clone());
    span.ok();
    if let Some(m) = m {
        ai.save(&id);
        ai.show(&app, &id, n, &m);
    }
    Ok(Json(json!({"ok": true})))
}

// ── A run ─────────────────────────────────────────────────────────────────────

/// Frees the assistant for the next message, whatever happens.
struct Release(Arc<App>);

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(ai) = &self.0.ai {
            *ai.run.lock().unwrap() = None;
        }
    }
}

async fn work(app: Arc<App>, chat: String, seen: Seen, mut stopped: oneshot::Receiver<()>) {
    let _release = Release(app.clone());
    let Some(ai) = &app.ai else { return };
    let span = app.trace.start("agent.turn", "AGENT");
    span.set("session.id", chat.clone());
    let tally = Arc::new(Tally::default());
    let mut thinking = tokio::spawn(think(
        app.clone(),
        chat.clone(),
        seen,
        span.clone(),
        tally.clone(),
    ));
    let end = tokio::select! {
        r = &mut thinking => match r {
            Ok(r) => r,
            Err(_) => Err((Status::Failed, "Something went wrong inside loxli.".to_string())),
        },
        Ok(()) = &mut stopped => Err((Status::Stopped, "Stopped.".to_string())),
        _ = tokio::time::sleep(ai.limits.time) =>
            Err((Status::Failed, "It took too long.".to_string())),
    };
    thinking.abort();
    let end = end.and_then(|done| match done {
        None => Ok(None),
        Some(Done { turn, change }) => match set_draft(&app, turn.draft.clone()) {
            Ok(()) => Ok(Some(change)),
            Err(e) => Err((Status::Failed, format!("{e:#}."))),
        },
    });
    match &end {
        Ok(change) => {
            span.ok();
            let files = change.as_ref().map_or(0, |c| c.files.len());
            span.count("files_changed", files as u64);
        }
        // not a problem
        Err((Status::Stopped, _)) => span.set("stopped", true),
        Err((_, why)) => {
            eprintln!("loxli web: the assistant failed: {why}");
            span.failed("assistant failed", why);
        }
    }
    ai.update(&app, &chat, |m| match end {
        Ok(change) => {
            m.status = Status::Done;
            m.change = change;
        }
        Err((status, why)) => {
            m.status = status;
            m.note = Some(if tally.switched.load(Ordering::Relaxed) {
                format!("{why} What was switched stays as it is, nothing else was changed.")
            } else {
                format!("{why} Nothing was changed.")
            });
        }
    });
    let last = (ai.chats.lock().unwrap().get(&chat))
        .and_then(|c| Some(c.messages.last()?.text()))
        .unwrap_or_default();
    span.output(&last);
    span.count("llm_calls", tally.asks.load(Ordering::Relaxed));
    span.count("tool_calls", tally.calls.load(Ordering::Relaxed));
    span.end();
    ai.save(&chat);
}

/// A run that ended well, and changed something.
struct Done {
    /// It holds the lock on the draft
    turn: Turn,
    change: Change,
}

type End = Result<Option<Done>, (Status, String)>;

fn failed(why: impl Into<String>) -> (Status, String) {
    (Status::Failed, why.into())
}

/// For the trace, however a run ends.
#[derive(Default)]
struct Tally {
    asks: AtomicU64,
    calls: AtomicU64,
    /// Something in the house was switched
    switched: Arc<AtomicBool>,
}

async fn think(app: Arc<App>, chat: String, seen: Seen, span: Span, tally: Arc<Tally>) -> End {
    let Some(ai) = &app.ai else { return Ok(None) };
    let rt = tokio::runtime::Handle::current();
    let a = app.clone();
    let mut turn = off(move || Turn::new(a, rt)).await?;
    let caches = ai.client.caches();
    let (t, sys) = off(move || {
        let sys = system(caches, &turn, &seen);
        Ok((turn, sys))
    })
    .await?;
    turn = t;
    turn.switched = tally.switched.clone();
    let mut messages = vec![sys];
    messages.extend(history(ai, &chat));
    let tools = tools::schema();
    let (mut tokens, mut fixes) = (0, 0);
    for n in 0..ai.limits.asks {
        for m in &mut messages {
            if let Some(t) = m["content"].as_str() {
                m["content"] = turn.redact.values(t).into();
            }
        }
        if n == 0 {
            let asked = messages.last().and_then(|m| m["content"].as_str());
            span.input(asked.unwrap_or_default());
        }
        tally.asks.fetch_add(1, Ordering::Relaxed);
        let reply = ask(&app, ai, &chat, &messages, &tools, &span).await?;
        ai.save(&chat);
        tokens += reply.tokens;
        if reply.calls.is_empty() {
            if reply.text.trim().is_empty() {
                return Err(failed("The AI service sent an empty answer."));
            }
            if !turn.changed() {
                return Ok(None);
            }
            let (t, done) = off(move || {
                let done = finish(&turn);
                Ok((turn, done))
            })
            .await?;
            turn = t;
            match done {
                Ok(change) => return Ok(Some(Done { turn, change })),
                Err(_) if fixes == FIXES => {
                    return Err(failed("The assistant could not make it work."));
                }
                Err(e) => {
                    fixes += 1;
                    span.event("The change does not compile");
                    messages.push(json!({"role": "assistant", "content": reply.text}));
                    messages.push(json!({"role": "user", "content": format!(
                        "(From loxli, not the user:) Your changes do not compile. Fix them, or take them back with `start_over`:\n{}",
                        turn.safe(&format!("{e:#}"))
                    )}));
                }
            }
        } else {
            let calls: Vec<Value> = reply
                .calls
                .iter()
                .map(|c| {
                    // some services choke on arguments that are no JSON
                    let args = match serde_json::from_str::<Value>(&c.args) {
                        Ok(Value::Object(_)) => c.args.as_str(),
                        _ => "{}",
                    };
                    json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": args}})
                })
                .collect();
            messages.push(json!({
                "role": "assistant",
                "content": if reply.text.is_empty() { Value::Null } else { reply.text.into() },
                "tool_calls": calls,
            }));
            for call in reply.calls {
                tally.calls.fetch_add(1, Ordering::Relaxed);
                let s = span.child("tool.call", "TOOL");
                // a model may make up a name
                if tools::known(&call.name) {
                    s.set("tool.name", call.name.clone());
                }
                s.set("session.id", chat.clone());
                s.input(&call.args);
                let id = call.id.clone();
                let (t, result) = off(move || {
                    let result = tools::run(&mut turn, &call.name, &call.args);
                    Ok((turn, result))
                })
                .await?;
                turn = t;
                let text = match result {
                    Ok(a) => {
                        ai.update(&app, &chat, |m| step(&mut m.parts, a.step));
                        s.ok();
                        a.text
                    }
                    Err(e) => {
                        let e = turn.safe(&format!("{e:#}"));
                        s.failed("tool failed", &e);
                        format!("Error: {e}")
                    }
                };
                s.output(&turn.redact.values(&text));
                s.end();
                messages.push(json!({"role": "tool", "tool_call_id": id, "content": text}));
            }
        }
        if tokens > ai.limits.tokens {
            return Err(failed("This got too expensive, so the assistant gave up."));
        }
    }
    Err(failed("This got too long, so the assistant gave up."))
}

/// Add a step, unless it says the same as the last.
fn step(parts: &mut Vec<Part>, text: String) {
    let new = Part::Step { text };
    if parts.last() != Some(&new) {
        parts.push(new);
    }
}

/// Off the async workers.
async fn off<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T, (Status, String)> {
    match tokio::task::spawn_blocking(f).await {
        Ok(r) => r.map_err(|e| failed(format!("{e:#}"))),
        Err(_) => Err(failed("Something went wrong inside loxli.")),
    }
}

/// What a turn changed, if it works.
fn finish(turn: &Turn) -> Result<Change> {
    let changes = turn.changes()?;
    let (before, after) = turn.compile()?;
    let text = |d: &Draft, f: &str| d.files.get(f).map(|e| e.after.clone());
    let mut files = BTreeMap::new();
    let names = turn.before.files.keys().chain(turn.draft.files.keys());
    for name in names {
        // a file that only one of the drafts has is on disk as the other saw it
        let disk = turn.before.files.get(name).or(turn.draft.files.get(name));
        let disk = disk.map(|e| e.before.clone()).unwrap_or_default();
        let (a, b) = (text(&turn.before, name), text(&turn.draft, name));
        if a != b {
            let edit = Edit {
                before: a.unwrap_or_else(|| disk.clone()),
                after: b.unwrap_or(disk),
            };
            files.insert(name.clone(), edit);
        }
    }
    if files.is_empty() {
        bail!("Nothing changed.");
    }
    Ok(Change {
        words: tools::words(&changes),
        changes: json!(changes),
        careful: tools::careful(&before, &after)?,
        files,
        undone: false,
    })
}

/// Ask the model, again if something passing went wrong. The text goes to the
/// pages as it comes in.
async fn ask(
    app: &App,
    ai: &Assistant,
    chat: &str,
    messages: &[Value],
    tools: &Value,
    turn: &Span,
) -> Result<llm::Reply, (Status, String)> {
    let start = ai
        .chats
        .lock()
        .unwrap()
        .get(chat)
        .map_or(0, |c| c.messages.last().map_or(0, |m| m.parts.len()));
    let mut tries = 0;
    loop {
        let mut shown = Instant::now() - PACE;
        let mut text = String::new();
        let put = |text: &str| {
            let text = text.to_string();
            ai.update(app, chat, |m| {
                m.parts.truncate(start);
                if !text.trim().is_empty() {
                    m.parts.push(Part::Text { text });
                }
            });
        };
        let span = turn.child("llm.chat", "LLM");
        span.set("session.id", chat.to_string());
        span.messages(messages, tools);
        let reply = ai
            .client
            .ask(messages, tools, &span, |t| {
                text.push_str(t);
                if shown.elapsed() >= PACE {
                    shown = Instant::now();
                    put(&text);
                }
            })
            .await;
        if let Ok(r) = &reply {
            let calls: Vec<Value> = (r.calls.iter())
                .map(|c| json!({"id": c.id, "function": {"name": c.name, "arguments": c.args}}))
                .collect();
            let m = json!({"role": "assistant", "content": r.text, "tool_calls": calls});
            span.message("llm.output_messages.0.message", &m);
            span.output(&r.text);
        }
        span.end();
        match reply {
            Ok(r) => {
                if r.cut && r.calls.is_empty() {
                    text.push_str(" …");
                }
                put(&text);
                return Ok(r);
            }
            Err(Trouble { passing: true, .. }) if tries < RETRIES => {
                tries += 1;
                put("");
                tokio::time::sleep(ai.limits.pause * tries).await;
            }
            Err(t) => return Err(failed(t.text)),
        }
    }
}

// ── What the model is told ────────────────────────────────────────────────────

const PROMPT: &str = include_str!("prompt.md");

fn system(caches: bool, turn: &Turn, seen: &Seen) -> Value {
    let fixed = format!("{PROMPT}\n{}", tools::language());
    let mut now = format!(
        "# Now\n\nIt is {}.\n{}",
        chrono::Local::now().format("%A %Y-%m-%d %H:%M"),
        turn.overview(),
    );
    if let Some(p) = turn.seen(seen) {
        now.push_str(&turn.safe(&format!(
            "The user is looking at {p}. That is what \"this\" or \"here\" means.\n"
        )));
    }
    if caches {
        json!({"role": "system", "content": [
            {"type": "text", "text": fixed, "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": now},
        ]})
    } else {
        json!({"role": "system", "content": format!("{fixed}\n{now}")})
    }
}

/// The conversation so far, without the steps in between.
fn history(ai: &Assistant, chat: &str) -> Vec<Value> {
    let chats = ai.chats.lock().unwrap();
    let Some(c) = chats.get(chat) else {
        return Vec::new();
    };
    // the last one is the answer to come
    let all = &c.messages[..c.messages.len().saturating_sub(1)];
    // the user's messages have even numbers
    let from = all.len().saturating_sub(MAX_HISTORY).next_multiple_of(2);
    all[from.min(all.len())..]
        .iter()
        .map(|m| match m.role {
            Role::User => json!({"role": "user", "content": m.text()}),
            Role::Assistant => {
                let mut t = m.text();
                if let Some(n) = &m.note {
                    t.push_str(&format!("\n(This ended early: {n})"));
                }
                if let Some(x) = &m.change {
                    let undone = if x.undone {
                        ", and the user undid it"
                    } else {
                        ""
                    };
                    t.push_str(&format!("\n(You changed{undone}: {})", x.words.join("; ")));
                }
                if t.trim().is_empty() {
                    t = "(no answer)".into();
                }
                json!({"role": "assistant", "content": t})
            }
        })
        .collect()
}
