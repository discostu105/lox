//! `lox web`: the web UI.
//!
//! The pages are a React app (`web/`), built into `src/web/dist/` and compiled
//! into the binary. They read JSON from `/api/` and follow `/api/events`
//! (server-sent events). Nothing here changes the house.

mod hub;
mod journal;
mod source;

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
use loxone_config::project::Project;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::run_context::RunContext;
use hub::Hub;

#[derive(Subcommand)]
pub enum WebCmd {
    /// Serve the web UI
    #[command(
        after_help = "Examples:\n  lox web serve                                   # http://127.0.0.1:8480\n  LOX_WEB_PASSWORD=… lox web serve --listen 0.0.0.0:8480\n  lox web serve --project ~/my-house              # show this project's Lox Logic files"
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
    },
}

pub fn cmd_web(ctx: &RunContext, action: WebCmd) -> Result<()> {
    let WebCmd::Serve {
        listen,
        password,
        project,
    } = action;
    let password = password.filter(|p| !p.is_empty());
    if password.is_none() && !listen.ip().is_loopback() {
        bail!(
            "Anyone on the network could open the web UI. Set a password in LOX_WEB_PASSWORD, or listen on 127.0.0.1."
        );
    }
    let project = match project {
        Some(dir) => Some(Project::load(&dir)?),
        None => Project::find(std::path::Path::new("."))
            .map(|f| Project::load(&f))
            .transpose()?,
    };
    let cfg = Config::load()?;
    let mut client = cfg.client()?;
    let structure = client.get_structure()?.clone();
    let journal = journal::Journal::open(cfg.data_dir.join("web").join("activity.jsonl"));
    let app = Arc::new(App {
        hub: Arc::new(Hub::new(cfg, client, &structure, journal)),
        login: password.map(|p| Login::new(&p)),
        project,
    });

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind(listen)
            .await
            .with_context(|| format!("Cannot listen on {listen}"))?;
        let url = format!("http://{}", listener.local_addr()?);
        if ctx.json {
            println!("{}", json!({ "url": url }));
        } else if !ctx.quiet {
            println!("▶  lox web on {url}");
        }
        tokio::spawn(app.hub.clone().follow());
        // Pages keep their event stream open, so a graceful shutdown would
        // wait for them.
        tokio::select! {
            r = axum::serve(listener, router(app.clone())) => r?,
            _ = stopped() => {}
        }
        app.hub.save().context("Cannot save the activity")
    })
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
    project: Option<Project>,
}

type S = State<Arc<App>>;

fn router(app: Arc<App>) -> Router {
    let private = Router::new()
        .route("/house", get(house))
        .route("/events", get(events))
        .route("/activity", get(activity))
        .route("/why/{*uuid}", get(why))
        .route("/devices", get(devices))
        .route("/source", get(source))
        .route("/source/{*uuid}", get(source_of))
        .layer(middleware::from_fn_with_state(app.clone(), require_login));
    let api = Router::new()
        .route("/session", get(session))
        .route("/login", post(login))
        .merge(private)
        .fallback(|| async { (StatusCode::NOT_FOUND, Json(json!({"error": "not found"}))) });
    Router::new()
        .nest("/api", api)
        .fallback(asset)
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

// ── Access ────────────────────────────────────────────────────────────────────

const COOKIE: &str = "lox_web";
const SESSION_SECS: u64 = 90 * 24 * 3600;
const WRONG_PASSWORD_DELAY: Duration = Duration::from_secs(1);

struct Login {
    password: [u8; 32],
    /// Hashes of the session tokens
    sessions: Mutex<HashSet<[u8; 32]>>,
    /// One attempt at a time, so guessing cannot run in parallel
    attempt: tokio::sync::Mutex<()>,
}

fn digest(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

impl Login {
    fn new(password: &str) -> Login {
        Login {
            password: digest(password),
            sessions: Mutex::default(),
            attempt: tokio::sync::Mutex::default(),
        }
    }

    /// A session token for the right password.
    fn enter(&self, password: &str) -> Option<String> {
        // comparing hashes: the time it takes says nothing about the password
        if digest(password) != self.password {
            return None;
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        self.sessions.lock().unwrap().insert(digest(&token));
        Some(token)
    }

    fn knows(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
            .any(|t| self.sessions.lock().unwrap().contains(&digest(t)))
    }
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

/// For every request: who may ask, and what the browser may do with the answer.
async fn guard(State(app): S, req: Request, next: Next) -> Response {
    if app.login.is_none() && !local_name(req.headers(), req.uri()) {
        return (StatusCode::FORBIDDEN, "Open this page as localhost.").into_response();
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

async fn session(State(app): S, headers: HeaderMap) -> Json<Value> {
    Json(json!({"ok": app.login.as_ref().is_none_or(|l| l.knows(&headers))}))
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
    let https = headers
        .get("x-forwarded-proto")
        .is_some_and(|p| p == "https");
    let cookie = format!(
        "{COOKIE}={token}; Path=/; Max-Age={SESSION_SECS}; HttpOnly; SameSite=Strict{}",
        if https { "; Secure" } else { "" }
    );
    ([(header::SET_COOKIE, cookie)], Json(json!({"ok": true}))).into_response()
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

struct Failure(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(e: E) -> Self {
        Failure(e.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": format!("{:#}", self.0)})),
        )
            .into_response()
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
    let triggers: HashMap<String, Value> = {
        let journal = app.hub.journal.lock().unwrap();
        journal
            .latest(Some(&HashSet::from([uuid.clone()])), 50)
            .iter()
            .filter_map(|r| r.entry.trigger_uuid.clone())
            .filter(|t| program.logic.blocks.contains_key(t))
            .map(|t| {
                let block = json!(program.logic.block_ref(&t, None));
                (t, block)
            })
            .collect()
    };
    Ok(Json(json!({
        "wiring": program.logic.wiring_view(&uuid, false, None),
        "triggers": triggers,
    })))
}

async fn devices(State(app): S) -> Api {
    use crate::hardware;
    let program = app.hub.program().await?;
    let devices = app
        .hub
        .with_client(move |c| {
            let doc = loxone_config::LoxoneDoc::parse(&program.bytes)?;
            Ok(hardware::compare(
                &hardware::read_live(c)?,
                &hardware::program_devices(&doc),
            ))
        })
        .await?;
    Ok(Json(json!(devices)))
}

/// The source files, and whether they are a project's.
async fn files(app: &App) -> Result<(bool, Vec<source::File>)> {
    if let Some(p) = app.project.clone() {
        let files = tokio::task::spawn_blocking(move || source::project_files(&p)).await??;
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
    let (_, files) = files(&app).await?;
    let place = match &app.project {
        Some(p) => std::fs::read(&p.lock)
            .ok()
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

#[cfg(test)]
mod tests {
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
            login: password.map(Login::new),
            project: None,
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
