//! The assistant, with a language model that follows a script.

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, Bytes};
use futures_util::stream::{self, StreamExt};

use super::super::ai::llm::{Auth, Settings};
use super::super::ai::{Assistant, Limits};
use super::*;

/// The fourth key of the demo's wall switch
const KEY4: &str = "218a0c71-0280-5149-ffffed57184a04d2";

const KEY: &str = "sk-test-0123456789";

/// What the model does when asked.
enum Say {
    Text(String),
    Call(&'static str, Value),
    /// A call with these arguments, JSON or not
    Raw(&'static str, &'static str),
    /// Begins to answer, and the connection breaks
    Broken,
    /// Begins to answer, and never ends
    Hang,
    Status(u16),
}

fn text(t: &str) -> Say {
    Say::Text(t.into())
}

/// Gets the request and how many there were before.
type Script = dyn Fn(&Value, usize) -> Say + Send + Sync;

struct Model {
    script: Box<Script>,
    pause: Duration,
    asked: Mutex<Vec<(HeaderMap, Value)>>,
    count: AtomicUsize,
}

async fn answer(
    State(m): State<Arc<Model>>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    let n = m.count.fetch_add(1, Ordering::SeqCst);
    let say = (m.script)(&req, n);
    m.asked.lock().unwrap().push((headers, req));
    let chunk = |delta: Value, end: Option<&str>| {
        format!(
            "data: {}\n\n",
            json!({"choices": [{"delta": delta, "finish_reason": end}]})
        )
    };
    let mut parts: Vec<String> = Vec::new();
    let mut tail = None;
    let call = |name: &str, args: &str| {
        let (a, b) = args.split_at(args.chars().next().map_or(0, char::len_utf8));
        vec![
            chunk(
                json!({"tool_calls": [{"index": 0, "id": format!("c{n}"), "type": "function", "function": {"name": name, "arguments": a}}]}),
                None,
            ),
            chunk(
                json!({"tool_calls": [{"index": 0, "function": {"arguments": b}}]}),
                Some("tool_calls"),
            ),
        ]
    };
    match say {
        Say::Status(s) => {
            let e = json!({"error": {"message": format!("no, and your key is {KEY}")}});
            return (StatusCode::from_u16(s).unwrap(), Json(e)).into_response();
        }
        Say::Text(t) => {
            parts.extend(
                t.split_inclusive(' ')
                    .map(|w| chunk(json!({"content": w}), None)),
            );
            parts.push(chunk(json!({}), Some("stop")));
        }
        Say::Call(name, args) => parts.extend(call(name, &args.to_string())),
        Say::Raw(name, args) => parts.extend(call(name, args)),
        Say::Broken => parts.push(chunk(json!({"content": "I will "}), None)),
        Say::Hang => {
            parts.push(chunk(json!({"content": "Let me "}), None));
            tail = Some(());
        }
    }
    if !parts.last().unwrap().contains("null") {
        parts.push(format!(
            "data: {}\n\n",
            json!({"choices": [], "usage": {"prompt_tokens": 90, "completion_tokens": 10}})
        ));
        parts.push("data: [DONE]\n\n".into());
    }
    let pause = m.pause;
    let body = stream::iter(parts)
        .then(move |p| async move {
            tokio::time::sleep(pause).await;
            Ok::<_, std::io::Error>(Bytes::from(p))
        })
        .chain(stream::once(async move {
            if tail.is_some() {
                std::future::pending::<()>().await;
            }
            Ok(Bytes::new())
        }));
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        Body::from_stream(body),
    )
        .into_response()
}

