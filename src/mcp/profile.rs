//! MCP profiles: which tools and controls a `loxli mcp serve --profile <name>`
//! server may use. Profiles come from the config (`mcp_profiles:`) or are
//! built in. A denied control is removed from the server's copy of the
//! structure, so no tool can list, resolve or reach it (see `ops::Lox`).

use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};

use crate::config::{McpControlRules, McpProfile};
use loxone_client::client::Control;

/// The built-in profile for assistants that must not open doors.
pub const NO_ACCESS_CONTROL: &str = "no-access-control";

/// Every tool and its category. A profile names categories or tools.
pub const TOOL_CATEGORIES: &[(&str, &str)] = &[
    ("list_rooms", "read"),
    ("list_controls", "read"),
    ("get_control", "read"),
    ("list_sensors", "read"),
    ("get_energy_flow", "read"),
    ("list_light_moods", "read"),
    ("list_scenes", "read"),
    ("system_status", "read"),
    ("hw_status", "read"),
    ("switch", "control"),
    ("blind", "control"),
    ("light", "control"),
    ("thermostat", "control"),
    ("run_scene", "control"),
    ("gate", "access"),
    ("alarm", "access"),
    ("door", "access"),
    ("list_users", "access"),
    ("get_user", "access"),
    ("access_log", "access"),
    ("access_check", "access"),
    ("learn_nfc_tag", "access"),
    ("assign_nfc_tag", "access"),
    ("remove_nfc_tag", "access"),
    ("set_access_code", "access"),
    ("send_command", "raw"),
    ("get_wiring", "config"),
    ("logic_check", "config"),
    ("logic_types", "config"),
    ("logic_coverage", "config"),
    ("logic_decompile", "config"),
    ("logic_diff", "config"),
    ("logic_drift", "config"),
    ("logic_lint", "config"),
    ("logic_compile", "config"),
    ("logic_test", "config"),
    ("config_sync", "config"),
    ("config_push_dry_run", "config"),
];

const CATEGORIES: &[&str] = &["read", "control", "access", "raw", "config"];

fn builtin(name: &str) -> Option<McpProfile> {
    match name {
        NO_ACCESS_CONTROL => Some(McpProfile {
            extends: None,
            tools: crate::config::McpToolRules {
                allow: vec![],
                deny: vec!["access".into()],
            },
            controls: McpControlRules {
                deny_access: true,
                ..Default::default()
            },
        }),
        _ => None,
    }
}

/// The names of the built-in profiles.
pub fn builtin_names() -> &'static [&'static str] {
    &[NO_ACCESS_CONTROL]
}

/// A resolved profile: `extends` followed, names checked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Profile {
    pub name: String,
    /// Tools the profile allows (`None`: all), before `deny_tools`
    allow_tools: Option<BTreeSet<String>>,
    deny_tools: BTreeSet<String>,
    controls: McpControlRules,
}

impl Profile {
    /// Look up `name` among the built-in profiles and `defined` (the
    /// config's `mcp_profiles`) and resolve it.
    pub fn resolve(name: &str, defined: &BTreeMap<String, McpProfile>) -> Result<Profile> {
        for n in builtin_names() {
            if defined.contains_key(*n) {
                bail!(
                    "The MCP profile '{}' is built in. Rename the one in the config, and use `extends: {}` to build on it.",
                    n,
                    n
                );
            }
        }
        let mut chain: Vec<String> = Vec::new();
        let mut next = Some(name.to_string());
        let mut specs = Vec::new();
        while let Some(n) = next {
            if chain.contains(&n) {
                bail!(
                    "MCP profile '{}' extends itself ({} → {}).",
                    name,
                    chain.join(" → "),
                    n
                );
            }
            let spec = match builtin(&n).or_else(|| defined.get(&n).cloned()) {
                Some(s) => s,
                None => {
                    let mut known: Vec<&str> = builtin_names().to_vec();
                    known.extend(defined.keys().map(String::as_str));
                    bail!(
                        "Unknown MCP profile '{}'. Known profiles: {}.",
                        n,
                        known.join(", ")
                    );
                }
            };
            next = spec.extends.clone();
            chain.push(n);
            specs.push(spec);
        }

        let mut p = Profile {
            name: name.to_string(),
            ..Default::default()
        };
        // the base first, so a child's allow-list replaces its parent's
        for spec in specs.iter().rev() {
            if !spec.tools.allow.is_empty() {
                p.allow_tools = Some(expand_tools(&spec.tools.allow)?);
            }
            p.deny_tools.extend(expand_tools(&spec.tools.deny)?);
            let c = &spec.controls;
            p.controls.deny_access |= c.deny_access;
            p.controls.deny_types.extend(c.deny_types.iter().cloned());
            p.controls.deny_rooms.extend(c.deny_rooms.iter().cloned());
            p.controls.deny.extend(c.deny.iter().cloned());
            p.controls.allow.extend(c.allow.iter().cloned());
        }
        Ok(p)
    }

