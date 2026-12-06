//! Live values for the tools, over one connection: a login per read is slow,
//! and dozens at once can be too much for a Miniserver.

use anyhow::Result;
use futures_util::future::BoxFuture;
use loxone_client::connection::Connection;
use loxone_client::stream::{self, StateEvent};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// The connection ends this long after the last read.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// A connection that could not be made is not tried again for this long.
const RETRY: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Feed {
    values: HashMap<String, Value>,
    /// The subscription is active since
    live: Option<Instant>,
    /// How the connection ended
    ended: Option<String>,
}

/// Runs a connection that fills the feed until it ends or is told to stop.
type Connect = Arc<
    dyn Fn(Connection, watch::Sender<Feed>, watch::Receiver<bool>) -> BoxFuture<'static, Result<()>>
        + Send
        + Sync,
>;

struct Running {
    feed: watch::Receiver<Feed>,
    stop: watch::Sender<bool>,
    started: Instant,
    used: Instant,
}

#[derive(Clone)]
pub struct Live {
    running: Arc<Mutex<Option<Running>>>,
    connect: Connect,
}

impl Live {
    pub fn new() -> Live {
        Live::with(Arc::new(|conn, feed, stop| {
            Box::pin(async move {
                let up = feed.clone();
                stream::stream_session(
                    &conn,
                    stop,
                    move || up.send_modify(|f| f.live = Some(Instant::now())),
                    move |batch| {
                        feed.send_modify(|f| take(f, batch));
                        true
                    },
                )
                .await?;
                Ok(())
            })
        }))
    }

    fn with(connect: Connect) -> Live {
        Live {
            running: Arc::default(),
            connect,
        }
    }

    /// The feed of the running connection, or of a new one.
    fn feed(&self, conn: Connection) -> watch::Receiver<Feed> {
        let mut slot = self.running.lock().unwrap();
        let now = Instant::now();
        if let Some(r) = slot.as_mut() {
            let (ended, was_live) = {
                let f = r.feed.borrow();
                (f.ended.is_some(), f.live.is_some())
            };
            if !ended || (!was_live && now - r.started < RETRY) {
                r.used = now;
                return r.feed.clone();
            }
        }
        let (tx, feed) = watch::channel(Feed::default());
        let (stop, stopped) = watch::channel(false);
        let session = (self.connect)(conn, tx.clone(), stopped);
        tokio::spawn(async move {
            let end = match session.await {
                Ok(()) => "The Miniserver closed the connection".to_string(),
                Err(e) => format!("{e:#}"),
            };
            tx.send_modify(|f| f.ended = Some(end));
        });
        *slot = Some(Running {
            feed: feed.clone(),
            stop,
            started: now,
            used: now,
        });
        drop(slot);
        tokio::spawn(stop_when_idle(self.running.clone(), feed.clone()));
        feed
    }

    /// The current values of `uuids`: numbers for value states, strings for
    /// text states. Returns once every one is known, or `wait` after the
    /// connection stands with those that are (a UUID the Miniserver does not
    /// send never arrives).
    pub async fn values(
        &self,
        conn: Connection,
        uuids: &[String],
        wait: Duration,
    ) -> Result<HashMap<String, Value>> {
        if uuids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut feed = self.feed(conn);
        loop {
            let left = {
                let f = feed.borrow_and_update();
                let known = || -> HashMap<String, Value> {
                    uuids
                        .iter()
                        .filter_map(|u| Some((u.clone(), f.values.get(u)?.clone())))
                        .collect()
                };
                // values of a connection that is gone may be wrong
                if let Some(e) = &f.ended {
                    anyhow::bail!("{e}");
                }
                if uuids.iter().all(|u| f.values.contains_key(u)) {
                    return Ok(known());
                }
                let left = f
                    .live
                    .map(|t| (t + wait).saturating_duration_since(Instant::now()));
                if left.is_some_and(|l| l.is_zero()) {
                    return Ok(known());
                }
                // connecting gives up by itself
                left.unwrap_or(stream::CONNECT_TIMEOUT)
            };
            let _ = tokio::time::timeout(left, feed.changed()).await;
        }
    }
}

async fn stop_when_idle(running: Arc<Mutex<Option<Running>>>, feed: watch::Receiver<Feed>) {
    loop {
        tokio::time::sleep(IDLE / 5).await;
        let mut slot = running.lock().unwrap();
        let Some(r) = slot.as_ref().filter(|r| r.feed.same_channel(&feed)) else {
            return; // replaced
        };
        if r.used.elapsed() >= IDLE {
            let _ = r.stop.send(true);
            *slot = None;
            return;
        }
    }
}

fn take(f: &mut Feed, batch: Vec<StateEvent>) {
    for e in batch {
        match e {
            StateEvent::ValueState { uuid, value } => f.values.insert(uuid, stream::number(value)),
            StateEvent::TextState { uuid, text, .. } => f.values.insert(uuid, text.into()),
            _ => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn conn() -> Connection {
        Connection::default()
    }

    fn value(uuid: &str, value: f64) -> StateEvent {
        StateEvent::ValueState {
            uuid: uuid.into(),
            value,
        }
    }

    /// Connections that send `a` after a second and stay until told to stop.
    fn fake(count: Arc<AtomicUsize>) -> Live {
        Live::with(Arc::new(move |_, feed, mut stop| {
            count.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                feed.send_modify(|f| {
                    f.live = Some(Instant::now());
                    take(f, vec![value("a", 1.0)]);
                });
                let _ = stop.changed().await;
                Ok(())
            })
        }))
    }

    #[tokio::test(start_paused = true)]
    async fn many_reads_share_one_connection_that_ends_when_idle() {
        let count = Arc::new(AtomicUsize::new(0));
        let live = fake(count.clone());
        let a = ["a".to_string()];
        let wait = Duration::from_secs(10);
        let reads = (0..16).map(|_| live.values(conn(), &a, wait));
        for r in futures_util::future::join_all(reads).await {
            assert_eq!(r.unwrap()["a"], 1);
        }
        live.values(conn(), &a, wait).await.unwrap();
        // one the Miniserver does not send: the others, after a while
        let both = ["a".to_string(), "b".to_string()];
        assert_eq!(live.values(conn(), &both, wait).await.unwrap().len(), 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        tokio::time::sleep(IDLE * 2).await;
        assert!(live.running.lock().unwrap().is_none());
        live.values(conn(), &a, wait).await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_connection_is_not_repeated_at_once() {
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let live = Live::with(Arc::new(move |_, _, _| {
            c.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { anyhow::bail!("no route") })
        }));
        let a = ["a".to_string()];
        for _ in 0..5 {
            let e = live.values(conn(), &a, IDLE).await.unwrap_err();
            assert_eq!(e.to_string(), "no route");
        }
        assert_eq!(count.load(Ordering::SeqCst), 1);
        tokio::time::sleep(RETRY).await;
        assert!(live.values(conn(), &a, IDLE).await.is_err());
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }
}