async fn model(pause: Duration, script: Box<Script>) -> (Arc<Model>, Settings) {
    let m = Arc::new(Model {
        script,
        pause,
        asked: Mutex::default(),
        count: AtomicUsize::new(0),
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    let app = Router::new()
        .route("/v1/chat/completions", post(answer))
        .with_state(m.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    let set = |s: &str| Some(s.to_string());
    let settings = Settings::new(Some(url), set("test/model"), set(KEY), Auth::Bifrost);
    let mut settings = settings.unwrap().unwrap();
    settings.speech = set("test/ears");
    (m, settings)
}

struct Ai {
    h: House,
    m: Arc<Model>,
    chats: PathBuf,
}

const LIMITS: Limits = Limits {
    asks: 8,
    tokens: 100_000,
    time: Duration::from_secs(60),
    pause: Duration::from_millis(5),
};

async fn with(
    source: &str,
    limits: Limits,
    script: impl Fn(&Value, usize) -> Say + Send + Sync + 'static,
) -> Ai {
    with_slow(source, limits, Duration::ZERO, script).await
}

/// With a Miniserver that takes its time.
async fn with_slow(
    source: &str,
    limits: Limits,
    slow: Duration,
    script: impl Fn(&Value, usize) -> Say + Send + Sync + 'static,
) -> Ai {
    let (m, settings) = model(Duration::ZERO, Box::new(script)).await;
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path(), source);
    let chats = dir.path().join("chats");
    let ai = Assistant::new(settings, chats.clone(), limits).unwrap();
    let h = house_at("127.0.0.1:0", slow, dir, file, None, Some(ai)).await;
    Ai { h, m, chats }
}

/// The steps of a script, one after the other.
fn steps(list: Vec<Say>) -> impl Fn(&Value, usize) -> Say + Send + Sync {
    let list: Vec<Mutex<Option<Say>>> = list.into_iter().map(|s| Mutex::new(Some(s))).collect();
    move |_, n| {
        list.get(n)
            .and_then(|s| s.lock().unwrap().take())
            .unwrap_or_else(|| text("(end of the script)"))
    }
}

impl Ai {
    async fn say(&self, text: &str) -> String {
        let (status, v) = self
            .h
            .send(
                "POST",
                "ai/chats",
                Some(json!({"text": text, "page": format!("/control/{LIGHT}")})),
            )
            .await;
        assert_eq!(status, 200, "{v}");
        v["chat"].as_str().unwrap().to_string()
    }

    /// The last message, once it is complete.
    async fn end(&self, chat: &str) -> Value {
        for _ in 0..1500 {
            let idle = self.h.get("ai").await["running"].is_null();
            let v = self.h.get(&format!("ai/chats/{chat}")).await;
            let last = v["messages"].as_array().unwrap().last().unwrap().clone();
            if idle && last["status"] != "running" {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the run does not end");
    }

    async fn run(&self, text: &str) -> (String, Value) {
        let chat = self.say(text).await;
        let end = self.end(&chat).await;
        (chat, end)
    }

    async fn draft(&self) -> String {
        let d = self.h.get("draft").await;
        d["files"]["licht.loxl"]["after"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// What the model got as the result of its last call in this request.
    fn result(&self, n: usize) -> String {
        let asked = self.m.asked.lock().unwrap();
        let last = asked[n].1["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        last["content"].as_str().unwrap().to_string()
    }

    /// Everything that the model was sent.
    fn sent(&self) -> String {
        let asked = self.m.asked.lock().unwrap();
        asked.iter().map(|a| a.1.to_string()).collect()
    }
}

fn dim(mood: &str, kelvin: u32) -> Say {
    Say::Call(
        "moods",
        json!({"light": LIGHT, "changes": [{"mood": mood, "lamps": {"2": {"kind": "white", "percent": 40, "kelvin": kelvin}}}]}),
    )
}

#[tokio::test]
async fn a_wish_becomes_a_draft_that_can_be_undone() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![
            Say::Call("house", json!({"find": "licht"})),
            Say::Call("control", json!({"id": LIGHT})),
            dim("Lesen", 2700),
            Say::Call("check", json!({})),
            text("The reading light **is warmer**, ready for review."),
        ]),
    )
    .await;
    let (chat, end) = a.run("make the reading light warmer").await;
    assert_eq!(end["status"], "done", "{end}");
    assert_eq!(
        end["parts"],
        json!([
            {"kind": "step", "text": "Looked for “licht”"},
            {"kind": "step", "text": "Looked at Licht Wohnzimmer"},
            {"kind": "step", "text": "Changed a mood of Licht Wohnzimmer"},
            {"kind": "step", "text": "Checked the changes"},
            {"kind": "text", "text": "The reading light **is warmer**, ready for review."},
        ])
    );
    let change = &end["change"];
    assert_eq!(change["can_undo"], true);
    assert_eq!(change["careful"], false);
    assert_eq!(change["changes"]["lights"][0]["moods"][0]["name"], "Lesen");
    assert!(change.get("files").is_none());
    assert!(
        a.draft()
            .await
            .contains("\"Lesen\": AQ1 on, AQ2 temp(40%, 2700K) # bright")
    );
    // only the draft: the source on disk and the Miniserver are as they were
    assert_eq!(a.h.source(), SOURCE);
    assert!(a.h.ms.uploaded.lock().unwrap().is_none());

    // what the model saw
    let first = a.m.asked.lock().unwrap()[0].clone();
    assert_eq!(first.0["x-bf-vk"], KEY);
    assert!(!first.0.contains_key("authorization"));
    let system = first.1["messages"][0]["content"].as_str().unwrap();
    assert!(
        system.contains("looking at \"Licht Wohnzimmer\""),
        "{system}"
    );
    assert!(a.result(1).contains("mood: Lesen"), "{}", a.result(1));
    let looked = a.result(2);
    assert!(looked.contains("2 \"LED-Streifen\" full"), "{looked}");
    assert!(looked.contains("Source: licht.loxl"), "{looked}");
    assert!(a.result(4).contains("+\t\"Lesen\""), "{}", a.result(4));
    assert!(!a.sent().contains(KEY));

    // a second message goes on from the first
    *a.m.asked.lock().unwrap() = Vec::new();
    let body = json!({"chat": chat, "text": "thanks"});
    assert_eq!(a.h.send("POST", "ai/chats", Some(body)).await.0, 200);
    a.end(&chat).await;
    let sent = a.sent();
    assert!(
        sent.contains("make the reading light warmer")
            && sent.contains("You changed, not applied yet: "),
        "{sent}"
    );

    let undo = format!("ai/chats/{chat}/undo/1");
    assert_eq!(a.h.send("POST", &undo, None).await.0, 200);
    assert_eq!(a.h.get("draft").await["files"], json!({}));
    let v = a.h.get(&format!("ai/chats/{chat}")).await;
    assert_eq!(v["messages"][1]["change"]["undone"], true);
    assert_eq!(a.h.send("POST", &undo, None).await.0, 422);

    let list = a.h.get("ai").await;
    assert_eq!(list["chats"][0]["title"], "make the reading light warmer");
    assert!(a.chats.join(format!("{chat}.json")).exists());
    assert_eq!(
        a.h.send("DELETE", &format!("ai/chats/{chat}"), None)
            .await
            .0,
        200
    );
    assert!(!a.chats.join(format!("{chat}.json")).exists());
    assert_eq!(
        a.h.send("GET", &format!("ai/chats/{chat}"), None).await.0,
        404
    );
}

#[tokio::test]
async fn the_model_knows_which_block_the_user_looks_at() {
    let a = with(SOURCE, LIMITS, steps(vec![text("It is a light.")])).await;
    let body = json!({"text": "what is this?", "page": "/source/licht.loxl", "about": LIGHT});
    let (status, v) = a.h.send("POST", "ai/chats", Some(body)).await;
    assert_eq!(status, 200, "{v}");
    a.end(v["chat"].as_str().unwrap()).await;
    let first = a.m.asked.lock().unwrap()[0].clone();
    let system = first.1["messages"][0]["content"].as_str().unwrap();
    let seen = "looking at \"Licht Wohnzimmer\"";
    assert!(system.contains(seen), "{system}");
    assert!(system.contains("the source file \"licht.loxl\""));
}

#[tokio::test]
async fn speech_becomes_text() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![text(" Mach es wärmer.\n"), text("[silence]")]),
    )
    .await;
    let send = |sound: &'static [u8]| {
        let url = format!("{}ai/speech", a.h.url);
        async move {
            let r = reqwest::Client::new().post(url).body(sound).send().await;
            let r = r.unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    assert_eq!(a.h.get("ai").await["speech"], true);
    assert_eq!(send(b"RIFF....").await.1["text"], "Mach es wärmer.");
    assert_eq!(send(b"RIFF....").await.1["text"], "");
    assert_eq!(send(b"MP3").await.0, 422);
    let asked = a.m.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    let (_, body) = &asked[0];
    assert_eq!(body["model"], "test/ears");
    assert!(body.get("tools").is_none());
    let sound = &body["messages"][1]["content"][0]["input_audio"];
    assert_eq!(sound, &json!({"data": "UklGRi4uLi4=", "format": "wav"}));
    let names = body["messages"][0]["content"].as_str().unwrap();
    assert!(names.contains("Licht Wohnzimmer"), "{names}");
}

/// Keeps the spans.
#[derive(Debug, Clone, Default)]
struct Spans(Arc<Mutex<Vec<opentelemetry_sdk::trace::SpanData>>>);

impl opentelemetry_sdk::trace::SpanExporter for Spans {
    async fn export(
        &self,
        batch: Vec<opentelemetry_sdk::trace::SpanData>,
    ) -> opentelemetry_sdk::error::OTelSdkResult {
        self.0.lock().unwrap().extend(batch);
        Ok(())
    }
}

impl Spans {
    async fn house(&self, content: bool, source: &str, script: Vec<Say>) -> Ai {
        let (m, settings) = model(Duration::ZERO, Box::new(steps(script))).await;
        let dir = tempfile::tempdir().unwrap();
        let file = project(dir.path(), source);
        let chats = dir.path().join("chats");
        let ai = Assistant::new(settings, chats.clone(), LIMITS).unwrap();
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_simple_exporter(self.clone());
        let trace = super::super::trace::Tracing::with(provider, content);
        let h = house_traced(
            "127.0.0.1:0",
            Duration::ZERO,
            dir,
            file,
            None,
            Some(ai),
            trace,
        )
        .await;
        Ai { h, m, chats }
    }

    /// What they say: everything but random ids and times, which can contain
    /// any number.
    fn words(&self) -> String {
        let all = self.0.lock().unwrap();
        let mut out = String::new();
        for s in all.iter() {
            out.push_str(&format!("{} {:?}\n", s.name, s.status));
            for e in s.events.iter() {
                out.push_str(&format!("{} {:?}\n", e.name, e.attributes));
            }
            for a in &s.attributes {
                if a.key.as_str() != "session.id" {
                    out.push_str(&format!("{}: {}\n", a.key, a.value));
                }
            }
        }
        out
    }

    fn all(&self, name: &str) -> Vec<opentelemetry_sdk::trace::SpanData> {
        let all = self.0.lock().unwrap();
        all.iter().filter(|s| s.name == name).cloned().collect()
    }
}

fn attribute(s: &opentelemetry_sdk::trace::SpanData, key: &str) -> String {
    let a = s.attributes.iter().find(|a| a.key.as_str() == key);
    a.map(|a| a.value.to_string()).unwrap_or_default()
}

fn wish() -> Vec<Say> {
    vec![
        Say::Call("house", json!({"find": "licht"})),
        Say::Call("nonsense", json!({"x": 1})),
        dim("Viel Licht", 2700),
        text("Wärmer."),
    ]
}

#[tokio::test]
async fn a_run_is_traced() {
    use opentelemetry::trace::Status;
    let spans = Spans::default();
    let a = spans.house(true, SOURCE, wish()).await;
    let (chat, _) = a.run("Mach es wärmer").await;
    let turn = &spans.all("agent.turn")[0];
    assert_eq!(turn.status, Status::Ok);
    for (key, is) in [
        ("openinference.span.kind", "AGENT"),
        ("session.id", chat.as_str()),
        ("input.value", "Mach es wärmer"),
        ("output.value", "Wärmer."),
        ("llm_calls", "4"),
        ("tool_calls", "3"),
        ("files_changed", "1"),
    ] {
        assert_eq!(attribute(turn, key), is, "{key}");
    }
    let asks = spans.all("llm.chat");
    assert_eq!(asks.len(), 4);
    for s in asks.iter().chain(&spans.all("tool.call")) {
        assert_eq!(s.parent_span_id, turn.span_context.span_id());
    }
    assert_eq!(attribute(&asks[0], "llm.token_count.prompt"), "90");
    assert_eq!(attribute(&asks[0], "llm.model_name"), "model");
    let said = attribute(&asks[3], "llm.output_messages.0.message.content");
    assert_eq!(said, "Wärmer.");
    let role = attribute(&asks[0], "llm.input_messages.1.message.role");
    assert_eq!(role, "user");
    let tools = spans.all("tool.call");
    assert_eq!(attribute(&tools[0], "tool.name"), "house");
    assert_eq!(attribute(&tools[1], "tool.name"), "");
    assert!(matches!(tools[1].status, Status::Error { .. }));
    assert!(!spans.words().contains(KEY));
}

#[tokio::test]
async fn traces_without_content_say_nothing() {
    let spans = Spans::default();
    let a = spans.house(false, SOURCE, wish()).await;
    a.run("Mach es wärmer").await;
    assert_eq!(spans.all("llm.chat").len(), 4);
    let all = spans.words();
    for word in ["wärmer", "Wärmer", "Licht", "nonsense", "2700", LIGHT] {
        assert!(!all.contains(word), "{word}");
    }
    assert!(all.contains("tool failed"));
}

#[tokio::test]
async fn a_failed_run_is_traced() {
    let spans = Spans::default();
    let a = spans.house(false, SOURCE, vec![Say::Status(401)]).await;
    a.run("Hallo").await;
    let turn = &spans.all("agent.turn")[0];
    assert_eq!(attribute(turn, "error.kind"), "assistant failed");
    let ask = &spans.all("llm.chat")[0];
    assert_eq!(attribute(ask, "error.kind"), "AI service");
}

#[tokio::test]
async fn an_undo_keeps_what_came_after() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![
            dim("Viel Licht", 2700),
            text("Done."),
            text("Nothing to do."),
        ]),
    )
    .await;
    let (chat, _) = a.run("warmer").await;
    let mut m = a.h.moods().await;
    m[3]["name"] = json!("Film");
    assert_eq!(a.h.put(&m).await.0, 200);
    let (status, e) =
        a.h.send("POST", &format!("ai/chats/{chat}/undo/1"), None)
            .await;
    assert_eq!(status, 200, "{e}");
    let d = a.draft().await;
    assert!(
        d.contains("\"Film\" was \"Kino\"") && !d.contains("2700K"),
        "{d}"
    );

    // a saved change is undone on Changes
    let b = with(
        SOURCE,
        LIMITS,
        steps(vec![dim("Kino", 2700), text("Done.")]),
    )
    .await;
    let (chat, _) = b.run("warmer").await;
    assert_eq!(b.h.send("POST", "save", None).await.0, 200);
    assert_eq!(b.h.saved().await["error"], Value::Null);
    let v = b.h.get(&format!("ai/chats/{chat}")).await;
    assert_eq!(v["messages"][1]["change"]["can_undo"], false);
    assert_eq!(
        b.h.send("POST", &format!("ai/chats/{chat}/undo/1"), None)
            .await
            .0,
        422
    );
}

