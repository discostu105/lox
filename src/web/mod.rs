//! `loxli web`: the web UI.
//!
//! The pages are a React app (`web/`), built into `src/web/dist/` and compiled
//! into the binary. They read JSON from `/api/` and follow `/api/events`
//! (server-sent events). Edits collect in a draft; saving it pushes the project
//! to the Miniserver.

mod ai;
mod changes;
mod devices;
mod editor;
mod guard;
mod hub;
mod journal;
mod live;
mod map;
mod moods;
mod outside;
mod pages;
mod parts;
mod rules;
mod save;
mod settings;
mod source;
mod switches;
mod trace;
mod tryout;
mod upstream;
mod workspace;

#[cfg(test)]
mod automation_tests;
#[cfg(test)]
mod switches_tests;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use clap::Subcommand;
use loxone_config::LoxoneDoc;
use loxone_config::project::Project;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::config_push::Miniserver;
use crate::run_context::RunContext;
use hub::Hub;
use outside::Outside;
use upstream::Choices;
use workspace::{Draft, Workspace};

#[derive(Subcommand)]
pub enum WebCmd {
    /// Serve the web UI
    #[command(
        after_help = "Examples:\n  loxli web serve                                   # http://127.0.0.1:8480\n  LOX_WEB_PASSWORD=… loxli web serve --listen 0.0.0.0:8480\n  loxli web serve --project ~/my-house              # show this project's Lox Logic files"
    )]
    Serve {
        /// Address and port to listen on
        #[arg(long, default_value = "127.0.0.1:8480", value_name = "ADDR")]
        listen: SocketAddr,
        /// Password for the login. Required unless it listens on this computer only
        #[arg(
            long,
            env = "LOX_WEB_PASSWORD",
            hide_env_values = true,
            value_name = "PASSWORD"
        )]
        password: Option<String>,
        /// Lox Logic project whose source to show (default: lox.toml here, else the Miniserver's program)
        #[arg(long, value_name = "DIR")]
        project: Option<PathBuf>,
        /// OpenAI-compatible API for the assistant, up to /chat/completions. The key comes from LOX_WEB_AI_KEY
        #[arg(long, env = "LOX_WEB_AI_URL", value_name = "URL")]
        ai_url: Option<String>,
        /// Language model of the assistant
        #[arg(long, env = "LOX_WEB_AI_MODEL", value_name = "MODEL")]
        ai_model: Option<String>,
        /// How to send the key of the assistant
        #[arg(long, env = "LOX_WEB_AI_AUTH", value_enum, default_value = "bifrost")]
        ai_auth: ai::llm::Auth,
        /// Language model that understands speech, to speak to the assistant
        #[arg(long, env = "LOX_WEB_AI_SPEECH_MODEL", value_name = "MODEL")]
        ai_speech_model: Option<String>,
        /// Traces also hold what you and the assistant say. OTEL_EXPORTER_OTLP_ENDPOINT turns traces on
        #[arg(long, env = "LOX_WEB_TRACE_CONTENT")]
        trace_content: bool,
    },
}

pub fn cmd_web(ctx: &RunContext, action: WebCmd) -> Result<()> {
    let WebCmd::Serve {
        listen,
        password,
        project,
        ai_url,
        ai_model,
        ai_auth,
        ai_speech_model,
        trace_content,
    } = action;
    let mut ai = ai::llm::Settings::new(
        ai_url,
        ai_model,
        std::env::var("LOX_WEB_AI_KEY").ok(),
        ai_auth,
    )?;
    if let Some(s) = &mut ai {
        s.speech = ai_speech_model.filter(|m| !m.trim().is_empty());
    }
    let password = password.filter(|p| !p.is_empty());
    if password.is_none() && !listen.ip().is_loopback() {
        bail!(
            "Anyone on the network could open the web UI. Set a password in LOX_WEB_PASSWORD, or listen on 127.0.0.1."
        );
    }
    let project = match project {
        Some(dir) => {
            Some(Project::find(&dir).with_context(|| format!("No lox.toml in {}", dir.display()))?)
        }
        None => Project::find(std::path::Path::new(".")),
    };
    let project = project
        .map(|f| -> Result<PathBuf> {
            let f = std::fs::canonicalize(f)?;
            Project::load(&f)?;
            Ok(f)
        })
        .transpose()?;
    let cfg = Config::load()?;
    let mut client = cfg.client()?;
    let structure = client.get_structure()?.clone();
    let data = cfg.data_dir.join("web");
    let journal = journal::Journal::open(data.join("activity.jsonl"));
    let draft_file = data.join("draft.json");
    let hub = Arc::new(Hub::new(cfg, client, &structure, journal));
    let live = hub.clone();
    let app = Arc::new(App {
        hub,
        login: password.map(|p| Login::open(p, data.join(SESSIONS_FILE))),
        project,
        miniserver: Box::new(move || Box::new(live::Live::new(live.clone()))),
        draft: Mutex::new(Draft::load(&draft_file)?),
        busy: Arc::default(),
        draft_file,
        saving: Mutex::default(),
        outside: Mutex::default(),
        kept: Mutex::new(load_kept(&data.join(KEPT_FILE))?),
        ai: ai
            .map(|s| ai::Assistant::new(s, data.join("chats"), ai::Limits::default()))
            .transpose()?,
        trace: trace::Tracing::new(trace_content)?,
        trying: Default::default(),
    });

    let rt = tokio::runtime::Runtime::new()?;
    let end = rt.block_on(async {
        let listener = tokio::net::TcpListener::bind(listen)
            .await
            .with_context(|| format!("Cannot listen on {listen}"))?;
        let url = format!("http://{}", listener.local_addr()?);
        if ctx.json {
            println!("{}", json!({ "url": url }));
        } else if !ctx.quiet {
            println!("▶  loxli web on {url}");
        }
        tokio::spawn(app.hub.clone().follow());
        // Pages keep their event stream open, so a graceful shutdown would
        // wait for them.
        tokio::select! {
            r = axum::serve(listener, router(app.clone())) => r?,
            _ = stopped() => {}
        }
        tryout::stop(&app).await;
        app.hub.save().context("Cannot save the activity")
    });
    app.trace.close();
    end
}

