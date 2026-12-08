//! The live house: structure, state values and activity, kept current from the
//! Miniserver's stream and sent on to the open pages.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use loxone_client::client::LoxClient;
use loxone_client::stream::StateEvent;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};

use super::journal::Journal;
use crate::actions::{self, Action, Risk, RiskTarget};
use crate::config::Config;
use crate::config_push::PLC_RUNNING;
use crate::control_history;
use crate::logic::Logic;

/// Wait this long after a control changed before reading its history: the
/// Miniserver writes the entry a moment later, and changes come in bursts.
const SETTLE: Duration = Duration::from_secs(2);
/// After a connect: a Miniserver that just started has enough to do.
const REST: Duration = Duration::from_secs(60);
/// Before connecting again, the program must have run this long.
const CALM: Duration = Duration::from_secs(30);
/// Between two looks at whether the program runs.
const LOOK: Duration = Duration::from_secs(10);
/// Between two reads of history.
const PACE: Duration = Duration::from_secs(1);
const REREAD: Duration = Duration::from_secs(15 * 60);
const SAVE: Duration = Duration::from_secs(30);
/// How long a save waits for the connection: [`CALM`] and a slow login.
const CONNECT: Duration = Duration::from_secs(120);

/// Controls whose states are nobody's business in a browser: who opened
/// which door, and with which code or tag.
const PRIVATE: &[&str] = &["NfcCodeTouch"];

#[derive(Clone)]
struct Owner {
    /// The top-level control
    control: String,
    /// Switching it shows up in the Miniserver's history
    history: bool,
}

/// What tells a door opener from a lamp.
#[derive(Clone, Default)]
pub struct Icons {
    pub icon: Option<String>,
    pub cat_icon: Option<String>,
    /// The app asks for the visualization password
    pub secured: bool,
}

/// The parts of `LoxAPP3.json` the pages need.
pub struct House {
    pub version: String,
    pub json: Value,
    owners: HashMap<String, Owner>,
    pub with_history: Vec<String>,
    /// By control
    pub icons: HashMap<String, Icons>,
    /// The state that says when the Automatic Designer's rules changed
    rules: Option<String>,
}

impl House {
    pub fn new(st: &Value) -> House {
        let mut owners = HashMap::new();
        let mut with_history = Vec::new();
        let mut controls = Vec::new();
        let mut icons = HashMap::new();
        for (uuid, c) in st["controls"].as_object().into_iter().flatten() {
            if PRIVATE.contains(&c["type"].as_str().unwrap_or_default()) {
                continue;
            }
            let history = control_history::has_history(c);
            if history {
                with_history.push(uuid.clone());
            }
            let cat = c["cat"].as_str().unwrap_or_default();
            icons.insert(
                uuid.clone(),
                Icons {
                    icon: c["defaultIcon"].as_str().map(String::from),
                    cat_icon: st["cats"][cat]["image"].as_str().map(String::from),
                    secured: c["isSecured"] == true,
                },
            );
            let owner = Owner {
                control: uuid.clone(),
                history,
            };
            let subs: Vec<Value> = c["subControls"]
                .as_object()
                .into_iter()
                .flatten()
                // the alarm's log of who armed it
                .filter(|(_, s)| s["type"] != "Tracker")
                .map(|(u, s)| control(u, s, &owner, &mut owners))
                .collect();
            let mut v = control(uuid, c, &owner, &mut owners);
            v["room"] = c["room"].clone();
            v["cat"] = c["cat"].clone();
            v["history"] = history.into();
            v["subs"] = subs.into();
            controls.push(v);
        }
        let named = |key: &str| -> Vec<Value> {
            st[key]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(u, r)| json!({"uuid": u, "name": r["name"]}))
                .collect()
        };
        House {
            version: st["lastModified"].as_str().unwrap_or_default().to_string(),
            json: json!({
                "name": st["msInfo"]["msName"],
                "rooms": named("rooms"),
                "cats": named("cats"),
                "controls": controls,
            }),
            owners,
            with_history,
            icons,
            rules: st["autopilot"]
                .as_object()
                .and_then(|a| a.values().next())
                .and_then(|a| a["states"]["changed"].as_str())
                .map(String::from),
        }
    }
}

fn control(uuid: &str, c: &Value, owner: &Owner, owners: &mut HashMap<String, Owner>) -> Value {
    let mut states = serde_json::Map::new();
    for (name, u) in c["states"].as_object().into_iter().flatten() {
        // meter totals: most of the traffic, shown nowhere
        if let Some(id) = u.as_str()
            && !name.starts_with("total")
        {
            owners.insert(id.to_string(), owner.clone());
            states.insert(name.clone(), u.clone());
        }
    }
    json!({
        "uuid": uuid,
        "name": c["name"],
        "type": c["type"],
        "states": states,
        "format": crate::util::control_format(c),
        "text": c["details"]["text"],
    })
}