#[tokio::test]
async fn an_edit_that_does_not_compile_goes_back_to_the_model() {
    let edit = |old: &str, new: &str| {
        Say::Call(
            "edit",
            json!({"file": "licht.loxl", "old": old, "new": new}),
        )
    };
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![
            edit("licht.moods = abend", "licht.moods = abends"),
            text("Done!"),
            edit("licht.moods = abends", "licht.moods = abend"),
            edit("\"Kino\": AQ2 rgb(0, 0, 15)", "\"Kino\": AQ2 rgb(0, 0, 20)"),
            text("Now it works."),
        ]),
    )
    .await;
    let (_, end) = a.run("a brighter Kino").await;
    assert_eq!(end["status"], "done", "{end}");
    assert!(a.result(1).contains("does not compile"), "{}", a.result(1));
    assert!(a.result(2).contains("do not compile"), "{}", a.result(2));
    assert!(a.draft().await.contains("rgb(0, 0, 20)"));

    // one that stays broken leaves the draft alone
    let b = with(SOURCE, LIMITS, move |_, n| {
        if n == 0 {
            edit("licht.moods = abend", "licht.moods = abends")
        } else {
            text("Done!")
        }
    })
    .await;
    let mut m = b.h.moods().await;
    m[1]["name"] = json!("Buch");
    b.h.put(&m).await;
    let before = b.draft().await;
    let (_, end) = b.run("x").await;
    assert_eq!(end["status"], "failed");
    assert_eq!(
        end["note"],
        "The assistant could not make it work. Nothing was changed."
    );
    assert_eq!(b.draft().await, before);
    // and the draft is free again
    assert_eq!(b.h.put(&b.h.moods().await).await.0, 200);
}

