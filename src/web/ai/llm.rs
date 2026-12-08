//! Asks a language model over an OpenAI-compatible API, with the answer
//! streamed.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::trace::Span;

/// How long the service may say nothing.
const SILENCE: Duration = Duration::from_secs(90);
const MAX_ANSWER_TOKENS: u32 = 8000;
/// No sensible answer is longer.
const MAX_BYTES: usize = 4 << 20;

/// Not `Debug`: it holds the key.
#[derive(Clone)]
pub struct Settings {
    pub url: String,
    pub model: String,
    pub key: String,
    pub auth: Auth,
    /// The model that understands speech
    pub speech: Option<String>,
}

/// How the key is sent.
#[derive(Clone, Copy, PartialEq, Debug, clap::ValueEnum)]
pub enum Auth {
    /// `x-bf-vk`, the virtual key of a Bifrost gateway
    Bifrost,
    /// `Authorization: Bearer`, as OpenAI and most others
    Bearer,
}

impl Settings {
    /// `None` without a key: there is no assistant.
    pub fn new(
        url: Option<String>,
        model: Option<String>,
        key: Option<String>,
        auth: Auth,
    ) -> Result<Option<Settings>> {
        let set = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let Some(key) = set(key) else {
            return Ok(None);
        };
        let (Some(url), Some(model)) = (set(url), set(model)) else {
            bail!(
                "The assistant needs LOX_WEB_AI_URL and LOX_WEB_AI_MODEL besides LOX_WEB_AI_KEY."
            );
        };
        if reqwest::Url::parse(&url).is_err() {
            bail!("LOX_WEB_AI_URL is not a URL.");
        }
        if reqwest::header::HeaderValue::from_str(&key).is_err() {
            bail!("LOX_WEB_AI_KEY holds characters that no key has.");
        }
        Ok(Some(Settings {
            url: url.trim_end_matches('/').to_string(),
            model,
            key,
            auth,
            speech: None,
        }))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// JSON, as the model wrote it
    pub args: String,
}

#[derive(Debug, Default)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<Call>,
    pub tokens: u64,
    pub usage: Option<Usage>,
    /// It ended because it got too long
    pub cut: bool,
}

/// Why there is no answer, in words for the user.
#[derive(Debug)]
pub struct Trouble {
    pub text: String,
    /// It may work the next time
    pub passing: bool,
}

impl Trouble {
    fn passing(text: &str) -> Trouble {
        Trouble {
            text: text.into(),
            passing: true,
        }
    }
    fn lasting(text: impl Into<String>) -> Trouble {
        Trouble {
            text: text.into(),
            passing: false,
        }
    }
}

pub struct Client {
    http: reqwest::Client,
    settings: Settings,
}

#[derive(Deserialize, Default)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<Usage>,
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Choice {
    /// `message` when the service does not stream
    #[serde(alias = "message")]
    delta: Option<Delta>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Delta {
    content: Option<String>,
    tool_calls: Option<Vec<CallDelta>>,
}

#[derive(Deserialize)]
struct CallDelta {
    index: Option<usize>,
    id: Option<String>,
    function: Option<FunctionDelta>,
}

#[derive(Deserialize)]
struct FunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: Value,
    /// In dollars. Not every service says
    #[serde(default)]
    cost: Value,
}

impl Usage {
    /// Read from the cache, and written to it
    pub fn cached(&self) -> (u64, u64) {
        let d = &self.prompt_tokens_details;
        let n = |names: &[&str]| names.iter().find_map(|k| d[*k].as_u64()).unwrap_or(0);
        (
            n(&["cached_tokens", "cached_read_tokens"]),
            n(&["cache_write_tokens", "cached_write_tokens"]),
        )
    }

    pub fn cost(&self) -> Option<f64> {
        let c = &self.cost;
        c.as_f64().or(c["total_cost"].as_f64())
    }
}

impl Client {
    pub fn new(settings: Settings) -> Result<Client> {
        Ok(Client {
            http: reqwest::Client::builder()
                // a redirect would take the key along
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(SILENCE)
                .build()
                .context("Cannot set up the connection to the AI service")?,
            settings,
        })
    }