/// Ctrl+C, or SIGTERM from a container runtime.
async fn stopped() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

struct App {
    hub: Arc<Hub>,
    /// `None`: no password, on this computer only
    login: Option<Login>,
    /// lox.toml
    project: Option<PathBuf>,
    /// The Miniserver to save to
    miniserver: Box<dyn Fn() -> Box<dyn Miniserver> + Send + Sync>,
    draft: Mutex<Draft>,
    /// Locked while the draft changes or is saved
    busy: Arc<tokio::sync::Mutex<()>>,
    draft_file: PathBuf,
    saving: Mutex<Saving>,
    /// The last look for changes from outside
    outside: Mutex<Outside>,
    /// What the next save overwrites on the Miniserver, as somebody chose
    kept: Mutex<Vec<String>>,
    /// `None`: not set up
    ai: Option<ai::Assistant>,
    trace: trace::Tracing,
    /// The light somebody tries moods on
    trying: tokio::sync::Mutex<Option<tryout::Trying>>,
}

impl App {
    fn project(&self) -> Result<PathBuf> {
        self.project.clone().context(
            "Changing things needs a Lox Logic project. Start `loxli web serve` in its directory, or with --project.",
        )
    }
}

/// The last save, for the pages.
#[derive(Default, Clone, Serialize)]
struct Saving {
    running: bool,
    step: String,
    error: Option<String>,
    warning: Option<String>,
}

type S = State<Arc<App>>;

fn router(app: Arc<App>) -> Router {
    let private = Router::new()
        .route("/house", get(house))
        .route("/events", get(events))
        .route("/activity", get(activity))
        .route("/why/{*uuid}", get(why))
        .route("/devices", get(devices))
        .route("/devices/{uuid}", get(get_device))
        .route("/devices/{uuid}/flash", post(devices::flash))
        .route("/map", get(get_map))
        .route("/pages", get(get_pages))
        .route("/pages/{uuid}", get(get_page))
        .route("/block/{uuid}", get(get_block))
        .route("/source", get(source))
        .route("/source/{*uuid}", get(source_of))
        .route("/moods/{uuid}", get(get_moods).put(put_moods))
        .route(
            "/try/{id}",
            post(tryout::start).put(tryout::show).delete(tryout::end),
        )
        .route("/draft", get(get_draft).delete(discard))
        .route("/switches", get(get_switches))
        .route("/switches/{uuid}", axum::routing::put(put_switch))
        .route("/settings/{uuid}", get(get_settings).put(put_settings))
        .route("/automations", get(get_automations).post(post_rule))
        .route(
            "/automations/{id}",
            axum::routing::put(put_rule).delete(delete_rule),
        )
        .route("/schedules/{id}", axum::routing::put(put_schedule))
        .route("/save", get(save_state).post(save_draft))
        .route("/outside", get(get_outside).post(settle))
        .route("/outside/check", post(check))
        .route("/outside/app", post(take_app))
        .route("/saves", get(saves))
        .route("/saves/{commit}/undo", post(undo))
        .merge(editor::routes())
        .layer(middleware::from_fn_with_state(app.clone(), require_login));
    let api = Router::new()
        .route("/session", get(session))
        .route("/login", post(login))
        .merge(private)
        .merge(ai::routes(&app))
        .fallback(|| async { (StatusCode::NOT_FOUND, Json(json!({"error": "not found"}))) });
    Router::new()
        .nest("/api", api)
        .fallback(asset)
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

// ── Access ────────────────────────────────────────────────────────────────────

const COOKIE: &str = "lox_web";
/// From the last visit
const SESSION_SECS: u64 = 90 * 24 * 3600;
const RENEW_SECS: u64 = 24 * 3600;
const SESSIONS_FILE: &str = "sessions.json";
const WRONG_PASSWORD_DELAY: Duration = Duration::from_secs(1);

struct Login {
    password: String,
    /// When each session ends, by the hash of its token
    sessions: Mutex<HashMap<String, u64>>,
    /// Keeps the sessions across restarts
    file: PathBuf,
    /// One attempt at a time, so guessing cannot run in parallel
    attempt: tokio::sync::Mutex<()>,
}

fn digest(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Login {
    fn open(password: String, file: PathBuf) -> Login {
        let sessions = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                eprintln!("Cannot read {}, log in again: {e}", file.display());
                HashMap::new()
            }),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("Cannot read {}, log in again: {e}", file.display());
                }
                HashMap::new()
            }
        };
        Login {
            password,
            sessions: Mutex::new(sessions),
            file,
            attempt: tokio::sync::Mutex::default(),
        }
    }

    /// With the password in it, a new password ends all sessions. The token is
    /// random, so the hash does not give the password away.
    fn key(&self, token: &str) -> String {
        hex::encode(digest(&format!("{token}:{}", self.password)))
    }

    /// Start or renew a session.
    fn keep(&self, token: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        let now = now();
        sessions.retain(|_, end| *end > now);
        sessions.insert(self.key(token), now + SESSION_SECS);
        let saved = || -> Result<()> {
            if let Some(dir) = self.file.parent() {
                loxone_client::private_file::create_dir_all(dir)?;
            }
            loxone_client::private_file::write(&self.file, &serde_json::to_vec(&*sessions)?)?;
            Ok(())
        };
        // the session still lasts until a restart
        if let Err(e) = saved() {
            eprintln!("Cannot save the login to {}: {e:#}", self.file.display());
        }
    }

    /// A session token for the right password.
    fn enter(&self, password: &str) -> Option<String> {
        // comparing hashes: the time it takes says nothing about the password
        if digest(password) != digest(&self.password) {
            return None;
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        self.keep(&token);
        Some(token)
    }

    /// The token of a valid session, and when it ends.
    fn session<'a>(&self, headers: &'a HeaderMap) -> Option<(&'a str, u64)> {
        let now = now();
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
            .find_map(|t| {
                let end = *self.sessions.lock().unwrap().get(&self.key(t))?;
                (end > now).then_some((t, end))
            })
    }

    fn knows(&self, headers: &HeaderMap) -> bool {
        self.session(headers).is_some()
    }
}