#[tokio::test]
async fn it_does_not_run_forever() {
    let a = with(SOURCE, LIMITS, |_, n| {
        if n == 0 {
            dim("Lesen", 2700)
        } else {
            Say::Call("house", json!({}))
        }
    })
    .await;
    let (_, end) = a.run("x").await;
    assert_eq!(end["status"], "failed");
    assert!(end["note"].as_str().unwrap().contains("too long"), "{end}");
    assert_eq!(a.m.count.load(Ordering::SeqCst), LIMITS.asks);
    assert_eq!(a.draft().await, "");

    let limits = Limits {
        tokens: 150,
        ..LIMITS
    };
    let b = with(SOURCE, limits, |_, _| Say::Call("house", json!({}))).await;
    let (_, end) = b.run("x").await;
    assert!(end["note"].as_str().unwrap().contains("expensive"), "{end}");

    let limits = Limits {
        time: Duration::from_millis(400),
        ..LIMITS
    };
    let c = with(SOURCE, limits, |_, _| Say::Hang).await;
    let (_, end) = c.run("x").await;
    assert!(
        end["note"].as_str().unwrap().contains("took too long"),
        "{end}"
    );
}

#[tokio::test]
async fn it_can_be_stopped() {
    let a = with(SOURCE, LIMITS, |_, n| {
        if n == 0 {
            dim("Lesen", 2700)
        } else {
            Say::Hang
        }
    })
    .await;
    let chat = a.say("x").await;
    while a.m.count.load(Ordering::SeqCst) < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // one at a time, and the draft is taken
    assert_eq!(
        a.h.send("POST", "ai/chats", Some(json!({"text": "y"})))
            .await
            .0,
        409
    );
    assert_eq!(
        a.h.send("DELETE", &format!("ai/chats/{chat}"), None)
            .await
            .0,
        409
    );
    assert_eq!(a.h.put(&[]).await.0, 409);
    assert_eq!(a.h.send("POST", "save", None).await.0, 409);
    assert_eq!(a.h.send("POST", "ai/stop", None).await.0, 200);
    let end = a.end(&chat).await;
    assert_eq!(end["status"], "stopped");
    assert_eq!(a.draft().await, "");
    let moods = a.h.moods().await;
    assert_eq!(a.h.put(&moods).await.0, 200);
}

#[tokio::test]
async fn switches_harmless_things_at_once() {
    let (door, secured, listless) = ("0a-1", "0a-2", "0a-3");
    let mut st = structure();
    st["cats"] = json!({"k": {"name": "Zutritt", "image": "IconsFilled/door-open.svg"}});
    st["controls"][LIGHT]["subControls"] =
        json!({format!("{LIGHT}/AI1"): {"name": "Lampe", "type": "Dimmer", "states": {}}});
    for (id, more) in [
        (
            door,
            json!({"name": "Summer", "type": "Pushbutton", "cat": "k"}),
        ),
        (
            secured,
            json!({"name": "Geheim", "type": "Switch", "isSecured": true}),
        ),
        (listless, json!({"name": "Haustür", "type": "Switch"})),
    ] {
        st["controls"][id] = more;
    }
    let light = |v: Value| Say::Call("switch", v);
    let (m, settings) = model(
        Duration::ZERO,
        Box::new(steps(vec![
            light(json!({"id": "licht wohnzimmer", "action": "mood", "value": "Lesen"})),
            light(json!({"id": LIGHT, "lamp": "Lampe", "action": "brightness", "value": 40})),
            light(json!({"id": door, "action": "press"})),
            light(json!({"id": secured, "action": "on"})),
            light(json!({"id": listless, "action": "on"})),
            Say::Status(401),
        ])),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path(), SOURCE);
    let chats = dir.path().join("chats");
    let ai = Assistant::new(settings, chats.clone(), LIMITS).unwrap();
    let h = house_at("127.0.0.1:0", Duration::ZERO, dir, file, Some(st), Some(ai)).await;
    let a = Ai { h, m, chats };
    let (_, end) = a.run("dim the light").await;
    assert_eq!(
        *a.h.ms.commands.lock().unwrap(),
        [format!("{LIGHT}/changeTo/1"), format!("{LIGHT}/AI1/40")]
    );
    assert_eq!(
        end["parts"],
        json!([
            {"kind": "step", "text": "Switched Licht Wohnzimmer: mood Lesen"},
            {"kind": "step", "text": "Switched Licht Wohnzimmer, Lampe: brightness 40"},
        ])
    );
    assert!(a.result(1).contains("now: mood: Lesen"), "{}", a.result(1));
    for n in 3..=5 {
        assert!(a.result(n).contains("in the Loxone app"), "{}", a.result(n));
    }
    // it failed, but not without a trace
    let note = end["note"].as_str().unwrap();
    assert!(note.contains("What was switched stays"), "{note}");
    assert_eq!(a.draft().await, "");
}