    /// Whether the model reads hints about what to cache.
    pub fn caches(&self) -> bool {
        let m = &self.settings.model;
        m.contains("anthropic") || m.contains("claude")
    }

    /// Ask once. `text` gets the answer's text as it comes in, `span` what it took.
    pub async fn ask(
        &self,
        messages: &[Value],
        tools: &Value,
        span: &Span,
        mut text: impl FnMut(&str),
    ) -> Result<Reply, Trouble> {
        span.model(&self.settings.model);
        let mut first = true;
        let reply = self
            .stream(messages, tools, |t| {
                if std::mem::take(&mut first) {
                    span.event("First text");
                }
                text(t)
            })
            .await;
        match &reply {
            Ok(r) => {
                if let Some(u) = &r.usage {
                    let (read, written) = u.cached();
                    span.count("llm.token_count.prompt", u.prompt_tokens);
                    span.count("llm.token_count.completion", u.completion_tokens);
                    span.count("llm.token_count.prompt_details.cache_read", read);
                    span.count("llm.token_count.prompt_details.cache_write", written);
                    if let Some(c) = u.cost() {
                        span.set("llm.cost.total", c);
                    }
                }
                span.count("llm.token_count.total", r.tokens);
                span.ok();
            }
            Err(t) => span.failed("AI service", &t.text),
        }
        reply
    }

    async fn stream(
        &self,
        messages: &[Value],
        tools: &Value,
        mut text: impl FnMut(&str),
    ) -> Result<Reply, Trouble> {
        let s = &self.settings;
        let mut body = json!({
            "model": s.model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
            "max_completion_tokens": MAX_ANSWER_TOKENS,
        });
        if !tools.is_null() {
            body["tools"] = tools.clone();
        }
        let req = self
            .http
            .post(format!("{}/chat/completions", s.url))
            .json(&body);
        let req = match s.auth {
            Auth::Bifrost => req.header("x-bf-vk", &s.key),
            Auth::Bearer => req.bearer_auth(&s.key),
        };
        let mut res = req.send().await.map_err(|e| {
            Trouble::passing(if e.is_timeout() && !e.is_connect() {
                "The AI service did not answer in time."
            } else {
                "The AI service is not reachable."
            })
        })?;
        let status = res.status().as_u16();
        if !res.status().is_success() {
            let answer = res.text().await.unwrap_or_default();
            return Err(self.refused(status, &answer));
        }
        let streams = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_none_or(|t| !t.starts_with("application/json"));
        let mut reply = Reply::default();
        let mut buf: Vec<u8> = Vec::new();
        let mut size = 0;
        let mut ended = false;
        'read: loop {
            let bytes = match res.chunk().await {
                Ok(Some(b)) => b,
                Ok(None) => break,
                Err(e) => {
                    return Err(Trouble::passing(if e.is_timeout() {
                        "The AI service went silent."
                    } else {
                        "The connection to the AI service broke."
                    }));
                }
            };
            size += bytes.len();
            if size > MAX_BYTES {
                return Err(Trouble::lasting("The AI service sends too much."));
            }
            buf.extend_from_slice(&bytes);
            while streams && let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=i).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(data) = line.trim().strip_prefix("data:") else {
                    continue;
                };
                if data.trim() == "[DONE]" {
                    ended = true;
                    break 'read;
                }
                // what is not a chunk is skipped: some services send comments
                if let Ok(c) = serde_json::from_str(data.trim()) {
                    ended |= self.take(c, &mut reply, &mut text)?;
                }
            }
        }
        if !streams {
            let c = serde_json::from_slice(&buf)
                .map_err(|_| Trouble::lasting("The AI service sent something unreadable."))?;
            ended = self.take(c, &mut reply, &mut text)?;
        }
        if !ended {
            return Err(Trouble::passing("The connection to the AI service broke."));
        }
        reply.calls.retain(|c| !c.name.is_empty());
        for (i, c) in reply.calls.iter_mut().enumerate() {
            if c.id.is_empty() {
                c.id = format!("call_{i}");
            }
        }
        if reply.tokens == 0 {
            // the service does not say: four characters are about a token
            reply.tokens = (body.to_string().len() + size) as u64 / 4;
        }
        Ok(reply)
    }

    /// Add a chunk; returns whether the answer is complete.
    fn take(
        &self,
        c: Chunk,
        reply: &mut Reply,
        text: &mut impl FnMut(&str),
    ) -> Result<bool, Trouble> {
        if let Some(e) = c.error {
            let status = e["code"].as_u64().unwrap_or(500) as u16;
            return Err(self.refused(status, &json!({"error": e}).to_string()));
        }
        if let Some(u) = c.usage {
            reply.tokens = u.prompt_tokens + u.completion_tokens;
            reply.usage = Some(u);
        }
        let mut ended = false;
        for choice in c.choices {
            if let Some(d) = choice.delta {
                if let Some(t) = d.content.filter(|t| !t.is_empty()) {
                    text(&t);
                    reply.text.push_str(&t);
                }
                for call in d.tool_calls.into_iter().flatten() {
                    add_call(&mut reply.calls, call);
                }
            }
            if let Some(f) = choice.finish_reason {
                ended = true;
                reply.cut = f == "length";
            }
        }
        Ok(ended)
    }

    fn refused(&self, status: u16, answer: &str) -> Trouble {
        match status {
            401 | 403 => Trouble::lasting("The AI service refused the key."),
            402 => Trouble::lasting("The budget of the AI service is used up."),
            429 => Trouble::passing("The AI service is busy, or its budget is used up."),
            408 | 500.. => Trouble::passing("The AI service has a problem."),
            _ => {
                let v: Value = serde_json::from_str(answer).unwrap_or_default();
                let why = v["error"]["message"]
                    .as_str()
                    .or(v["message"].as_str())
                    .unwrap_or_default()
                    .replace(&self.settings.key, "…");
                let why: String = why.chars().take(200).collect();
                Trouble::lasting(format!(
                    "The AI service refused the request ({status}). {why}"
                ))
            }
        }
    }
}

