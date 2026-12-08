//! Traces of the assistant and of saves, over OTLP. The attributes follow
//! OpenInference (<https://github.com/Arize-ai/openinference/tree/main/spec>),
//! which Arize Phoenix shows.
//!
//! Without content, spans hold names, numbers and how it ended, but nothing
//! that the user, the model or the house says.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use opentelemetry::trace::{Status, TraceContextExt, Tracer as _, TracerProvider as _};
use opentelemetry::{Context, Key, KeyValue, Value};
use opentelemetry_otlp::{Protocol, WithExportConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{
    BatchConfigBuilder, BatchSpanProcessor, SdkTracer, SdkTracerProvider, SpanData, SpanExporter,
    TracerProviderBuilder,
};
use serde_json::Value as Json;

/// Of one text in a span
const MAX_TEXT: usize = 8 * 1024;
/// Of all messages in a span
const MAX_MESSAGES: usize = 256 * 1024;
/// A long conversation has many messages, each with several attributes.
const MAX_ATTRIBUTES: u32 = 4096;
/// Spans with conversations are large.
const BATCH: usize = 16;
const LAST_EXPORT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Tracing {
    provider: Option<SdkTracerProvider>,
    content: bool,
}

impl Tracing {
    /// Set up with the `OTEL_*` variables. Without an endpoint, it does nothing.
    pub fn new(content: bool) -> Result<Tracing> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let off = var("OTEL_SDK_DISABLED").is_some_and(|v| v.eq_ignore_ascii_case("true"))
            || var("OTEL_TRACES_EXPORTER").is_some_and(|v| v == "none");
        let to = var("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT").or(var("OTEL_EXPORTER_OTLP_ENDPOINT"));
        if off || to.is_none() {
            return Ok(Tracing::default());
        }
        crate::util::install_tls_provider();
        // reads the endpoint and the headers itself
        let exporter = opentelemetry_otlp::SpanExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .build()
            .context("Cannot set up traces")?;
        let batch = BatchSpanProcessor::builder(Loud::new(exporter))
            .with_batch_config(
                BatchConfigBuilder::default()
                    .with_max_export_batch_size(BATCH)
                    .build(),
            )
            .build();
        let name = Key::new("service.name");
        let mut resource = Resource::builder();
        if (Resource::builder().build().get(&name))
            .is_none_or(|n| n.as_str().starts_with("unknown_service"))
        {
            resource = resource.with_service_name("lox-web");
        }
        let provider = SdkTracerProvider::builder()
            .with_resource(resource.build())
            .with_span_processor(batch);
        Ok(Tracing::with(provider, content))
    }

    pub fn with(provider: TracerProviderBuilder, content: bool) -> Tracing {
        let provider = provider.with_max_attributes_per_span(MAX_ATTRIBUTES);
        Tracing {
            provider: Some(provider.build()),
            content,
        }
    }

    /// Start a trace.
    pub fn start(&self, name: &'static str, kind: &'static str) -> Span {
        Span {
            cx: Context::new(),
            tracer: self.provider.as_ref().map(|p| p.tracer("loxli")),
            content: self.content,
        }
        .child(name, kind)
    }

    /// Send what is left. Blocks.
    pub fn close(&self) {
        if let Some(p) = &self.provider {
            let _ = p.shutdown_with_timeout(LAST_EXPORT);
        }
    }
}

/// Something that takes a while. It ends at the latest when it is dropped.
#[derive(Clone)]
pub struct Span {
    cx: Context,
    /// `None`: nobody wants traces
    tracer: Option<SdkTracer>,
    content: bool,
}

impl Span {
    /// `kind` is OpenInference's: AGENT, LLM, TOOL or CHAIN.
    pub fn child(&self, name: &'static str, kind: &'static str) -> Span {
        let mut s = self.clone();
        if let Some(t) = &self.tracer {
            s.cx = self.cx.with_span(t.start_with_context(name, &self.cx));
            s.set("openinference.span.kind", kind);
        }
        s
    }

    pub fn set(&self, key: impl Into<Key>, value: impl Into<Value>) {
        if self.tracer.is_some() {
            self.cx.span().set_attribute(KeyValue::new(key, value));
        }
    }

    pub fn count(&self, key: &'static str, n: u64) {
        self.set(key, i64::try_from(n).unwrap_or(i64::MAX));
    }

    /// Something that the user, the model or the house says.
    pub fn say(&self, key: impl Into<Key>, text: &str) {
        if self.content && self.tracer.is_some() {
            self.set(key, cut(text));
        }
    }

    pub fn input(&self, text: &str) {
        self.say("input.value", text);
    }

    pub fn output(&self, text: &str) {
        self.say("output.value", text);
    }