    /// May the server list and run this tool?
    pub fn allows_tool(&self, tool: &str) -> bool {
        self.allow_tools.as_ref().is_none_or(|a| a.contains(tool))
            && !self.deny_tools.contains(tool)
    }

    /// Does the profile deny any control at all?
    pub fn restricts_controls(&self) -> bool {
        let c = &self.controls;
        c.deny_access || !c.deny_types.is_empty() || !c.deny_rooms.is_empty() || !c.deny.is_empty()
    }

    /// The denied rooms, lowercase: `list_rooms` leaves them out.
    pub fn denied_rooms(&self) -> Vec<String> {
        self.controls
            .deny_rooms
            .iter()
            .map(|r| r.trim().to_lowercase())
            .filter(|r| !r.is_empty())
            .collect()
    }

    /// Is this control denied? `aliases` resolve alias entries in `deny` and `allow`.
    pub fn denies(
        &self,
        ctrl: &Control,
        aliases: &std::collections::HashMap<String, String>,
    ) -> bool {
        let c = &self.controls;
        let listed = |entries: &[String]| {
            crate::actions::on_confirm_list(
                entries,
                aliases,
                &ctrl.uuid,
                &ctrl.name,
                ctrl.room.as_deref(),
            )
        };
        let room = ctrl.room.as_deref().unwrap_or("").to_lowercase();
        let denied = (c.deny_access && is_access_control(ctrl))
            || c.deny_types
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&ctrl.typ))
            || self.denied_rooms().iter().any(|r| room.contains(r))
            || listed(&c.deny);
        denied && !listed(&c.allow)
    }
}

/// Category names become their tools; tool names stay. Unknown names are an
/// error, so a typo cannot leave a tool exposed.
fn expand_tools(names: &[String]) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for name in names {
        let name = name.trim();
        if CATEGORIES.contains(&name) {
            out.extend(
                TOOL_CATEGORIES
                    .iter()
                    .filter(|(_, c)| *c == name)
                    .map(|(t, _)| t.to_string()),
            );
        } else if TOOL_CATEGORIES.iter().any(|(t, _)| *t == name) {
            out.insert(name.to_string());
        } else {
            bail!(
                "Unknown MCP tool or category '{}' in a profile. Categories: {}. `loxli mcp tools` lists the tools.",
                name,
                CATEGORIES.join(", ")
            );
        }
    }
    Ok(out)
}