#[tokio::test]
async fn a_broken_connection_is_tried_again() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![Say::Broken, Say::Status(503), text("Here I am.")]),
    )
    .await;
    let (_, end) = a.run("x").await;
    assert_eq!(
        end["parts"],
        json!([{"kind": "text", "text": "Here I am."}])
    );

    let b = with(SOURCE, LIMITS, |_, _| Say::Broken).await;
    let (_, end) = b.run("x").await;
    assert_eq!(
        end["note"],
        "The connection to the AI service broke. Nothing was changed."
    );

    for (status, why) in [
        (401, "refused the key"),
        (429, "busy"),
        (400, "refused the request"),
    ] {
        let c = with(SOURCE, LIMITS, move |_, _| Say::Status(status)).await;
        let (_, end) = c.run("x").await;
        let note = end["note"].as_str().unwrap();
        assert!(note.contains(why), "{note}");
        assert!(!note.contains(KEY), "{note}");
    }
}

#[tokio::test]
async fn nonsense_from_the_model_is_answered() {
    let a = with(
        SOURCE,
        Limits { asks: 20, ..LIMITS },
        steps(vec![
            Say::Raw("edit", "{\"file\": "),
            Say::Raw("edit", "[1]"),
            Say::Call("edit", json!({"file": "licht.loxl"})),
            Say::Call("save", json!({})),
            Say::Raw("house", ""),
            Say::Call("read", json!({"file": "../lox.toml"})),
            Say::Call("read", json!({"file": "/etc/passwd"})),
            Say::Call("edit", json!({"file": "../lox.toml", "old": "base", "new": "x"})),
            Say::Call("edit", json!({"file": "licht.loxl", "old": "page \"Licht Wohnzimmer\"", "new": "page \"Licht Wohnzimmer\"\nx = Program(Code: file( \"../lox.toml\"))"})),
            Say::Call("read", json!({"file": "licht.loxl", "from": 9999, "to": 1})),
            text("I give up."),
        ]),
    )
    .await;
    let (_, end) = a.run("x").await;
    assert_eq!(end["status"], "done", "{end}");
    for (n, why) in [
        (1, "not valid JSON"),
        (2, "Wrong arguments"),
        (3, "missing field"),
        (4, "There is no tool save"),
        (5, "Wohnzimmer: 1 things"),
        (6, "There is no file"),
        (7, "There is no file"),
        (8, "There is no file"),
        (9, "cannot load files"),
        (10, "lines 13 to 13 of 13"),
    ] {
        assert!(a.result(n).contains(why), "{n}: {}", a.result(n));
    }
    assert_eq!(a.draft().await, "");
    assert!(!a.sent().contains("root:"));
}

#[tokio::test]
async fn secrets_stay_at_home() {
    let source = format!(
        "{SOURCE}\nlet hue_key = \"q8Zk2LmN4pR7tV9xB3dF\"\n# the alarm code is 4711\naccess family\n\tuser \"gertrud\": \"Always\"\nend\n"
    );
    let spans = Spans::default();
    let a = spans
        .house(
            true,
            &source,
            vec![
                Say::Call("read", json!({"file": "licht.loxl"})),
                Say::Call("search", json!({"text": "gertrud"})),
                Say::Call("search", json!({"text": "q8Zk"})),
                Say::Call(
                    "edit",
                    json!({"file": "licht.loxl", "old": "let hue_key", "new": "let x"}),
                ),
                Say::Call(
                    "edit",
                    json!({"file": "licht.loxl", "old": "rgb(0, 0, 15)", "new": "rgb(0, 0, 16)"}),
                ),
                Say::Call("check", json!({})),
                text("Done."),
            ],
        )
        .await;
    let (_, end) = a.run("what is q8Zk2LmN4pR7tV9xB3dF?").await;
    let sent = a.sent();
    let traced = spans.words();
    assert!(traced.contains("⟦hidden⟧"));
    for secret in ["q8Zk2LmN4pR7tV9xB3dF", "4711"] {
        assert!(!traced.contains(secret), "{secret} in a trace");
    }
    for secret in [
        "q8Zk2LmN4pR7tV9xB3dF",
        "4711",
        "gertrud\\\": ",
        "Always\\\"\nend",
    ] {
        assert!(!sent.contains(secret), "{secret}");
    }
    assert!(
        a.result(1).contains("let hue_key = \"⟦hidden⟧\""),
        "{}",
        a.result(1)
    );
    assert_eq!(a.result(2), "Nothing found.");
    assert_eq!(a.result(3), "Nothing found.");
    assert!(
        a.result(4).contains("loxli hides this part"),
        "{}",
        a.result(4)
    );
    // editing around them keeps them, whether or not it compiles
    let _ = end;
}

#[tokio::test]
async fn the_house_itself_is_out_of_reach() {
    let source = format!(
        "{SOURCE}\nextern haus = Document(uuid: \"15ea0aa3-0372-39b9-ffffed57184a04d2\")\n"
    );
    let a = with(&source, LIMITS, |_, n| {
        if n == 0 {
            Say::Call(
                "edit",
                json!({"file": "licht.loxl", "old": "extern haus =", "new": "haus.Altitude = 500\nextern haus ="}),
            )
        } else {
            text("Done.")
        }
    })
    .await;
    let (_, end) = a.run("x").await;
    assert_eq!(end["status"], "failed", "{end}");
    assert!(
        a.result(1).contains("settings of the house"),
        "{}",
        a.result(1)
    );
    assert_eq!(a.draft().await, "");
}

#[tokio::test]
async fn a_save_comes_first() {
    let a = with_slow(
        SOURCE,
        LIMITS,
        Duration::from_secs(1),
        steps(vec![dim("Lesen", 2700), text("Cannot now.")]),
    )
    .await;
    let mut m = a.h.moods().await;
    m[1]["name"] = json!("Buch");
    a.h.put(&m).await;
    assert_eq!(a.h.send("POST", "save", None).await.0, 200);
    let (_, end) = a.run("x").await;
    assert_eq!(end["change"], Value::Null, "{end}");
    assert!(a.result(1).contains("loxli is saving"), "{}", a.result(1));
    assert_eq!(a.h.saved().await["error"], Value::Null);
}