/// The program file, for wiring and source.
pub struct Program {
    version: String,
    pub logic: Logic,
    pub bytes: Vec<u8>,
}

pub struct Hub {
    pub cfg: Config,
    /// `None` only while dropping: a blocking client must not be dropped on an
    /// async worker.
    client: Option<Arc<LoxClient>>,
    house: RwLock<Arc<House>>,
    values: RwLock<HashMap<String, Value>>,
    /// When the Automatic Designer's rules changed, as this connection says
    rules: watch::Sender<Option<String>>,
    online: RwLock<bool>,
    /// A save restarts the program: offline for a minute, as planned
    restarting: RwLock<bool>,
    pub journal: Mutex<Journal>,
    program: tokio::sync::Mutex<Option<Arc<Program>>>,
    /// Messages for the open pages: (event, JSON)
    tx: broadcast::Sender<(&'static str, String)>,
    /// A save runs: stay away from the Miniserver.
    paused: watch::Sender<bool>,
}

/// Keeps the hub disconnected while it lives.
pub struct Pause(Arc<Hub>);

impl Drop for Pause {
    fn drop(&mut self) {
        self.0.paused.send_replace(false);
    }
}

/// Wait until `running` has said yes for [`CALM`] without a break.
async fn calm<F: Future<Output = bool>>(mut running: impl FnMut() -> F) {
    let mut since = None;
    loop {
        if running().await {
            let since = since.get_or_insert_with(tokio::time::Instant::now);
            if since.elapsed() >= CALM {
                return;
            }
        } else {
            since = None;
        }
        tokio::time::sleep(LOOK).await;
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        let client = self.client.take();
        std::thread::spawn(move || drop(client));
    }
}

impl Hub {
    pub fn new(cfg: Config, client: LoxClient, structure: &Value, journal: Journal) -> Hub {
        Hub {
            cfg,
            client: Some(Arc::new(client)),
            house: RwLock::new(Arc::new(House::new(structure))),
            values: RwLock::default(),
            rules: watch::channel(None).0,
            online: RwLock::new(false),
            restarting: RwLock::new(false),
            journal: Mutex::new(journal),
            program: tokio::sync::Mutex::new(None),
            tx: broadcast::channel(256).0,
            paused: watch::channel(false).0,
        }
    }