    /// Something happened.
    pub fn event(&self, name: &str) {
        if self.tracer.is_some() {
            self.cx.span().add_event(name.to_string(), Vec::new());
        }
    }

    pub fn ok(&self) {
        if self.tracer.is_some() {
            self.cx.span().set_status(Status::Ok);
        }
    }

    /// `what` in a few fixed words, `why` in detail.
    pub fn failed(&self, what: &'static str, why: &str) {
        if self.tracer.is_some() {
            let text = if self.content { cut(why) } else { what.into() };
            self.cx.span().set_status(Status::error(text));
            self.set("error.kind", what);
        }
    }

    pub fn end(&self) {
        if self.tracer.is_some() {
            self.cx.span().end();
        }
    }

    /// The model's name, as the gateway knows it.
    pub fn model(&self, id: &str) {
        let parts: Vec<&str> = id.splitn(3, '/').collect();
        let (provider, system, model) = match parts[..] {
            [p, s, m] => (p, s, m),
            [s, m] => (s, s, m),
            _ => ("", "", id),
        };
        self.set("llm.model_name", model.to_string());
        self.set("llm.request.model_name", id.to_string());
        if !system.is_empty() {
            self.set("llm.provider", provider.to_string());
            self.set("llm.system", system.to_string());
        }
    }

    /// What a model is asked. Of too much, the oldest messages are left out.
    pub fn messages(&self, messages: &[Json], tools: &Json) {
        if !self.content || self.tracer.is_none() {
            return;
        }
        let size = |m: &Json| m.to_string().len().min(MAX_TEXT);
        let mut room = MAX_MESSAGES.saturating_sub(messages.first().map_or(0, size));
        let kept = messages.iter().skip(1).rev().take_while(|m| {
            let fits = size(m) <= room;
            room = room.saturating_sub(size(m));
            fits
        });
        let from = messages.len() - kept.count();
        let shown = messages.iter().take(1).chain(&messages[from.max(1)..]);
        for (i, m) in shown.enumerate() {
            self.message(&format!("llm.input_messages.{i}.message"), m);
        }
        for (i, t) in tools.as_array().into_iter().flatten().enumerate() {
            self.say(format!("llm.tools.{i}.tool.json_schema"), &t.to_string());
        }
    }

    /// A message as the OpenAI API has it.
    pub fn message(&self, key: &str, m: &Json) {
        for (name, field) in [("role", "role"), ("tool_call_id", "tool_call_id")] {
            if let Some(v) = m[field].as_str() {
                self.say(format!("{key}.{name}"), v);
            }
        }
        let text = match &m["content"] {
            Json::String(s) => s.clone(),
            Json::Array(parts) => {
                let texts: Vec<&str> = parts.iter().filter_map(|p| p["text"].as_str()).collect();
                texts.join("\n")
            }
            _ => String::new(),
        };
        if !text.is_empty() {
            self.say(format!("{key}.content"), &text);
        }
        for (i, c) in m["tool_calls"].as_array().into_iter().flatten().enumerate() {
            let key = format!("{key}.tool_calls.{i}.tool_call");
            for (name, v) in [
                ("id", &c["id"]),
                ("function.name", &c["function"]["name"]),
                ("function.arguments", &c["function"]["arguments"]),
            ] {
                self.say(format!("{key}.{name}"), v.as_str().unwrap_or_default());
            }
        }
    }
}

fn cut(text: &str) -> String {
    if text.len() <= MAX_TEXT {
        return text.to_string();
    }
    let end = text.floor_char_boundary(MAX_TEXT);
    format!("{}… (cut, {} bytes)", &text[..end], text.len())
}

/// Says when traces do not arrive. The SDK keeps that to itself.
#[derive(Debug)]
struct Loud<E> {
    exporter: E,
    failing: AtomicBool,
}

impl<E> Loud<E> {
    fn new(exporter: E) -> Loud<E> {
        Loud {
            exporter,
            failing: AtomicBool::new(false),
        }
    }
}

impl<E: SpanExporter> SpanExporter for Loud<E> {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        let r = self.exporter.export(batch).await;
        let failed = r.is_err();
        if self.failing.swap(failed, Ordering::Relaxed) != failed {
            match &r {
                Ok(()) => eprintln!("loxli web: traces arrive again"),
                Err(e) => eprintln!("loxli web: traces do not arrive: {e}"),
            }
        }
        r
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.exporter.shutdown_with_timeout(timeout)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.exporter.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.exporter.set_resource(resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut() {
        assert_eq!(cut("short"), "short");
        let long = cut(&"ä".repeat(10_000));
        assert!(long.len() < MAX_TEXT + 40);
        assert!(long.ends_with("… (cut, 20000 bytes)"));
    }
}