#[tokio::test]
async fn without_a_key_there_is_no_assistant() {
    let h = start().await;
    assert_eq!(h.get("ai").await, json!({"on": false}));
    let (status, _) = h.send("POST", "ai/chats", Some(json!({"text": "x"}))).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn delicate_changes_need_a_confirmation_to_be_saved() {
    // a block named after a door, in the program of the house
    let door = "\nauf = Monoflop(\"Haustür öffnen\", Time: 2s)\n";
    let a = with(
        &format!("{SOURCE}{door}"),
        LIMITS,
        steps(vec![
            Say::Call(
                "edit",
                json!({"file": "licht.loxl", "old": "Time: 2s", "new": "Time: 9s"}),
            ),
            text("Done."),
        ]),
    )
    .await;
    let (_, end) = a.run("x").await;
    assert_eq!(end["change"]["careful"], true, "{end}");
    let (status, e) = a.h.send("POST", "save", None).await;
    assert_eq!(
        (status, &e["error"]),
        (422, &json!("This needs a confirmation."))
    );
    let (status, _) =
        a.h.send("POST", "save", Some(json!({"confirmed": true})))
            .await;
    assert_eq!(status, 200);
    a.h.saved().await;
}

#[tokio::test]
async fn it_changes_a_key_a_blind_and_a_rule() {
    let (m, settings) = model(
        Duration::ZERO,
        Box::new(steps(vec![
            Say::Call("keys", json!({"room": "Wohnzimmer"})),
            Say::Call("key", json!({"key": KEY4, "add": [{"target": "Leselampe", "action": "nonsense"}]})),
            Say::Call("key", json!({"key": KEY4, "add": [{"target": "Leselampe", "action": "on"}]})),
            Say::Call("settings", json!({"id": "Rollo Süd"})),
            Say::Call("settings", json!({"id": "Rollo Süd", "changes": [{"key": "AutoShadeEnd", "value": 2, "all": true}]})),
            Say::Call("rules", json!({"find": "rollo"})),
            Say::Call("rule", json!({"id": "abends", "active": false})),
            Say::Call("rule", json!({"title": "⟦hidden⟧", "groups": [], "then": []})),
            Say::Call("rule", json!({"id": "nope", "active": false})),
            Say::Call("rule", json!({"title": "Licht aus", "groups": [[{"kind": "time", "at": 1380}]], "then": [{"kind": "control", "target": LIGHT, "command": "reset"}]})),
            text("Ready."),
        ])),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let chats = dir.path().join("chats");
    let limits = Limits { asks: 20, ..LIMITS };
    let ai = Assistant::new(settings, chats.clone(), limits).unwrap();
    let h = full_at("127.0.0.1:0", Duration::ZERO, dir, Some(ai)).await;
    let a = Ai { h, m, chats };
    let (_, end) = a.run("x").await;
    assert_eq!(end["status"], "done", "{end}");
    for (n, what) in [
        (1, KEY4),
        (2, "but: on"),
        (3, "Now: Leselampe, on"),
        (4, "2 share it"),
        (5, "When the sun is gone: "),
        (6, "\"id\":\"abends\""),
        (6, "fulldown"),
        (7, "Switched off"),
        (8, "loxli hides this part"),
        (9, "no such rule"),
        (10, "At 23:00"),
    ] {
        let r = a.result(n).to_lowercase();
        assert!(r.contains(&what.to_lowercase()), "{n}: {}", a.result(n));
    }
    let groups = end["change"]["changes"]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 5, "{end}");
    assert_eq!(end["change"]["changes"]["other"], json!([]));
    assert!(a.h.ms.uploaded.lock().unwrap().is_none());
}

const C: &str = "int a = 1;\nchar *k = \"old secret one\"; // file(\"other\")\n";

/// A house with a C program.
async fn with_program(list: Vec<Say>) -> Ai {
    let source = format!("{SOURCE}\nprog = Code16(\"Prog\", Code: file(\"prog.c\"))\n");
    let a = with(&source, Limits { asks: 20, ..LIMITS }, steps(list)).await;
    std::fs::write(a.h.root.join("pages/prog.c"), C).unwrap();
    a
}

#[tokio::test]
async fn a_drafted_c_program_stays_as_the_user_wrote_it() {
    let drafted = C
        .replace("a = 1", "a = 2")
        .replace("old secret one", "new secret two");
    let a = with_program(vec![
        Say::Call("read", json!({"file": "prog.c"})),
        Say::Call("search", json!({"text": "secret"})),
        Say::Call(
            "edit",
            json!({"file": "prog.c", "old": "a = 2", "new": "a = 3"}),
        ),
        Say::Call(
            "edit",
            json!({"file": "licht.loxl", "old": "file(\"prog.c\")", "new": "file(\"other\")"}),
        ),
        dim("Lesen", 2700),
        Say::Call("check", json!({})),
        text("Done."),
    ])
    .await;
    let (status, v) = a.h.edit("prog.c", C, &drafted).await;
    assert_eq!(status, 200, "{v}");
    let (chat, end) = a.run("x").await;
    // the draft, not the disk, and no texts
    assert!(a.result(1).contains("int a = 2;"), "{}", a.result(1));
    assert_eq!(a.result(2), "Nothing found.");
    assert!(a.result(3).contains("only change .loxl"), "{}", a.result(3));
    assert!(a.result(4).contains("cannot load"), "{}", a.result(4));
    for secret in ["old secret one", "new secret two"] {
        assert!(!a.sent().contains(secret), "{secret}");
    }
    assert_eq!(end["status"], "done", "{end}");
    let d = a.h.get("draft").await;
    assert_eq!(d["files"]["prog.c"]["after"], drafted);
    assert!(a.draft().await.contains("2700"), "{d}");
    // undo takes back the assistant's part only
    let (status, v) =
        a.h.send("POST", &format!("ai/chats/{chat}/undo/1"), None)
            .await;
    assert_eq!(status, 200, "{v}");
    let files = a.h.get("draft").await["files"].clone();
    assert_eq!(files.as_object().unwrap().len(), 1, "{files}");
    assert_eq!(files["prog.c"]["after"], drafted);
}

#[tokio::test]
async fn a_mistake_of_the_user_comes_first() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![dim("Lesen", 2700), text("Fix it.")]),
    )
    .await;
    let broken = format!("{SOURCE}x = Nott()\n");
    assert_eq!(a.h.edit("licht.loxl", SOURCE, &broken).await.0, 200);
    let (_, end) = a.run("x").await;
    assert!(a.result(1).contains("have a mistake"), "{}", a.result(1));
    assert_eq!(end["status"], "done", "{end}");
    assert_eq!(a.draft().await, broken);
    // the editor can go on
    assert_eq!(a.h.edit("licht.loxl", &broken, SOURCE).await.0, 200);
}