fn add_call(calls: &mut Vec<Call>, d: CallDelta) {
    // Without an index, a new id starts a new call.
    let i = match (d.index, &d.id) {
        (Some(i), _) => i.min(31),
        (None, Some(id)) if !id.is_empty() => calls
            .iter()
            .position(|c| c.id == *id)
            .unwrap_or(calls.len()),
        _ => calls.len().saturating_sub(1),
    };
    while calls.len() <= i {
        calls.push(Call::default());
    }
    let call = &mut calls[i];
    if let Some(id) = d.id.filter(|i| !i.is_empty()) {
        call.id = id;
    }
    if let Some(f) = d.function {
        call.name.push_str(&f.name.unwrap_or_default());
        call.args.push_str(&f.arguments.unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_works_by_halves() {
        let s = |x: &str| Some(x.to_string());
        let new = |u, m, k| Settings::new(u, m, k, Auth::Bearer);
        assert!(new(s("http://x"), s("m"), None).unwrap().is_none());
        assert!(new(s("http://x"), s("m"), s(" ")).unwrap().is_none());
        assert!(new(None, s("m"), s("k")).is_err());
        assert!(new(s("x"), s("m"), s("k")).is_err());
        let ok = new(s("http://x/v1/"), s("m"), s("k")).unwrap().unwrap();
        assert_eq!(ok.url, "http://x/v1");
    }

    #[test]
    fn calls_come_in_pieces() {
        let mut calls = Vec::new();
        for c in [
            json!({"index": 0, "id": "a", "function": {"name": "ed", "arguments": ""}}),
            json!({"index": 0, "function": {"name": "it", "arguments": "{\"x\""}}),
            json!({"index": 1, "id": "b", "function": {"name": "check"}}),
            json!({"index": 0, "function": {"arguments": ":1}"}}),
        ] {
            add_call(&mut calls, serde_json::from_value(c).unwrap());
        }
        assert_eq!(calls[0].name, "edit");
        assert_eq!(calls[0].args, "{\"x\":1}");
        assert_eq!(calls[1].id, "b");
    }
}