/// A control that opens, locks or guards the house: door locks, gates and
/// garage doors, the alarm, intercoms, NFC Code Touches, and anything that can
/// switch (not a plain sensor) with a door, gate, lock or key icon or a
/// visualization password, such as a door opener wired as a push-button.
pub fn is_access_control(c: &Control) -> bool {
    let typ = c.typ.as_str();
    let access_type = typ.contains("DoorLock")
        || typ.starts_with("Intercom")
        || matches!(
            typ,
            "Gate" | "CentralGate" | "Alarm" | "CentralAlarm" | "NfcCodeTouch"
        );
    let sensor = typ.starts_with("InfoOnly");
    let access_look = c.is_secured
        || crate::actions::is_access_icon(c.icon.as_deref())
        || crate::actions::is_access_icon(c.cat_icon.as_deref());
    access_type || (!sensor && access_look)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl(name: &str, typ: &str, room: &str) -> Control {
        Control {
            name: name.into(),
            uuid: format!("uuid-{}", name),
            typ: typ.into(),
            room: Some(room.into()),
            cat: None,
            is_favorite: false,
            is_secured: false,
            format: None,
            icon: None,
            cat_icon: None,
        }
    }

    fn profiles(yaml: &str) -> BTreeMap<String, McpProfile> {
        serde_yaml::from_str(yaml).unwrap()
    }

    #[test]
    fn builtin_denies_access_tools_and_controls() {
        let p = Profile::resolve(NO_ACCESS_CONTROL, &BTreeMap::new()).unwrap();
        for t in [
            "door",
            "gate",
            "alarm",
            "learn_nfc_tag",
            "set_access_code",
            "list_users",
        ] {
            assert!(!p.allows_tool(t), "{}", t);
        }
        for t in [
            "switch",
            "light",
            "list_controls",
            "send_command",
            "run_scene",
        ] {
            assert!(p.allows_tool(t), "{}", t);
        }
        let none = Default::default();
        assert!(p.denies(&ctrl("Haustür", "DoorLock", "Eingang"), &none));
        assert!(p.denies(&ctrl("Garage", "Gate", "Garage"), &none));
        assert!(p.denies(&ctrl("Alarmanlage", "Alarm", "Zentral"), &none));
        assert!(p.denies(&ctrl("Sprechanlage", "IntercomV2", "Eingang"), &none));
        assert!(p.denies(&ctrl("Code Touch", "NfcCodeTouch", "Eingang"), &none));
        assert!(!p.denies(&ctrl("Licht", "LightControllerV2", "Eingang"), &none));
        // a door opener wired as a push-button, recognized by its icon
        let mut opener = ctrl("Tür öffnen", "Pushbutton", "Eingang");
        opener.cat_icon = Some("IconsFilled/door-open.svg".into());
        assert!(p.denies(&opener, &none));
        // a door contact with a door icon is a sensor: still readable
        let mut contact = ctrl("Haustür offen", "InfoOnlyDigital", "Eingang");
        contact.icon = Some("IconsFilled/door-open.svg".into());
        assert!(!p.denies(&contact, &none));
        let mut secured = ctrl("Tresor", "Switch", "Büro");
        secured.is_secured = true;
        assert!(p.denies(&secured, &none));
    }

    #[test]
    fn custom_profile_extends_and_denies_by_room_name_and_type() {
        let defined = profiles(
            r#"
kids:
  extends: no-access-control
  tools:
    deny: [config, send_command]
  controls:
    deny_rooms: [Technik]
    deny_types: [Jalousie]
    deny: ["Pool Abdeckung [Pool]", pool-alias]
    allow: [Licht Garage]
"#,
        );
        let p = Profile::resolve("kids", &defined).unwrap();
        assert!(!p.allows_tool("door"), "inherited");
        assert!(!p.allows_tool("logic_check"));
        assert!(!p.allows_tool("send_command"));
        assert!(p.allows_tool("light"));
        let aliases = [("pool-alias".to_string(), "uuid-Pumpe".to_string())].into();
        assert!(p.denies(&ctrl("Licht", "Switch", "Haustechnik"), &aliases));
        assert!(p.denies(&ctrl("Beschattung", "Jalousie", "Wohnen"), &aliases));
        assert!(p.denies(&ctrl("Pool Abdeckung Auf", "Pushbutton", "Pool"), &aliases));
        assert!(!p.denies(
            &ctrl("Pool Abdeckung Auf", "Pushbutton", "Garten"),
            &aliases
        ));
        assert!(p.denies(&ctrl("Pumpe", "Switch", "Garten"), &aliases));
        assert!(!p.denies(&ctrl("Licht", "Switch", "Wohnen"), &aliases));
        // an exception wins over the inherited access rule
        let mut garage_light = ctrl("Licht Garage", "Switch", "Garage");
        garage_light.cat_icon = Some("IconsFilled/garage-closed-2.svg".into());
        assert!(!p.denies(&garage_light, &aliases));
    }

    #[test]
    fn allow_list_keeps_only_those_tools() {
        let defined =
            profiles("viewer:\n  tools:\n    allow: [read, light]\n    deny: [hw_status]\n");
        let p = Profile::resolve("viewer", &defined).unwrap();
        assert!(p.allows_tool("list_controls"));
        assert!(p.allows_tool("light"));
        assert!(!p.allows_tool("hw_status"));
        assert!(!p.allows_tool("switch"));
        assert!(!p.allows_tool("logic_check"));
        assert!(!p.restricts_controls());
    }

    #[test]
    fn mistakes_are_errors() {
        let none = BTreeMap::new();
        let e = Profile::resolve("nope", &none).unwrap_err().to_string();
        assert!(
            e.contains("Unknown MCP profile 'nope'") && e.contains(NO_ACCESS_CONTROL),
            "{}",
            e
        );
        let typo = profiles("p:\n  tools:\n    deny: [dor]\n");
        let e = Profile::resolve("p", &typo).unwrap_err().to_string();
        assert!(e.contains("'dor'"), "{}", e);
        let cycle = profiles("a:\n  extends: b\nb:\n  extends: a\n");
        assert!(Profile::resolve("a", &cycle).is_err());
        let shadow = profiles("no-access-control:\n  tools:\n    deny: [raw]\n");
        assert!(Profile::resolve("no-access-control", &shadow).is_err());
        let unknown_key: Result<BTreeMap<String, McpProfile>, _> =
            serde_yaml::from_str("p:\n  controls:\n    deny_room: [Keller]\n");
        assert!(unknown_key.is_err(), "a misspelled key is not ignored");
    }
}