// ── The demo ──────────────────────────────────────────────────────────────────

/// The project of `LOX_DEMO_PROJECT`, copied. Nothing writes to the original.
fn copy(from: &FsPath, to: &FsPath) -> (PathBuf, Option<Value>) {
    fn tree(from: &FsPath, to: &FsPath) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let to = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                tree(&e.path(), &to);
            } else if e.file_type().unwrap().is_file() {
                std::fs::copy(e.path(), to).unwrap();
            }
        }
    }
    let from = std::fs::canonicalize(from).unwrap();
    let p = Project::load(&from).unwrap();
    let root = to.join("house");
    let place = |f: &FsPath| {
        let f = std::fs::canonicalize(f).unwrap();
        root.join(f.strip_prefix(&from).expect("outside the project"))
    };
    for f in [&p.base, &p.lock, &p.module, &from.join("lox.toml")] {
        if f.is_dir() {
            tree(f, &place(f));
        } else if f.exists() {
            let to = place(f);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(f, to).unwrap();
        }
    }
    // the app's view of the house is in the newest backup
    let mut zips: Vec<PathBuf> = std::fs::read_dir(p.base.parent().unwrap())
        .unwrap()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "zip"))
        .collect();
    zips.sort();
    let structure = zips.iter().rev().find_map(|z| {
        let mut z = zip::ZipArchive::new(std::fs::File::open(z).ok()?).ok()?;
        let text = std::io::read_to_string(z.by_name("LoxAPP3.json").ok()?).ok()?;
        // Loxone Config marks UUIDs
        serde_json::from_str(&text.replace("\"U:", "\"")).ok()
    });
    (root.join("lox.toml"), structure)
}

/// The house of the demo, if it is to have an assistant: `LOX_DEMO=ai` for one
/// that follows a script, `LOX_WEB_AI_*` for a real one, `LOX_DEMO_PROJECT` for
/// another house, `LOX_DEMO_HOUSE=en` for the house in English.
pub async fn demo(listen: &str) -> Option<House> {
    let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    let auth = match var("LOX_WEB_AI_AUTH").as_deref() {
        Some("bearer") => Auth::Bearer,
        _ => Auth::Bifrost,
    };
    let real = Settings::new(
        var("LOX_WEB_AI_URL"),
        var("LOX_WEB_AI_MODEL"),
        var("LOX_WEB_AI_KEY"),
        auth,
    )
    .unwrap();
    let from = var("LOX_DEMO_PROJECT");
    let settings = match real {
        Some(s) => Some(Settings {
            speech: var("LOX_WEB_AI_SPEECH_MODEL"),
            ..s
        }),
        None if var("LOX_DEMO").as_deref() == Some("ai") => {
            Some(model(Duration::from_millis(60), Box::new(scripted)).await.1)
        }
        None => None,
    };
    let english = var("LOX_DEMO_HOUSE").as_deref() == Some("en");
    if settings.is_none() && from.is_none() && !english {
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    if english {
        let chats = dir.path().join("chats");
        let ai = settings.map(|s| Assistant::new(s, chats, Limits::default()).unwrap());
        return Some(super::english::house(listen, dir, ai).await);
    }
    let (file, structure) = match from {
        Some(p) => copy(FsPath::new(&p), dir.path()),
        None => (project(dir.path(), SOURCE), None),
    };
    let root = file.parent().unwrap();
    if !root.join(".git").exists() {
        git(root, &["init", "-q"]);
    }
    let chats = dir.path().join("chats");
    let ai = settings.map(|s| Assistant::new(s, chats, Limits::default()).unwrap());
    Some(house_at(listen, Duration::from_secs(1), dir, file, structure, ai).await)
}

/// What the demo's model does. It depends on the words of the user.
fn scripted(req: &Value, _: usize) -> Say {
    let messages = req["messages"].as_array().unwrap();
    let user = messages.iter().rposition(|m| m["role"] == "user").unwrap();
    let wish = messages[user]["content"].as_str().unwrap().to_lowercase();
    let done = messages[user..]
        .iter()
        .filter(|m| m["role"] == "tool")
        .count();
    let look = || Say::Call("control", json!({"id": LIGHT}));
    // the words of the house: German, or English with `LOX_DEMO_HOUSE=en`
    let (find, evening, cosy, strip) = match std::env::var("LOX_DEMO_HOUSE").as_deref() {
        Ok("en") => ("light", "Evening", "Cosy", "LED strip"),
        _ => ("licht", "Abendlicht", "Gemütlich", "LED strip"),
    };
    if wish.contains("forever") {
        return Say::Hang;
    }
    if wish.contains("broken") {
        return Say::Status(503);
    }
    if wish.contains("warm") {
        return match done {
            0 => Say::Call("house", json!({"find": find})),
            1 => look(),
            2 => Say::Call(
                "moods",
                json!({"light": LIGHT, "changes": [
                    {"mood": evening, "lamps": {"2": {"kind": "white", "percent": 40, "kelvin": 2700}}},
                    {"mood": cosy, "lamps": {"2": {"kind": "white", "percent": 20, "kelvin": 2200}}},
                ]}),
            ),
            3 => Say::Call("check", json!({})),
            _ => text(&format!(
                "**{evening}** is now a warm white at 40%. I also added a mood for late evenings:\n\n- **{cosy}**: the {strip} at 20%, very warm\n\nBoth are ready for you to review.",
            )),
        };
    }
    if wish.contains("door") {
        return match done {
            0 => Say::Call(
                "edit",
                json!({"file": "licht.loxl", "old": "licht.moods = abend", "new": "licht.moods = abend\n\nauf = Monoflop(\"Haustür öffnen\", Time: 3s)"}),
            ),
            _ => text("The door opener now stays on for **3 seconds**."),
        };
    }
    match done {
        0 => look(),
        _ => text(
            "It has four moods: **Viel Licht**, **Lesen**, **Abendlicht** and **Kino**. *Lesen* is on now.\n\n1. Tap a mood to change it\n2. Or tell me what you would like",
        ),
    }
}

/// Wait until the Miniserver has it.
async fn applied(a: &Ai, chat: &str, n: usize) -> Value {
    let s = a.h.saved().await;
    assert_eq!(s["error"], Value::Null, "{s}");
    let v = a.h.get(&format!("ai/chats/{chat}")).await;
    v["messages"][n]["change"].clone()
}

impl Ai {
    fn untouched(&self) -> bool {
        self.h.ms.uploaded.lock().unwrap().is_none()
    }

    async fn more(&self, chat: &str, text: &str, at_once: bool) -> Value {
        let body = json!({"chat": chat, "text": text, "at_once": at_once});
        assert_eq!(self.h.send("POST", "ai/chats", Some(body)).await.0, 200);
        self.end(chat).await
    }

    async fn at_once(&self, text: &str) -> (String, Value) {
        let body = json!({"text": text, "at_once": true});
        let (status, v) = self.h.send("POST", "ai/chats", Some(body)).await;
        assert_eq!(status, 200, "{v}");
        let chat = v["chat"].as_str().unwrap().to_string();
        let end = self.end(&chat).await;
        (chat, end)
    }
}

#[tokio::test]
async fn a_change_is_applied_and_undone_in_the_chat() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![dim("Lesen", 2700), text("Warmer.")]),
    )
    .await;
    let (chat, _) = a.run("warmer").await;
    assert!(a.untouched());
    let files = a.h.get(&format!("ai/chats/{chat}/source/1")).await;
    assert_eq!(files["licht.loxl"]["before"], SOURCE);
    let (status, v) =
        a.h.send("POST", &format!("ai/chats/{chat}/apply"), None)
            .await;
    assert_eq!((status, &v["ok"]), (200, &json!(true)), "{v}");
    let c = applied(&a, &chat, 1).await;
    assert_eq!(
        (&c["applied"], &c["can_undo"]),
        (&json!(true), &json!(false))
    );
    assert!(a.h.source().contains("2700K"));

    let undo = format!("saves/{}/undo", c["commit"].as_str().unwrap());
    let (status, v) = a.h.send("POST", &undo, None).await;
    assert_eq!(status, 200, "{v}");
    let c = applied(&a, &chat, 1).await;
    assert_eq!(c["undone"], true);
    assert!(!a.h.source().contains("2700K"));
}

