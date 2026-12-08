//! The demo house as a Miniserver over HTTP, to try the CLI without one and to
//! record the demo video:
//!
//! ```text
//! cargo test tui::demo::http::serve -- --ignored
//! LOX_HOST=http://127.0.0.1:8491 LOX_USER=demo LOX_PASS=demo loxli ls
//! ```
//!
//! It answers what the CLI asks over HTTP: the structure file, commands, the
//! `/all` of a control, the system status and the device status. It has no
//! WebSocket, so `loxli stream` and `loxli tui` do not work against it.
//! `LOX_DEMO_LISTEN` is its address, `LOX_DEMO_HOUR` its time of day.

use std::fmt::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde_json::{Value, json};

use super::{Sim, devices, info, structure};
use crate::tui::exec::local_hour;

struct House {
    structure: Value,
    sim: Mutex<Sim>,
}

type Shared = State<Arc<House>>;

fn xml(body: String) -> Response {
    ([(header::CONTENT_TYPE, "text/xml")], body).into_response()
}

/// A number as the Miniserver writes it: no trailing zeros.
fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.into()
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// `/dev/sps/io/<uuid>/all`: the value, the states of a blind, the outputs of a meter.
fn all(sim: &Sim, uuid: &str) -> Option<String> {
    let (typ, states) = sim.ctrls.get(uuid)?;
    let state = |name: &str| states.get(name).and_then(|u| sim.values.get(u)).copied();
    let mut attrs = String::new();
    let mut inner = String::new();
    let value = match typ.as_str() {
        "Jalousie" => {
            for (attr, name) in [
                ("StatePos", "position"),
                ("StateUp", "up"),
                ("StateDown", "down"),
                ("StateShade", "shadePosition"),
                ("StateSafety", "safetyActive"),
            ] {
                let _ = write!(attrs, " {attr}=\"{}\"", num(state(name).unwrap_or(0.0)));
            }
            state("position")
        }
        "EFM" => {
            for (nr, name) in ["Gpwr", "Ppwr", "Spwr", "Ssoc"].iter().enumerate() {
                let v = num(state(name).unwrap_or(0.0));
                let _ = write!(
                    inner,
                    "<output name=\"{name}\" nr=\"{}\" value=\"{v}\"/>",
                    nr + 1
                );
            }
            for nr in 0..4 {
                let name = format!("actual{nr}");
                if let Some(u) = states.get(&name) {
                    let v = num(state(&name).unwrap_or(0.0));
                    let _ = write!(
                        inner,
                        "<SpecialState uuid=\"{u}\" nr=\"{}\" value=\"{v}\"/>",
                        nr + 1
                    );
                }
            }
            state("Gpwr")
        }
        "Meter" => {
            if let Some(level) = state("storage") {
                let _ = write!(
                    inner,
                    "<output name=\"Slvl\" nr=\"1\" value=\"{}\"/>",
                    num(level)
                );
            }
            state("actual")
        }
        _ => [
            "value",
            "active",
            "position",
            "tempActual",
            "armed",
            "power",
        ]
        .iter()
        .find_map(|name| state(name)),
    };
    let head = format!(
        "<LL control=\"dev/sps/io/{uuid}/all\" value=\"{}\" Code=\"200\"{attrs}",
        num(value.unwrap_or(0.0))
    );
    Some(if inner.is_empty() {
        format!("{head}/>")
    } else {
        format!("{head}>{inner}</LL>")
    })
}

