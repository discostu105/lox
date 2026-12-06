//! What the Miniserver itself remembers about a control: when it switched and
//! what triggered it. The Miniserver keeps about 20 entries per control.

use anyhow::Result;
use loxone_client::client::LoxClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One switching of a control. The texts are in the project's language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix time in seconds
    pub ts: i64,
    pub what: String,
    /// Name of the switch, sensor, user or rule
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger: String,
    /// `user`, `device`, `control`, `rule` or `logic`
    #[serde(default, rename = "triggerType")]
    pub trigger_type: String,
    #[serde(
        default,
        rename = "triggerUuid",
        skip_serializing_if = "Option::is_none"
    )]
    pub trigger_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub impacts: Vec<String>,
}

/// Whether the Miniserver keeps a history for this control of `LoxAPP3.json`.
pub fn has_history(control: &Value) -> bool {
    control["details"]["hasHistory"]
        .as_u64()
        .is_some_and(|n| n > 0)
}

pub fn read(lox: &LoxClient, uuid: &str) -> Result<Vec<Entry>> {
    loxone_client::client::validate_uuid(uuid)?;
    let v = lox.get_json(&format!("/jdev/sps/io/{uuid}/gethistory"))?;
    Ok(parse(&v))
}

/// The entries of an answer. Those that don't read are left out.
fn parse(v: &Value) -> Vec<Entry> {
    let list = v.pointer("/LL/value").unwrap_or(v);
    // some firmware answers with the list as a JSON string
    let parsed;
    let list = match list.as_str() {
        Some(s) => {
            parsed = serde_json::from_str::<Value>(s).unwrap_or_default();
            &parsed
        }
        None => list,
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| serde_json::from_value(e.clone()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_plain_wrapped_and_quoted_lists() {
        let list = json!([
            {"ts": 10, "what": "Light on", "trigger": "Switch 'Door'", "triggerType": "control"},
            {"ts": 20, "what": "Light off", "triggerType": "logic", "impacts": ["timer"]},
            {"what": "no time"}
        ]);
        for v in [
            list.clone(),
            json!({"LL": {"value": list}}),
            json!({"LL": {"value": list.to_string()}}),
        ] {
            let e = parse(&v);
            assert_eq!(e.len(), 2);
            assert_eq!(e[0].trigger, "Switch 'Door'");
            assert_eq!(e[1].impacts, ["timer"]);
        }
        assert!(parse(&json!({"LL": {"value": ""}})).is_empty());
    }
}