#[tokio::test]
async fn it_applies_a_change_when_asked_to() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![
            dim("Lesen", 2700),
            text("Warmer."),
            Say::Call("apply", json!({})),
            text("On it."),
        ]),
    )
    .await;
    let (chat, _) = a.run("warmer").await;
    assert!(a.untouched());
    let end = a.more(&chat, "yes, apply it", false).await;
    assert_eq!(end["note"], Value::Null, "{end}");
    assert_eq!(applied(&a, &chat, 1).await["applied"], true);
    assert!(a.h.source().contains("2700K"));
}

#[tokio::test]
async fn apply_at_once_applies_every_change() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![
            text("Hello."),
            dim("Lesen", 2700),
            text("Warmer."),
            dim("Lesen", 4000),
            text("Colder."),
        ]),
    )
    .await;
    let (chat, _) = a.at_once("hello").await;
    assert!(a.untouched());
    a.more(&chat, "warmer", true).await;
    assert_eq!(applied(&a, &chat, 3).await["applied"], true);
    a.more(&chat, "colder", true).await;
    assert_eq!(applied(&a, &chat, 5).await["applied"], true);
    assert!(a.h.source().contains("4000K"));
}

#[tokio::test]
async fn delicate_changes_wait_for_an_ok() {
    let door = "\nauf = Monoflop(\"Haustür öffnen\", Time: 2s)\n";
    let a = with(
        &format!("{SOURCE}{door}"),
        LIMITS,
        steps(vec![
            Say::Call(
                "edit",
                json!({"file": "licht.loxl", "old": "Time: 2s", "new": "Time: 9s"}),
            ),
            Say::Call("apply", json!({})),
            text("Done."),
        ]),
    )
    .await;
    let (chat, end) = a.at_once("x").await;
    assert_eq!(end["status"], "done");
    assert!(end["note"].as_str().unwrap().contains("needs your OK"));
    let path = format!("ai/chats/{chat}/apply");
    let (_, v) = a.h.send("POST", &path, None).await;
    assert!(v["confirm"][0]["text"].as_str().unwrap().contains("doors"));
    assert!(a.untouched());
    let yes = Some(json!({"confirmed": true}));
    assert_eq!(a.h.send("POST", &path, yes).await.0, 200);
    assert_eq!(applied(&a, &chat, 1).await["applied"], true);
}

#[tokio::test]
async fn changes_of_the_user_wait_for_an_ok() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![dim("Lesen", 2700), text("Warmer.")]),
    )
    .await;
    let mut m = a.h.moods().await;
    m[2]["name"] = json!("Spät");
    assert_eq!(a.h.put(&m).await.0, 200);
    let (chat, end) = a.at_once("warmer").await;
    assert!(end["note"].as_str().unwrap().contains("needs your OK"));
    assert!(a.untouched());
    // the draft goes, and the change with it
    assert_eq!(a.h.send("DELETE", "draft", None).await.0, 200);
    let v = a.h.get(&format!("ai/chats/{chat}")).await;
    assert_eq!(v["messages"][1]["change"]["can_undo"], false);
    assert_eq!(v["messages"][1]["change"]["applied"], false);
    assert_eq!(
        a.h.send("POST", &format!("ai/chats/{chat}/apply"), None)
            .await
            .0,
        422
    );
}

#[tokio::test]
async fn a_failed_apply_keeps_the_change() {
    let a = with(
        SOURCE,
        LIMITS,
        steps(vec![dim("Lesen", 2700), text("Warmer.")]),
    )
    .await;
    // somebody is working on the files
    std::fs::write(a.h.root.join("pages/licht.loxl"), format!("{SOURCE}\n")).unwrap();
    let (chat, _) = a.at_once("warmer").await;
    assert_ne!(a.h.saved().await["error"], Value::Null);
    let v = a.h.get(&format!("ai/chats/{chat}")).await;
    let c = &v["messages"][1]["change"];
    assert_eq!(
        (&c["applied"], &c["can_undo"]),
        (&json!(false), &json!(true))
    );
    assert!(a.untouched());
}