fn cookie(token: &str, headers: &HeaderMap) -> [(header::HeaderName, String); 1] {
    let https = headers
        .get("x-forwarded-proto")
        .is_some_and(|p| p == "https");
    let secure = if https { "; Secure" } else { "" };
    [(
        header::SET_COOKIE,
        format!(
            "{COOKIE}={token}; Path=/; Max-Age={SESSION_SECS}; HttpOnly; SameSite=Strict{secure}"
        ),
    )]
}

/// Without a password only this computer may connect. A website can point a
/// name of its own at 127.0.0.1, so the name asked for must be local too.
fn local_name(headers: &HeaderMap, uri: &Uri) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .or_else(|| uri.authority().map(|a| a.as_str()))
        .unwrap_or_default();
    let name = match host.strip_prefix('[').and_then(|h| h.split_once(']')) {
        Some((v6, _)) => v6,
        None => host.split(':').next().unwrap_or_default(),
    };
    name == "localhost" || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Whether a request that changes something comes from our own pages. Other
/// websites can make the browser send one, and it would carry no password
/// when there is none.
fn same_site(headers: &HeaderMap) -> bool {
    let text = |k: &str| headers.get(k).and_then(|v| v.to_str().ok());
    if text("sec-fetch-site").is_some_and(|s| s != "same-origin") {
        return false;
    }
    match text("origin") {
        Some(o) => {
            let host = o.split_once("://").map(|(_, h)| h);
            host.is_some() && host == text("host")
        }
        // not a browser
        None => true,
    }
}

/// For every request: who may ask, and what the browser may do with the answer.
async fn guard(State(app): S, req: Request, next: Next) -> Response {
    if app.login.is_none() && !local_name(req.headers(), req.uri()) {
        return (StatusCode::FORBIDDEN, "Open this page as localhost.").into_response();
    }
    if !req.method().is_safe() && !same_site(req.headers()) {
        return (StatusCode::FORBIDDEN, "Another website sent this request.").into_response();
    }
    let api = req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    for (k, v) in [
        (
            "content-security-policy",
            // CodeMirror adds its styles at run time
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    if api {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

async fn require_login(State(app): S, req: Request, next: Next) -> Response {
    if app.login.as_ref().is_some_and(|l| !l.knows(req.headers())) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "not logged in"})),
        )
            .into_response();
    }
    next.run(req).await
}

/// Whether the browser is logged in. Pages ask when they open, which renews
/// the session.
async fn session(State(app): S, headers: HeaderMap) -> Response {
    let Some(login) = &app.login else {
        return Json(json!({"ok": true})).into_response();
    };
    let Some((token, end)) = login.session(&headers) else {
        return Json(json!({"ok": false})).into_response();
    };
    if end < now() + SESSION_SECS - RENEW_SECS {
        login.keep(token);
    }
    (cookie(token, &headers), Json(json!({"ok": true}))).into_response()
}

#[derive(Deserialize)]
struct LoginBody {
    password: String,
}

async fn login(State(app): S, headers: HeaderMap, Json(body): Json<LoginBody>) -> Response {
    let Some(login) = &app.login else {
        return Json(json!({"ok": true})).into_response();
    };
    let _one = login.attempt.lock().await;
    let Some(token) = login.enter(&body.password) else {
        tokio::time::sleep(WRONG_PASSWORD_DELAY).await;
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "wrong password"})),
        )
            .into_response();
    };
    (cookie(&token, &headers), Json(json!({"ok": true}))).into_response()
}

// ── Pages ─────────────────────────────────────────────────────────────────────

macro_rules! assets {
    ($($name:literal => $type:literal),* $(,)?) => {
        &[$(($name, $type, include_bytes!(concat!("dist/", $name)))),*]
    };
}

const ASSETS: &[(&str, &str, &[u8])] = assets! {
    "index.html" => "text/html; charset=utf-8",
    "app.js" => "text/javascript; charset=utf-8",
    "app.css" => "text/css; charset=utf-8",
    "sans.woff2" => "font/woff2",
    "mono.woff2" => "font/woff2",
    "icon.svg" => "image/svg+xml",
    "manifest.webmanifest" => "application/manifest+json",
};

/// The file asked for. Any other path is a page of the app.
async fn asset(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (_, kind, bytes) = ASSETS.iter().find(|a| a.0 == path).unwrap_or(&ASSETS[0]);
    let tag = format!("\"{}\"", hex::encode(&Sha256::digest(bytes)[..8]));
    let head = [
        (header::CONTENT_TYPE, kind.to_string()),
        (header::ETAG, tag.clone()),
        (header::CACHE_CONTROL, "no-cache".to_string()),
    ];
    if headers
        .get(header::IF_NONE_MATCH)
        .is_some_and(|t| t.as_bytes() == tag.as_bytes())
    {
        return (StatusCode::NOT_MODIFIED, head).into_response();
    }
    (head, *bytes).into_response()
}

// ── API ───────────────────────────────────────────────────────────────────────