    pub fn house(&self) -> Arc<House> {
        self.house.read().unwrap().clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<(&'static str, String)> {
        self.tx.subscribe()
    }

    /// The house with its current values.
    pub fn snapshot(&self) -> Value {
        let mut v = self.house().json.clone();
        v["values"] = json!(*self.values.read().unwrap());
        v["online"] = (*self.online.read().unwrap()).into();
        v["restarting"] = (*self.restarting.read().unwrap()).into();
        v
    }

    /// Disconnect from the Miniserver until the result is dropped.
    pub fn pause(self: &Arc<Self>) -> Pause {
        self.paused.send_replace(true);
        self.rules.send_replace(None);
        self.set_restarting(true);
        Pause(self.clone())
    }

    /// When the Automatic Designer's rules changed (unix seconds), waiting for
    /// the connection. Not on an async worker.
    pub fn rules_changed(&self) -> Result<Option<i64>> {
        if self.house().rules.is_none() {
            return Ok(None);
        }
        let until = std::time::Instant::now() + CONNECT;
        loop {
            let disconnected = *self.paused.borrow();
            if let Some(raw) = self.rules.borrow().as_ref().filter(|_| !disconnected) {
                return Ok(Some(crate::inventory::parse_changed(raw)?.0));
            }
            if std::time::Instant::now() >= until {
                anyhow::bail!("The Miniserver is not connected.");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    async fn program_runs(&self) -> bool {
        if *self.paused.borrow() {
            return false;
        }
        self.with_client(|c| Ok(c.value("/jdev/sps/state")?))
            .await
            .is_ok_and(|v| v.trim() == PLC_RUNNING)
    }

    /// Run a Miniserver request off the async workers.
    pub async fn with_client<T: Send + 'static>(
        &self,
        f: impl FnOnce(&LoxClient) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let client = self.client.clone().context("shutting down")?;
        tokio::task::spawn_blocking(move || f(&client)).await?
    }

    pub fn send(&self, event: &'static str, v: &Value) {
        // an error only means that no page is open
        let _ = self.tx.send((event, v.to_string()));
    }

    fn set_restarting(&self, yes: bool) {
        if std::mem::replace(&mut *self.restarting.write().unwrap(), yes) != yes {
            self.send("restarting", &yes.into());
        }
    }

    /// Connected, and not about to restart.
    pub fn reachable(&self) -> bool {
        *self.online.read().unwrap() && !*self.restarting.read().unwrap()
    }

    /// The value of a state.
    pub fn value(&self, state: &str) -> Option<Value> {
        self.values.read().unwrap().get(state).cloned()
    }

    /// The states of a control, by name.
    pub fn states_of(&self, control: &str) -> Value {
        let house = self.house();
        let mut all = house.json["controls"].as_array().into_iter().flatten();
        all.find(|c| c["uuid"] == control)
            .map_or(Value::Null, |c| c["states"].clone())
    }

    /// Doing one of these to a control needs a confirmation.
    pub fn risky(&self, c: &Value, actions: &[&Action]) -> bool {
        let house = self.house();
        let text = |k: &str| c[k].as_str().unwrap_or_default();
        let icons = house.icons.get(text("uuid")).cloned().unwrap_or_default();
        let room = house.json["rooms"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["uuid"] == c["room"])
            .and_then(|r| r["name"].as_str());
        let target = RiskTarget {
            typ: text("type"),
            icon: icons.icon.as_deref(),
            cat_icon: icons.cat_icon.as_deref(),
            is_secured: icons.secured,
            // on the `confirm:` list of the config
            listed: actions::on_confirm_list(
                &self.cfg.confirm,
                &self.cfg.aliases,
                text("uuid"),
                text("name"),
                room,
            ),
        };
        actions.iter().any(|a| a.risk_on(&target) == Risk::Confirm)
    }

    pub(super) fn set_online(&self, online: bool) {
        if online && !*self.paused.borrow() {
            self.set_restarting(false);
        }
        if !online {
            self.rules.send_replace(None);
        }
        if std::mem::replace(&mut *self.online.write().unwrap(), online) != online {
            self.send("online", &online.into());
        }
    }

    /// Take over state values; returns the controls whose history may have grown.
    pub fn apply(&self, batch: Vec<StateEvent>) -> HashSet<String> {
        let house = self.house();
        let mut changed = serde_json::Map::new();
        let mut touched = HashSet::new();
        {
            let mut values = self.values.write().unwrap();
            for e in batch {
                let (uuid, value) = match e {
                    StateEvent::ValueState { uuid, value } => (uuid, json!(value)),
                    StateEvent::TextState { uuid, text, .. } => (uuid, json!(text)),
                    _ => continue,
                };
                if house.rules.as_ref() == Some(&uuid) && !*self.paused.borrow() {
                    let raw = value
                        .as_str()
                        .map_or_else(|| value.to_string(), String::from);
                    self.rules.send_replace(Some(raw));
                }
                let Some(owner) = house.owners.get(&uuid) else {
                    continue;
                };
                let old = values.insert(uuid.clone(), value.clone());
                if old.as_ref() == Some(&value) {
                    continue;
                }
                // the first value is no change: history is read at the start anyway
                if old.is_some() && owner.history {
                    touched.insert(owner.control.clone());
                }
                changed.insert(uuid, value);
            }
        }
        if !changed.is_empty() {
            self.send("values", &Value::Object(changed));
        }
        touched
    }

    /// Read the history of these controls into the journal.
    async fn read_history(&self, controls: Vec<String>) {
        for uuid in controls {
            tokio::time::sleep(PACE).await;
            if !*self.online.read().unwrap() {
                return; // everything is read again after a while
            }
            let u = uuid.clone();
            match self
                .with_client(move |c| control_history::read(c, &u))
                .await
            {
                Ok(entries) => {
                    let new = self.journal.lock().unwrap().add(&uuid, entries, now());
                    if !new.is_empty() {
                        self.send("activity", &json!(new));
                    }
                }
                Err(e) => {
                    if loxone_client::client::verbose() > 0 {
                        eprintln!("history of {uuid}: {e:#}");
                    }
                }
            }
        }
    }

    /// The program the Miniserver runs: the newest backup, downloaded once per
    /// program version, else the newest copy on this computer.
    pub async fn program(&self) -> Result<Arc<Program>> {
        let version = self.house().version.clone();
        let mut slot = self.program.lock().await;
        if let Some(p) = slot.as_ref().filter(|p| p.version == version) {
            return Ok(p.clone());
        }
        let cfg = self.cfg.clone();
        let p = tokio::task::spawn_blocking(move || -> Result<Program> {
            let snap = match crate::snapshot::download(&cfg, Some(&version)) {
                Ok(s) => s,
                Err(e) => crate::snapshot::current(&cfg)
                    .map_err(|_| e.context("Cannot download the program from the Miniserver"))?,
            };
            Ok(Program {
                version,
                logic: Logic::parse(&snap.bytes)?,
                bytes: snap.bytes,
            })
        })
        .await??;
        Ok(slot.insert(Arc::new(p)).clone())
    }

    /// Load the structure again if the Miniserver has a new one.
    async fn refresh_house(&self) -> Result<()> {
        let version = self
            .with_client(|c| Ok(c.value("/jdev/sps/LoxAPPversion3")?))
            .await?;
        if version.trim().is_empty() || version.trim() == self.house().version.trim() {
            return Ok(());
        }
        let cfg = self.cfg.clone();
        let house = tokio::task::spawn_blocking(move || -> Result<House> {
            Ok(House::new(cfg.client()?.refresh_structure()?))
        })
        .await??;
        *self.house.write().unwrap() = Arc::new(house);
        // values of controls that are gone
        self.values.write().unwrap().clear();
        self.send("house", &Value::Null);
        Ok(())
    }

    /// Follow the Miniserver until the process ends, reconnecting as needed.
    pub async fn follow(self: Arc<Self>) {
        let (touch, touched) = mpsc::unbounded_channel();
        tokio::spawn(self.clone().record(touched));
        let mut pause = self.paused.subscribe();
        let mut attempt = 0u32;
        loop {
            // A Miniserver that just restarted is left alone for a while.
            if attempt > 0 {
                let _ = pause.wait_for(|p| !p).await;
                calm(|| self.program_runs()).await;
            }
            pause.mark_unchanged();
            if *pause.borrow() {
                attempt = attempt.max(1);
                continue;
            }
            // at the start too: the structure came from the cache
            if let Err(e) = self.refresh_house().await
                && attempt <= 1
            {
                eprintln!("loxli web: {e:#}");
            }
            let hub = self.clone();
            let live = self.clone();
            let touch = touch.clone();
            let started = std::time::Instant::now();
            let connected = Arc::new(std::sync::OnceLock::new());
            let up = connected.clone();
            let res = loxone_client::stream::stream_session(
                &self.cfg.connection(),
                pause.clone(),
                move || {
                    let _ = connected.set(std::time::Instant::now());
                    live.set_online(true)
                },
                move |batch| {
                    let changed = hub.apply(batch);
                    if up.get().is_some_and(|t| t.elapsed() > REST) {
                        for c in changed {
                            let _ = touch.send(c);
                        }
                    }
                    true
                },
            )
            .await;
            self.set_online(false);
            // a session that lasted was a good one
            attempt = if started.elapsed() > Duration::from_secs(60) {
                1
            } else {
                attempt + 1
            };
            if attempt == 1 {
                match res {
                    Err(e) => eprintln!("loxli web: connection lost: {e}"),
                    Ok(()) => eprintln!("loxli web: the Miniserver closed the connection"),
                }
            }
            tokio::time::sleep(Duration::from_secs((1u64 << (attempt - 1).min(5)).min(30))).await;
        }
    }

    /// Keep the journal: everything at the start and now and then, a control
    /// soon after it changed.
    async fn record(self: Arc<Self>, mut touched: mpsc::UnboundedReceiver<String>) {
        let mut all = tokio::time::interval_at(tokio::time::Instant::now() + REST, REREAD);
        let mut save = tokio::time::interval(SAVE);
        let mut failed = false;
        loop {
            tokio::select! {
                _ = all.tick() => {
                    if !*self.online.read().unwrap() {
                        all.reset_after(REST);
                        continue;
                    }
                    let uuids = self.house().with_history.clone();
                    self.read_history(uuids).await;
                }
                _ = save.tick() => {
                    if let Err(e) = self.save() && !std::mem::replace(&mut failed, true) {
                        eprintln!("loxli web: cannot save the activity: {e}");
                    }
                }
                Some(first) = touched.recv() => {
                    tokio::time::sleep(SETTLE).await;
                    let mut set = HashSet::from([first]);
                    while let Ok(c) = touched.try_recv() {
                        set.insert(c);
                    }
                    self.read_history(set.into_iter().collect()).await;
                }
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.journal.lock().unwrap().save()
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn structure() -> Value {
        json!({
            "lastModified": "2026-01-01 00:00:00",
            "msInfo": {"msName": "Demo"},
            "rooms": {"r1": {"name": "Hall"}},
            "controls": {
                "c1": {
                    "name": "Light", "type": "LightControllerV2", "room": "r1",
                    "details": {"hasHistory": 20},
                    "states": {"activeMoods": "s1"},
                    "subControls": {"c1/AI1": {"name": "Lamp", "type": "Switch", "states": {"active": "s2"}}}
                },
                "c2": {"name": "Meter", "type": "Meter", "states": {"actual": "s3", "totalDay": "s4"}},
                "c3": {"name": "Door", "type": "NfcCodeTouch", "states": {"historyDate": "s5"}}
            }
        })
    }

    pub fn hub(dir: &std::path::Path) -> Hub {
        hub_of(dir, &structure())
    }

    pub fn hub_of(dir: &std::path::Path, structure: &Value) -> Hub {
        hub_at("http://127.0.0.1:9", dir, structure)
    }

    /// As if the Miniserver's stream were connected.
    pub fn online(hub: &Hub) {
        hub.set_online(true);
    }

    /// With a Miniserver at this address.
    pub fn hub_at(host: &str, dir: &std::path::Path, structure: &Value) -> Hub {
        let cfg = Config {
            host: host.into(),
            user: "u".into(),
            pass: "p".into(),
            data_dir: dir.to_path_buf(),
            ..Default::default()
        };
        let client = cfg.client().unwrap();
        Hub::new(
            cfg,
            client,
            structure,
            Journal::open(dir.join("activity.jsonl")),
        )
    }

    #[tokio::test(start_paused = true)]
    async fn connects_again_once_the_program_has_run_for_a_while() {
        let start = tokio::time::Instant::now();
        // down, up for two looks, down again, then up for good
        let mut looks = [false, true, true, false].into_iter();
        calm(|| std::future::ready(looks.next().unwrap_or(true))).await;
        assert_eq!(start.elapsed(), LOOK * 4 + CALM);
    }

    #[test]
    fn a_pause_ends_the_session_and_itself() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(hub(dir.path()));
        let session = hub.paused.subscribe();
        let pause = hub.pause();
        assert!(session.has_changed().unwrap());
        assert!(*session.borrow());
        hub.set_online(false);
        assert_eq!(hub.snapshot()["restarting"], true);
        drop(pause);
        assert!(!*hub.paused.borrow());
        // until it is connected again
        assert_eq!(hub.snapshot()["restarting"], true);
        hub.set_online(true);
        assert_eq!(hub.snapshot()["restarting"], false);
    }

    #[test]
    fn rules_come_from_the_connection_and_end_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let st = json!({"autopilot": {"a": {"states": {"changed": "ch"}}}});
        let hub = Arc::new(hub_of(dir.path(), &st));
        hub.apply(vec![value("ch", 1700000000.0)]);
        assert_eq!(hub.rules_changed().unwrap(), Some(1_700_000_000));
        // an old value says nothing after a restart
        let pause = hub.pause();
        hub.apply(vec![value("ch", 1700000001.0)]);
        drop(pause);
        assert_eq!(*hub.rules.borrow(), None);
        hub.apply(vec![value("ch", 1700000002.0)]);
        assert_eq!(hub.rules_changed().unwrap(), Some(1_700_000_002));
        hub.set_online(false);
        assert_eq!(*hub.rules.borrow(), None);
        // no Automatic Designer
        let dir = tempfile::tempdir().unwrap();
        let none = hub_of(dir.path(), &json!({}));
        assert_eq!(none.rules_changed().unwrap(), None);
    }

    fn value(uuid: &str, value: f64) -> StateEvent {
        StateEvent::ValueState {
            uuid: uuid.into(),
            value,
        }
    }

    #[test]
    fn passes_on_changes_of_shown_states_only() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let mut rx = hub.subscribe();

        // the first values are no switching
        let first = ["s2", "s3", "s4", "s5"].map(|s| value(s, 0.0));
        assert!(hub.apply(first.to_vec()).is_empty());
        assert_eq!(rx.try_recv().unwrap().1, r#"{"s2":0.0,"s3":0.0}"#);

        // the lamp belongs to the light, which has a history
        let touched = hub.apply(vec![value("s2", 1.0), value("s3", 2.0)]);
        assert_eq!(touched, HashSet::from(["c1".to_string()]));
        hub.apply(vec![value("s2", 1.0)]);
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_err(), "an unchanged value is not sent");

        let snap = hub.snapshot();
        assert_eq!(snap["values"]["s2"], 1.0);
        assert_eq!(snap["controls"].as_array().unwrap().len(), 2);
        assert!(!snap.to_string().contains("NfcCodeTouch"));
    }
}