async fn control_all(State(house): Shared, Path(uuid): Path<String>) -> Response {
    match all(&house.sim.lock().unwrap(), &uuid) {
        Some(body) => xml(body),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn command(State(house): Shared, Path((uuid, cmd)): Path<(String, String)>) -> Response {
    match house.sim.lock().unwrap().command(&uuid, &cmd) {
        Ok(reply) => Json(reply).into_response(),
        Err(why) => Json(json!({"LL": {
            "control": format!("jdev/sps/io/{uuid}/{cmd}"), "value": why, "Code": "404",
        }}))
        .into_response(),
    }
}

/// `/dev/...` answers: one value.
fn value(path: &str, value: &str) -> Response {
    xml(format!(
        "<LL control=\"{path}\" value=\"{}\" Code=\"200\"/>",
        esc(value)
    ))
}

/// `/data/status`: the Miniserver and its devices.
fn status() -> String {
    let info = info();
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Status>\n\t<Miniserver Type=\"2\" Name=\"Demo House\" IP=\"{}\" MAC=\"{}\" Version=\"{}\" Offline=\"false\">\n\t\t<TreeBranch Branch=\"1\" Name=\"Tree\" Version=\"{}\" Errors=\"0\">\n",
        esc(&info.ip),
        esc(&info.mac),
        esc(&info.firmware),
        esc(&info.firmware),
    );
    for d in devices() {
        let _ = write!(
            out,
            "\t\t\t<AirDevice Type=\"{}\" Name=\"{}\" Place=\"{}\" Version=\"{}\" Online=\"{}\"",
            esc(&d.kind),
            esc(&d.name),
            esc(d.place.as_deref().unwrap_or("")),
            esc(d.firmware.as_deref().unwrap_or("")),
            d.online,
        );
        if let Some(b) = d.battery {
            let _ = write!(out, " Battery=\"{b}\"");
        }
        out.push_str("/>\n");
    }
    out.push_str("\t\t</TreeBranch>\n\t</Miniserver>\n</Status>\n");
    out
}

fn router(house: Arc<House>) -> Router {
    let structure = house.structure.clone();
    Router::new()
        .route(
            "/data/LoxApp3.json",
            get(move || std::future::ready(Json(structure.clone()))),
        )
        .route("/jdev/sps/io/{uuid}/{*cmd}", get(command))
        .route("/dev/sps/io/{uuid}/all", get(control_all))
        .route(
            "/dev/cfg/version",
            get(|| async { value("dev/cfg/version", &info().firmware) }),
        )
        .route(
            "/dev/sps/state",
            get(|| async { value("dev/sps/state", "5") }),
        )
        .route(
            "/dev/sys/heap",
            get(|| async { value("dev/sys/heap", "352880/1016404kB") }),
        )
        .route(
            "/dev/sys/check",
            get(|| async { value("dev/sys/check", "3") }),
        )
        .route("/data/status", get(|| async { xml(status()) }))
        .with_state(house)
}

/// Serve the house and let its time run.
async fn run(listen: &str) -> std::net::SocketAddr {
    let structure = structure();
    let start = Instant::now();
    let mut sim = Sim::new(&structure);
    // far enough for the first energy values
    sim.tick(2.5, local_hour());
    let house = Arc::new(House {
        structure,
        sim: Mutex::new(sim),
    });
    let ticking = house.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let t = 2.5 + start.elapsed().as_secs_f64();
            ticking.sim.lock().unwrap().tick(t, local_hour());
        }
    });
    let io = tokio::net::TcpListener::bind(listen).await.unwrap();
    let addr = io.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(io, router(house)).await });
    addr
}

/// `cargo test tui::demo::http::serve -- --ignored`, then point the CLI at it.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn serve() {
    let listen = std::env::var("LOX_DEMO_LISTEN").unwrap_or("127.0.0.1:8491".into());
    let addr = run(&listen).await;
    println!("LOX_HOST=http://{addr} LOX_USER=demo LOX_PASS=demo");
    std::future::pending::<()>().await
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_the_cli() {
    let addr = run("127.0.0.1:0").await;
    let cfg = crate::config::Config {
        host: format!("http://{addr}"),
        user: "demo".into(),
        pass: "demo".into(),
        ..Default::default()
    };
    tokio::task::spawn_blocking(move || {
        let mut lox = cfg.client().unwrap();
        let st = lox.get_structure().unwrap().clone();
        let blind = lox.resolve_with_room("Blind South", None).unwrap();
        let reply = lox.send_cmd(&blind, "manualPosition/70.0000").unwrap();
        assert_eq!(reply["LL"]["Code"], "200");
        let all = lox.get_all(&blind).unwrap();
        assert!(all.contains("StatePos=\""), "{all}");
        let refused = lox.send_cmd(&blind, "bogus").unwrap();
        assert_eq!(refused["LL"]["Code"], "404");

        let flow = crate::energy::report(&st, &Default::default(), |u| {
            crate::energy::parse_all(&lox.get_all(u).unwrap())
        })
        .unwrap();
        assert_eq!(flow.unit.as_deref(), Some("kW"));
        assert!(flow.battery_soc.is_some());
        assert_eq!(flow.nodes.len(), 4);

        assert_eq!(lox.system_status().unwrap().firmware, info().firmware);
        assert!(
            lox.get_text("/data/status")
                .unwrap()
                .contains("Battery=\"8\"")
        );
    })
    .await
    .unwrap();
}