struct Failure(StatusCode, anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(e: E) -> Self {
        Failure(StatusCode::BAD_GATEWAY, e.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": format!("{:#}", self.1)}))).into_response()
    }
}

type Api = std::result::Result<Json<Value>, Failure>;

async fn house(State(app): S) -> Json<Value> {
    Json(app.hub.snapshot())
}

async fn events(
    State(app): S,
) -> Sse<impl futures_util::Stream<Item = std::result::Result<Event, std::convert::Infallible>>> {
    use tokio::sync::broadcast::error::RecvError;
    let stream = futures_util::stream::unfold(app.hub.subscribe(), |mut rx| async move {
        let event = match rx.recv().await {
            Ok((name, data)) => Event::default().event(name).data(data),
            // too slow, so messages are missing: load everything again
            Err(RecvError::Lagged(_)) => Event::default().event("house").data("null"),
            Err(RecvError::Closed) => return None,
        };
        Some((Ok(event), rx))
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
}

#[derive(Deserialize)]
struct ActivityQuery {
    room: Option<String>,
    control: Option<String>,
    limit: Option<usize>,
}

async fn activity(State(app): S, Query(q): Query<ActivityQuery>) -> Json<Value> {
    let controls = match (q.control, q.room) {
        (Some(c), _) => Some(HashSet::from([c])),
        (None, Some(room)) => Some(
            app.hub.house().json["controls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["room"] == room)
                .filter_map(|c| c["uuid"].as_str().map(str::to_string))
                .collect(),
        ),
        (None, None) => None,
    };
    let journal = app.hub.journal.lock().unwrap();
    Json(json!(
        journal.latest(controls.as_ref(), q.limit.unwrap_or(300).min(5000))
    ))
}

/// What is wired to a control, and which blocks its latest triggers are.
async fn why(State(app): S, Path(uuid): Path<String>) -> Api {
    let program = app.hub.program().await?;
    let names = names(&app);
    let wires = devices::wires(&program.logic);
    let triggers: HashMap<String, Value> = {
        let journal = app.hub.journal.lock().unwrap();
        journal
            .latest(Some(&HashSet::from([uuid.clone()])), 50)
            .iter()
            .filter_map(|r| r.entry.trigger_uuid.clone())
            .filter(|t| program.logic.blocks.contains_key(t))
            .map(|t| {
                let key = devices::key_of(&program.logic, &wires, &t);
                let block = json!(program.logic.block_ref(key, None));
                (t, block)
            })
            .collect()
    };
    Ok(Json(json!({
        "wiring": program.logic.wiring_view(&uuid, false, None),
        "triggers": triggers,
        "from": devices::sources(&program.logic, &wires, &names, &uuid),
        "to": devices::effects(&program.logic, &wires, &names, &uuid),
    })))
}

async fn devices(State(app): S) -> Api {
    use crate::hardware;
    let program = app.hub.program().await?;
    let devices = app
        .hub
        .with_client(move |c| {
            let doc = LoxoneDoc::parse(&program.bytes)?;
            Ok(hardware::compare(
                &hardware::read_live(c)?,
                &hardware::program_devices(&doc),
            ))
        })
        .await?;
    Ok(Json(json!(devices)))
}

async fn get_device(State(app): S, Path(uuid): Path<String>) -> Api {
    let names = names(&app);
    match of_program(&app, move |now, _| devices::view(now, &names, &uuid)).await? {
        Some(d) => Ok(Json(json!(d))),
        None => Err(Failure(
            StatusCode::NOT_FOUND,
            anyhow::anyhow!("The program has no such device."),
        )),
    }
}

/// The source files, and whether they are a project's.
async fn files(app: &App) -> Result<(bool, Vec<source::File>)> {
    if let Some(p) = app.project.clone() {
        let draft = app.draft.lock().unwrap().clone();
        let files = tokio::task::spawn_blocking(move || {
            // a draft that no longer fits is reported where it is edited
            let ws =
                Workspace::open(&p, &draft).or_else(|_| Workspace::open(&p, &Draft::default()))?;
            let files = ws.files.into_iter();
            anyhow::Ok(
                files
                    .map(|(name, text)| source::File { name, text })
                    .collect(),
            )
        })
        .await??;
        return Ok((true, files));
    }
    let program = app.hub.program().await?;
    let files = tokio::task::spawn_blocking(move || program.logic.all_sources()).await??;
    Ok((
        false,
        files
            .into_iter()
            .map(|(name, text)| source::File { name, text })
            .collect(),
    ))
}

async fn source(State(app): S) -> Api {
    let (project, files) = files(&app).await?;
    Ok(Json(json!({"project": project, "files": files})))
}

async fn source_of(State(app): S, Path(uuid): Path<String>) -> Api {
    let (_, mut files) = files(&app).await?;
    files.retain(|f| !source::is_program(&f.name));
    let place = match &app.project {
        Some(p) => Project::load(p)
            .ok()
            .and_then(|p| std::fs::read(p.lock).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .and_then(|lock| source::lock_slug(&lock, &uuid))
            .and_then(|slug| source::locate(&files, &slug)),
        None => source::locate_decompiled(&app.hub.program().await?.logic, &files, &uuid),
    };
    let file = place
        .as_ref()
        .and_then(|p| files.iter().find(|f| f.name == p.file));
    Ok(Json(json!({"place": place, "file": file})))
}

// ── The pages of Loxone Config ────────────────────────────────────────────────

/// Show something of the program with the draft, and of the one without it.
async fn of_program<T: Send + 'static>(
    app: &App,
    f: impl FnOnce(&LoxoneDoc, Option<&LoxoneDoc>) -> Result<T> + Send + 'static,
) -> std::result::Result<T, Failure> {
    let Some(project) = app.project.clone() else {
        let program = app.hub.program().await?;
        return blocking(move || f(&LoxoneDoc::parse(&program.bytes)?, None)).await;
    };
    let draft = app.draft.lock().unwrap().clone();
    blocking(move || {
        let was = Workspace::open(&project, &Draft::default()).and_then(|w| w.compile());
        if draft.files.is_empty() {
            return f(&was?.doc, None);
        }
        // a running save has written the draft already
        let now = Workspace::open(&project, &draft).and_then(|w| w.compile());
        match (now, was) {
            (Ok(now), Ok(was)) => f(&now.doc, Some(&was.doc)),
            // what does not compile is reported where it is edited
            (Ok(p), Err(_)) | (Err(_), Ok(p)) => f(&p.doc, None),
            (Err(e), _) => Err(e),
        }
    })
    .await
}

async fn get_pages(State(app): S) -> Api {
    let list = of_program(&app, |now, was| Ok(json!(pages::list(now, was)))).await?;
    Ok(Json(list))
}

async fn get_page(State(app): S, Path(uuid): Path<String>) -> Api {
    match of_program(&app, move |now, was| pages::page(now, was, &uuid)).await? {
        Some(p) => Ok(Json(json!(p))),
        None => Err(Failure(
            StatusCode::NOT_FOUND,
            anyhow::anyhow!("This page does not exist."),
        )),
    }
}

async fn get_map(State(app): S) -> Api {
    if let Some(project) = app.project.clone() {
        let draft = app.draft.lock().unwrap().clone();
        let map = blocking(move || {
            // a draft that does not compile is reported where it is edited
            let now = Workspace::open(&project, &draft).and_then(|w| Ok((w.compile()?, w)));
            let (c, ws) = match now {
                Ok(it) => it,
                Err(_) => {
                    let ws = Workspace::open(&project, &Draft::default())?;
                    (ws.compile()?, ws)
                }
            };
            let files: Vec<source::File> = (ws.files.into_iter())
                .filter(|(name, _)| !source::is_program(name))
                .map(|(name, text)| source::File { name, text })
                .collect();
            let was = (!draft.files.is_empty()).then_some(&c.base);
            map::of_project(&c.doc, was, &c.lock, &files)
        })
        .await?;
        return Ok(Json(json!(map)));
    }
    let program = app.hub.program().await?;
    let map = blocking(move || {
        let files: Vec<source::File> = (program.logic.all_sources()?.into_iter())
            .map(|(name, text)| source::File { name, text })
            .collect();
        let doc = LoxoneDoc::parse(&program.bytes)?;
        map::build(&doc, None, &program.logic, &files, |uuid| {
            source::locate_decompiled(&program.logic, &files, uuid)
        })
    })
    .await?;
    Ok(Json(json!(map)))
}

/// What a block is wired to.
async fn get_block(State(app): S, Path(uuid): Path<String>) -> Api {
    let wiring = of_program(&app, move |now, _| {
        Ok(json!(
            crate::logic::Logic::parse(&now.to_bytes())?.wiring_view(&uuid, false, None)
        ))
    })
    .await?;
    Ok(Json(wiring))
}

// ── Changing things ───────────────────────────────────────────────────────────

/// A change that cannot be made as asked.
fn refused(e: anyhow::Error) -> Failure {
    Failure(StatusCode::UNPROCESSABLE_ENTITY, e)
}

/// The right to change the draft, which a running save has.
fn idle(app: &App) -> std::result::Result<tokio::sync::OwnedMutexGuard<()>, Failure> {
    app.busy.clone().try_lock_owned().map_err(|_| {
        Failure(
            StatusCode::CONFLICT,
            anyhow::anyhow!(
                "loxli or its assistant is busy with your changes. Try again in a moment."
            ),
        )
    })
}

fn set_draft(app: &App, draft: Draft) -> Result<()> {
    draft.store(&app.draft_file)?;
    *app.draft.lock().unwrap() = draft;
    editor::next_revision();
    ai::drafted(app);
    app.hub.send("draft", &Value::Null);
    Ok(())
}

/// Work on the project off the async workers.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> std::result::Result<T, Failure> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r)
        .map_err(refused)
}

fn control(app: &App, uuid: &str) -> Value {
    app.hub.house().json["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["uuid"] == uuid)
        .cloned()
        .unwrap_or_default()
}

/// What the app calls the controls.
fn names(app: &App) -> HashMap<String, String> {
    app.hub.house().json["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["uuid"].as_str()?.into(), c["name"].as_str()?.into())))
        .collect()
}

async fn get_moods(State(app): S, Path(uuid): Path<String>) -> Api {
    let project = app.project().map_err(refused)?;
    let draft = app.draft.lock().unwrap().clone();
    let structure = control(&app, &uuid);
    let view = blocking(move || {
        let ws = Workspace::open(&project, &draft)?;
        let compiled = ws.compile()?;
        moods::view(&ws, &compiled, &uuid, &structure)
    })
    .await?;
    Ok(Json(json!(view)))
}

async fn put_moods(
    State(app): S,
    Path(uuid): Path<String>,
    Json(edits): Json<Vec<moods::MoodEdit>>,
) -> Api {
    change(&app, move |ws, c| moods::edit(ws, c, &uuid, &edits)).await
}

/// Look at the project with its draft, or without one at the running program.
async fn looked<T: Serialize + Send + 'static>(
    app: &App,
    view: impl FnOnce(
        &loxone_config::LoxoneDoc,
        Option<(&Workspace, &workspace::Compiled)>,
    ) -> Result<T>
    + Send
    + 'static,
) -> Api {
    let v = match app.project.clone() {
        Some(project) => {
            let draft = app.draft.lock().unwrap().clone();
            blocking(move || {
                let ws = Workspace::open(&project, &draft)?;
                let c = ws.compile()?;
                view(&c.doc, Some((&ws, &c)))
            })
            .await?
        }
        None => {
            let program = app.hub.program().await?;
            blocking(move || view(&LoxoneDoc::parse(&program.bytes)?, None)).await?
        }
    };
    Ok(Json(json!(v)))
}

async fn get_switches(State(app): S) -> Api {
    let names = names(&app);
    looked(&app, move |doc, source| switches::view(doc, source, &names)).await
}

async fn get_settings(State(app): S, Path(uuid): Path<String>) -> Api {
    let names = names(&app);
    looked(&app, move |doc, source| {
        settings::view(doc, source, &uuid, &names)
    })
    .await
}

async fn get_automations(State(app): S) -> Api {
    let names = names(&app);
    looked(&app, move |doc, source| rules::view(doc, source, &names)).await
}

/// Change the source with `edit`, which refuses what it cannot do.
async fn change(
    app: &App,
    edit: impl FnOnce(&mut Workspace, &workspace::Compiled) -> Result<()> + Send + 'static,
) -> Api {
    let project = app.project().map_err(refused)?;
    let _busy = idle(app)?;
    let before = app.draft.lock().unwrap().clone();
    let new = blocking(move || {
        let mut ws = Workspace::open(&project, &before)?;
        let compiled = ws.compile()?;
        edit(&mut ws, &compiled)?;
        // only what compiles gets into the draft
        ws.compile()?;
        Ok(ws.draft())
    })
    .await?;
    set_draft(app, new)?;
    Ok(Json(json!({"ok": true})))
}

async fn put_switch(
    State(app): S,
    Path(uuid): Path<String>,
    Json(acts): Json<Vec<switches::Act>>,
) -> Api {
    change(&app, move |ws, c| switches::edit(ws, c, &uuid, &acts)).await
}

async fn put_settings(
    State(app): S,
    Path(uuid): Path<String>,
    Json(edits): Json<Vec<settings::SettingEdit>>,
) -> Api {
    change(&app, move |ws, c| settings::edit(ws, c, &uuid, &edits)).await
}

async fn post_rule(State(app): S, Json(edit): Json<rules::RuleEdit>) -> Api {
    change(&app, move |ws, c| rules::edit(ws, c, None, &edit)).await
}

async fn put_rule(State(app): S, Path(id): Path<String>, Json(edit): Json<rules::RuleEdit>) -> Api {
    change(&app, move |ws, c| rules::edit(ws, c, Some(&id), &edit)).await
}

async fn delete_rule(State(app): S, Path(id): Path<String>) -> Api {
    change(&app, move |ws, c| rules::delete(ws, c, &id)).await
}

async fn put_schedule(
    State(app): S,
    Path(id): Path<String>,
    Json(lines): Json<Vec<rules::Line>>,
) -> Api {
    change(&app, move |ws, c| rules::edit_schedule(ws, c, &id, &lines)).await
}

async fn get_draft(State(app): S) -> Api {
    let Some(project) = app.project.clone() else {
        return Ok(Json(json!({"files": {}, "changes": null, "error": null})));
    };
    let draft = app.draft.lock().unwrap().clone();
    if draft.files.is_empty() {
        return Ok(Json(json!({"files": {}, "changes": null, "error": null})));
    }
    let (d, p) = (draft.clone(), project.clone());
    let names = names(&app);
    let changes = blocking(move || {
        let compiled = Workspace::open(&p, &d)?.compile()?;
        Ok((
            moods::changes(&compiled, &names)?,
            outside::delicate(&compiled.base, &compiled.doc)?,
        ))
    })
    .await;
    Ok(Json(match changes {
        Ok((changes, delicate)) => {
            json!({"files": draft.files, "changes": changes, "delicate": delicate, "error": null})
        }
        Err(e) => {
            let (d, message) = (draft.clone(), editor::plain_error(&e.1));
            let m = message.clone();
            let place = blocking(move || Ok(editor::mistake(&project, &d, &m))).await?;
            json!({"files": draft.files, "changes": null, "error": message, "place": place})
        }
    }))
}

async fn discard(State(app): S) -> Api {
    let _busy = idle(&app)?;
    set_draft(&app, Draft::default())?;
    // without a draft there is nothing to clash with
    let clashed = !std::mem::take(&mut app.outside.lock().unwrap().files).is_empty();
    if clashed {
        app.hub.send("outside", &Value::Null);
    }
    Ok(Json(json!({"ok": true})))
}

async fn save_state(State(app): S) -> Json<Value> {
    Json(json!(*app.saving.lock().unwrap()))
}

fn progress(app: &App, s: Saving) {
    app.hub.send("save", &json!(s));
    *app.saving.lock().unwrap() = s;
}

/// Save in the background; the pages follow the `save` events.
fn start_save(
    app: Arc<App>,
    busy: tokio::sync::OwnedMutexGuard<()>,
    draft: Draft,
    subject: Option<String>,
    undoes: Option<String>,
    // changes of the app that somebody took over
    taken: Option<Outside>,
) -> Api {
    let project = app.project().map_err(refused)?;
    if draft.files.is_empty() && app.kept.lock().unwrap().is_empty() && taken.is_none() {
        return Err(refused(anyhow::anyhow!("There is nothing to save.")));
    }
    let span = app.trace.start("save", "CHAIN");
    span.count("files", draft.files.len() as u64);
    let running = |step: &str| Saving {
        running: true,
        step: step.into(),
        ..Saving::default()
    };
    progress(&app, running("Starting"));
    tokio::spawn(async move {
        let _busy = busy;
        tryout::stop(&app).await;
        let (a, s) = (app.clone(), span.clone());
        let done = tokio::task::spawn_blocking(move || {
            let ms = (a.miniserver)();
            let say = |step: &str| {
                s.event(step);
                progress(&a, running(step))
            };
            say("Looking for changes from outside");
            let (found, fitted) = outside::look(&*ms, &project, &draft, &Choices::new())?;
            if undoes.is_some() {
                if !found.files.is_empty() {
                    bail!("Somebody changed the same lines since.");
                }
            } else if fitted != draft {
                set_draft(&a, fitted.clone())?;
            }
            let draft = fitted;
            set_outside(&a, found.clone());
            if let Some(e) = &found.error {
                bail!("{e}");
            }
            let app_goes = taken
                .as_ref()
                .is_some_and(|t| t.same_app(&found) && found.app_can_go());
            if !found.settled() && !app_goes {
                bail!("Something changed outside loxli. Look at it first, then save again.");
            }
            let only_app = draft.files.is_empty() && a.kept.lock().unwrap().is_empty();
            if only_app && !app_goes {
                bail!("Nothing is left to save: somebody made the same changes.");
            }
            let compiled = Workspace::open(&project, &draft)?.compile()?;
            let changes = moods::changes(&compiled, &names(&a))?;
            let subject = match subject {
                Some(s) => s,
                None if only_app => "Take over changes from the app".into(),
                None => changes.subject(),
            };
            s.input(&subject);
            save::save(
                &found.reuse(&*ms),
                &project,
                &draft,
                &subject,
                undoes.as_deref(),
                &say,
            )
            .inspect(|saved| {
                set_outside(&a, found.settled_by_save());
                match &undoes {
                    Some(commit) => ai::undone(&a, commit),
                    None => ai::saved(&a, &draft, saved.commit.as_deref()),
                }
            })
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r);
        match &done {
            Ok(saved) => {
                span.ok();
                if let Some(w) = &saved.warning {
                    eprintln!("loxli web: saved, but: {w}");
                    span.event("warning");
                }
            }
            Err(e) => {
                eprintln!("loxli web: the save failed: {e:#}");
                span.failed("save failed", &format!("{e:#}"));
            }
        }
        span.end();
        let end = match done {
            Ok(saved) => Saving {
                step: "Saved".into(),
                warning: set_draft(&app, Draft::default())
                    .and_then(|()| set_kept(&app, Vec::new()))
                    .err()
                    .map(|e| format!("{e:#}"))
                    .or(saved.warning),
                ..Saving::default()
            },
            Err(e) => Saving {
                error: Some(format!("{e:#}")),
                ..Saving::default()
            },
        };
        progress(&app, end);
    });
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct SaveBody {
    /// Somebody said yes to what is delicate or gets overwritten
    confirmed: bool,
}

/// Refuse to save something delicate, or to overwrite something, unless
/// somebody said yes to it.
async fn confirm(
    app: &App,
    draft: &Draft,
    body: Option<Json<SaveBody>>,
) -> std::result::Result<(), Failure> {
    if body.is_some_and(|b| b.confirmed) {
        return Ok(());
    }
    let (p, d) = (app.project().map_err(refused)?, draft.clone());
    let delicate = !draft.files.is_empty()
        && blocking(move || {
            // the save tells what does not compile
            match Workspace::open(&p, &d).and_then(|ws| ws.compile()) {
                Ok(c) => Ok(!outside::delicate(&c.base, &c.doc)?.is_empty()),
                Err(_) => Ok(false),
            }
        })
        .await?;
    if delicate || !app.kept.lock().unwrap().is_empty() {
        return Err(refused(anyhow::anyhow!("This needs a confirmation.")));
    }
    Ok(())
}

async fn save_draft(State(app): S, body: Option<Json<SaveBody>>) -> Api {
    let busy = idle(&app)?;
    let draft = app.draft.lock().unwrap().clone();
    confirm(&app, &draft, body).await?;
    start_save(app, busy, draft, None, None, None)
}

/// Save, and keep what the app changed.
async fn take_app(State(app): S, Json(body): Json<SettleBody>) -> Api {
    let busy = idle(&app)?;
    let found = app.outside.lock().unwrap().clone();
    if found.checked != body.checked {
        return Err(refused(anyhow::anyhow!(
            "Something new came up. Look at it again."
        )));
    }
    if found.app.is_empty() || !found.app_can_go() {
        return Err(refused(anyhow::anyhow!(
            "Something else has to be settled first."
        )));
    }
    if !body.confirmed {
        return Err(refused(anyhow::anyhow!("This needs a confirmation.")));
    }
    let draft = app.draft.lock().unwrap().clone();
    start_save(app, busy, draft, None, None, Some(found))
}

// ── Changes from outside ──────────────────────────────────────────────────────

const KEPT_FILE: &str = "kept.json";

fn load_kept(path: &std::path::Path) -> Result<Vec<String>> {
    match std::fs::read(path) {
        Ok(b) => {
            serde_json::from_slice(&b).with_context(|| format!("Cannot read {}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
    }
}

fn set_kept(app: &App, kept: Vec<String>) -> Result<()> {
    if *app.kept.lock().unwrap() == kept {
        return Ok(());
    }
    let path = app.draft_file.with_file_name(KEPT_FILE);
    if let Some(dir) = path.parent() {
        loxone_client::private_file::create_dir_all(dir)?;
    }
    loxone_client::private_file::write(&path, &serde_json::to_vec(&kept)?)?;
    *app.kept.lock().unwrap() = kept;
    app.hub.send("outside", &Value::Null);
    Ok(())
}

async fn get_outside(State(app): S) -> Json<Value> {
    let mut v = json!(*app.outside.lock().unwrap());
    v["kept"] = json!(*app.kept.lock().unwrap());
    v["project"] = json!(app.project.is_some());
    Json(v)
}

fn set_outside(app: &App, outside: Outside) {
    *app.outside.lock().unwrap() = outside;
    app.hub.send("outside", &Value::Null);
}

/// Opening a page looks again after this time.
const OUTSIDE_FRESH_SECS: i64 = 5 * 60;

#[derive(Deserialize)]
struct CheckBody {
    /// Nobody asked for it: a fresh enough result will do
    #[serde(default)]
    auto: bool,
}

async fn check(State(app): S, Json(body): Json<CheckBody>) -> Api {
    if body.auto {
        let last = app.outside.lock().unwrap().checked;
        let now = chrono::Utc::now().timestamp();
        if app.project.is_none() || last.is_some_and(|t| now - t < OUTSIDE_FRESH_SECS) {
            return Ok(get_outside(State(app)).await);
        }
    }
    look(app, Choices::new()).await
}

#[derive(Deserialize)]
struct SettleBody {
    /// The look it answers
    checked: Option<i64>,
    /// By file name or UUID
    #[serde(default)]
    choices: Choices,
    /// Somebody said yes to what is delicate or gets overwritten
    #[serde(default)]
    confirmed: bool,
}

async fn settle(State(app): S, Json(body): Json<SettleBody>) -> Api {
    let found = app.outside.lock().unwrap().clone();
    if found.checked != body.checked {
        return Err(refused(anyhow::anyhow!(
            "Something new came up. Look at it again."
        )));
    }
    if !found.files.is_empty() {
        return look(app, body.choices).await;
    }
    let project = app.project().map_err(refused)?;
    let busy = idle(&app)?;
    let a = app.clone();
    tokio::spawn(blocking(move || {
        let _busy = busy;
        let draft = a.draft.lock().unwrap().clone();
        let done = outside::settle(&found, &project, &draft, &body.choices, body.confirmed)?;
        if done.draft != draft {
            set_draft(&a, done.draft)?;
        }
        let mut kept = a.kept.lock().unwrap().clone();
        kept.extend(done.kept);
        kept.dedup();
        set_kept(&a, kept)?;
        set_outside(&a, found.done(done.warning));
        Ok(())
    }))
    .await??;
    Ok(get_outside(State(app)).await)
}

async fn look(app: Arc<App>, choices: Choices) -> Api {
    let project = app.project().map_err(refused)?;
    let busy = idle(&app)?;
    let a = app.clone();
    // goes on when the page closes
    tokio::spawn(blocking(move || {
        let _busy = busy;
        let draft = a.draft.lock().unwrap().clone();
        let (found, fitted) = outside::look(&*(a.miniserver)(), &project, &draft, &choices)?;
        if fitted != draft {
            set_draft(&a, fitted)?;
        }
        set_outside(&a, found);
        Ok(())
    }))
    .await??;
    Ok(get_outside(State(app)).await)
}

async fn saves(State(app): S) -> Api {
    let Some(project) = app.project.clone() else {
        return Ok(Json(json!([])));
    };
    let list = blocking(move || save::list(&Project::load(&project)?)).await?;
    Ok(Json(json!(list)))
}

async fn undo(State(app): S, Path(commit): Path<String>, body: Option<Json<SaveBody>>) -> Api {
    let project = app.project().map_err(refused)?;
    let busy = idle(&app)?;
    if !app.draft.lock().unwrap().files.is_empty() || !app.kept.lock().unwrap().is_empty() {
        return Err(refused(anyhow::anyhow!(
            "Save or discard your changes first."
        )));
    }
    let c = commit.clone();
    let (draft, subject) = blocking(move || {
        let p = Project::load(&project)?;
        Ok((save::undo(&p, &c)?, save::subject(&p, &c)?))
    })
    .await?;
    confirm(&app, &draft, body).await?;
    let subject = format!("Undo: {subject}");
    start_save(app, busy, draft, Some(subject), Some(commit), None)
}

#[cfg(test)]
mod access_tests {
    use super::*;

    /// A running server, and where it listens.
    async fn serve(password: Option<&str>) -> (String, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_path_buf();
        let hub = tokio::task::spawn_blocking(move || hub::tests::hub(&d))
            .await
            .unwrap();
        let app = Arc::new(App {
            hub: Arc::new(hub),
            login: password.map(|p| Login::open(p.into(), dir.path().join(SESSIONS_FILE))),
            project: None,
            miniserver: Box::new(|| unreachable!("nothing saves")),
            draft: Mutex::default(),
            busy: Arc::default(),
            draft_file: dir.path().join("draft.json"),
            saving: Mutex::default(),
            outside: Mutex::default(),
            kept: Mutex::default(),
            ai: None,
            trace: Default::default(),
            trying: Default::default(),
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, router(app)).await });
        (url, dir)
    }

    async fn get(url: &str, header: Option<(&str, &str)>) -> reqwest::Response {
        let mut r = reqwest::Client::new().get(url);
        if let Some((k, v)) = header {
            r = r.header(k, v);
        }
        r.send().await.unwrap()
    }

    #[tokio::test]
    async fn the_password_opens_the_api() {
        let (url, _dir) = serve(Some("secret")).await;
        // the app itself loads, to show the login
        assert_eq!(get(&url, None).await.status(), 200);
        for p in [
            "house",
            "events",
            "activity",
            "why/c1",
            "devices",
            "source",
            "source/c1",
        ] {
            let r = get(&format!("{url}/api/{p}"), None).await;
            assert_eq!(r.status(), 401, "{p}");
            let forged = Some(("cookie", "lox_web=nonsense"));
            assert_eq!(get(&format!("{url}/api/{p}"), forged).await.status(), 401);
        }
        let post = |pw: &str| {
            reqwest::Client::new()
                .post(format!("{url}/api/login"))
                .json(&json!({"password": pw}))
                .send()
        };
        assert_eq!(post("wrong").await.unwrap().status(), 401);
        let ok = post("secret").await.unwrap();
        assert_eq!(ok.status(), 200);
        let cookie = ok.headers()["set-cookie"].to_str().unwrap().to_string();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        let pair = cookie.split(';').next().unwrap();
        let r = get(&format!("{url}/api/house"), Some(("cookie", pair))).await;
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["cache-control"], "no-store");
        assert_eq!(r.json::<Value>().await.unwrap()["name"], "Demo");
    }

    fn visit(token: &str) -> HeaderMap {
        let v = HeaderValue::from_str(&format!("{COOKIE}={token}")).unwrap();
        HeaderMap::from_iter([(header::COOKIE, v)])
    }

    #[test]
    fn sessions_survive_a_restart_but_not_a_new_password() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("web").join(SESSIONS_FILE);
        let open = |pw: &str| Login::open(pw.into(), file.clone());
        let token = open("secret").enter("secret").unwrap();
        assert!(open("secret").knows(&visit(&token)));
        assert!(!open("other").knows(&visit(&token)));
        assert!(!std::fs::read_to_string(&file).unwrap().contains(&token));
        // a broken file costs a login, not the start
        std::fs::write(&file, "{").unwrap();
        assert!(!open("secret").knows(&visit(&token)));
    }

    #[tokio::test]
    async fn a_visit_renews_the_session_until_it_ends() {
        let (url, dir) = serve(Some("secret")).await;
        let login = Login::open("secret".into(), dir.path().join("other.json"));
        let token = login.enter("secret").unwrap();
        let key = login.key(&token);
        login.sessions.lock().unwrap().insert(key, now() - 1);
        assert!(!login.knows(&visit(&token)));
        let r = get(
            &format!("{url}/api/session"),
            Some(("cookie", "lox_web=nonsense")),
        )
        .await;
        assert!(!r.headers().contains_key("set-cookie"));

        let ok = reqwest::Client::new()
            .post(format!("{url}/api/login"))
            .json(&json!({"password": "secret"}))
            .send()
            .await
            .unwrap();
        let set = ok.headers()["set-cookie"].to_str().unwrap().to_string();
        let pair = set.split(';').next().unwrap();
        let r = get(&format!("{url}/api/session"), Some(("cookie", pair))).await;
        assert_eq!(r.headers()["set-cookie"].to_str().unwrap(), set);
    }

    #[tokio::test]
    async fn without_a_password_only_local_names_work() {
        let (url, _dir) = serve(None).await;
        let house = format!("{url}/api/house");
        assert_eq!(get(&house, None).await.status(), 200);
        assert_eq!(
            get(&house, Some(("host", "localhost:1"))).await.status(),
            200
        );
        for evil in [
            "evil.example",
            "127.0.0.1.evil.example",
            "localhost.evil.example:80",
        ] {
            assert_eq!(
                get(&house, Some(("host", evil))).await.status(),
                403,
                "{evil}"
            );
        }
    }

    #[tokio::test]
    async fn serves_the_app_for_its_pages_and_json_errors_for_the_api() {
        let (url, _dir) = serve(None).await;
        let page = get(&format!("{url}/room/r1"), None).await;
        assert!(
            page.headers()["content-type"]
                .to_str()
                .unwrap()
                .contains("html")
        );
        assert!(page.headers().contains_key("content-security-policy"));
        let tag = page.headers()["etag"].to_str().unwrap().to_string();
        let again = get(&url, Some(("if-none-match", &tag))).await;
        assert_eq!(again.status(), 304);
        assert_eq!(get(&format!("{url}/api/nope"), None).await.status(), 404);
    }
}
