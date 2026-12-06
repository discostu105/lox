//! Editing the source files by hand.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::anyhow;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::put;
use serde::Deserialize;
use serde_json::json;

use super::workspace::{self, Changed};
use super::{Api, App, Failure, S, blocking, set_draft};

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/edit", put(write).delete(discard))
}

/// Counts the drafts, so that a page can tell an old answer from a new one.
static REVISION: AtomicU64 = AtomicU64::new(1);

pub fn revision() -> u64 {
    REVISION.load(Ordering::SeqCst)
}

pub fn next_revision() {
    REVISION.fetch_add(1, Ordering::SeqCst);
}

/// The right to change the draft. Somebody else may be changing it, which
/// takes a moment, or saving it, which takes longer.
async fn turn(app: &App) -> Result<tokio::sync::OwnedMutexGuard<()>, Failure> {
    let wait = tokio::time::timeout(Duration::from_secs(5), app.busy.clone().lock_owned());
    wait.await.map_err(|_| {
        Failure(
            StatusCode::CONFLICT,
            anyhow!("lox is busy saving. Try again in a moment."),
        )
    })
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
    let project = app.project().map_err(super::refused)?;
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
            return super::refused(e).into_response();
        }
    };
    let body = WriteBody {
        file: body.file,
        before: body.now,
        after: before,
    };
    write(State(app), Json(body)).await
}
