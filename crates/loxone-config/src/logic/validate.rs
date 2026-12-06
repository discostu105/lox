//! Static semantic validation against the verified builtin table.
//!
//! Everything here needs only the module and the compiled-in connector
//! table — no base config, no lockfile — so `loxl check` can catch the
//! whole class of wrong-type / wrong-port / wrong-direction mistakes before
//! a compile is ever attempted. `compile` runs the same checks first, so the
//! two entry points cannot drift apart.

use super::ast::{Module, Value};
use crate::connectors::{
    BUILTIN_TYPES, MESSAGE_REF_TARGET, PortDir, attr_params, bool_params, builtin, choice_values,
    clock_params, empty_ok, file_params, message_params, save_rewrite_error, text_params,
    title_save_rewrite, title_underscored,
};
use crate::error::{Error, Result};
use crate::port_meta::port_meta;

/// `InputRef`/`OutputRef`/`OutputRefLM` — block types whose managed form
/// mirrors another object (`mirrors:` binding).
pub(super) fn is_ref_type(block_type: &str) -> bool {
    matches!(block_type, "InputRef" | "OutputRef" | "OutputRefLM")
}

/// The one input port that may be a wire source: the `AI` of an
/// `OutputRef` mirroring an `ApiActor`, read by a block's API connector
/// `OutputAPI`. The GUI records an API link drawn through such a mirror
/// twice — forward on the ref's `AI`, and in reverse on the block's
/// `OutputAPI`, naming the ref's `AI` (docs/loxone-format.md, "API
/// distribution wires are recorded in reverse"; 61 of 61 such reverse
/// wires in real configs sit on `OutputAPI`). Callers
/// check the sink side.
pub(super) fn api_mirror_entry(ref_type: &str, port: &str, mirrored: Option<&str>) -> bool {
    ref_type == "OutputRef" && port == "AI" && mirrored == Some("ApiActor")
}

/// The declared type of a minted ref's `mirrors:` target, when it is an
/// extern (an `ApiActor` never is a managed block).
fn mirrored_type<'m>(module: &'m Module, block: &super::ast::BlockDecl) -> Option<&'m str> {
    let target = block.params().find_map(|(k, v)| match (k, v) {
        ("mirrors", Value::Ref(t)) => Some(t),
        _ => None,
    })?;
    module
        .externs()
        .find(|e| &e.slug == target)
        .map(|e| e.block_type.as_str())
}

/// Refuse a title a Loxone Config save would rewrite (`"Max<Min"` on a
/// VirtualIn becomes `"Max_Min"`): the next save would show the object as
/// renamed. Labels of managed blocks and hardware declarations, and
/// `.title` claims on externs.
fn validate_titles(module: &Module) -> Result<()> {
    let text = |v: &Value| match v {
        Value::Str(s) => Some(s.clone()),
        Value::Ref(name) => module.lets().find_map(|l| match &l.value {
            Value::Str(s) if l.name == *name => Some(s.clone()),
            _ => None,
        }),
        _ => None,
    };
    let labels = module.blocks().filter_map(|b| {
        Some((
            format!("block `{}`", b.slug),
            &b.block_type,
            b.title.clone()?,
        ))
    });
    let owned = module.owned().filter_map(|o| {
        Some((
            format!("block `{}`", o.slug),
            &o.block_type,
            o.title.clone()?,
        ))
    });
    let claims = module
        .attrs()
        .filter(|a| a.attr == super::ast::Attr::Title)
        .filter_map(|a| {
            let ty = &module.externs().find(|e| e.slug == a.slug)?.block_type;
            Some((format!("`{}.title`", a.slug), ty, text(&a.value)?))
        });
    for (what, block_type, title) in labels.chain(owned).chain(claims) {
        if title_underscored(block_type).is_none() {
            continue;
        }
        let lit = Value::Str(title.clone());
        let err = if title.is_empty() {
            format!(
                "{what}: an empty title: a Loxone Config save names the object \
                 `noname <UUID>`. Write a title."
            )
        } else {
            match title_save_rewrite(block_type, &title) {
                None => continue,
                Some(w) if w.is_empty() => format!(
                    "{what}: title {lit}: a Loxone Config save leaves the object without a \
                     title. Write a title."
                ),
                Some(w) => format!(
                    "{what}: title {lit}: a Loxone Config save writes it as {}. Write that \
                     instead.",
                    Value::Str(w)
                ),
            }
        };
        return Err(Error::Compile(err));
    }
    Ok(())
}

/// Check every managed block's type, port names, and wire directions
/// against the builtin table. Extern ports are open-world (they exist or
/// not in the base config) and are checked by `compile` instead.
pub fn validate_ports(module: &Module) -> Result<()> {
    let mut errors = crate::error::Errors::default();
    errors.check(validate_titles(module));
    // Types and parameter bindings.
    for block in module.blocks() {
        errors.check(check_block(module, block));
    }
    // Statements about a block of an unknown type are not checked: its
    // declaration's error covers them.
    let typed = |slug: &str| {
        module
            .blocks()
            .any(|b| b.slug == slug && builtin(&b.block_type).is_some())
    };

    // Port assignments on externs: the extern's declared type documents
    // the port's unit as well as a managed block's would.
    for set in module.sets() {
        if let Some(e) = module.externs().find(|e| e.slug == set.target.slug) {
            errors.check(module.resolve_value_for(
                &set.value,
                &e.block_type,
                &set.target.slug,
                &set.target.port,
            ));
        }
    }

    // Test statements: a referenced port on a managed block must
    // exist. Direction is deliberately unrestricted — the simulator
    // injects into inputs and overrides outputs alike, and `expect` reads
    // either side.
    for item in &module.items {
        let super::ast::Item::Test(t) = item else {
            continue;
        };
        for stmt in &t.body {
            let port = match stmt {
                super::ast::TestItem::Inject(s) => &s.target,
                super::ast::TestItem::Expect(e) => &e.port,
                _ => continue,
            };
            if typed(&port.slug) {
                errors.check(known_port(module, &port.slug, &port.port));
            }
        }
    }

    // Wire endpoints on managed blocks — argument-list bindings and `<-`
    // statements alike: the port must exist and its direction must fit
    // (source = output; sink = input or param).
    for (from, to) in module.wire_pairs() {
        errors.check(check_wire(module, &typed, &from, &to));
    }
    errors.finish()
}

/// One wire's endpoints on managed blocks (of a known type): the port
/// exists and its direction fits.
fn check_wire(
    module: &Module,
    typed: &impl Fn(&str) -> bool,
    from: &super::ast::PortRef,
    to: &super::ast::PortRef,
) -> Result<()> {
    // The reverse half of an API link drawn through a minted mirror
    // (see `api_mirror_entry`). The sink's own direction is checked
    // below (managed) or by compile (extern).
    let reverse_api = to.port == "OutputAPI"
        && module.blocks().any(|b| {
            b.slug == from.slug
                && api_mirror_entry(&b.block_type, &from.port, mirrored_type(module, b))
        });
    for (endpoint, want) in [(from, PortDir::Output), (to, PortDir::Input)] {
        if endpoint.port.is_empty() {
            continue; // a bare name: its default output, resolved on expansion
        }
        let Some(block) = module.blocks().find(|b| b.slug == endpoint.slug) else {
            continue; // extern — checked against the base config later
        };
        if !typed(&block.slug) {
            continue; // its type is reported already
        }
        if reverse_api && want == PortDir::Output {
            continue;
        }
        if attr_params(&block.block_type).contains(&endpoint.port.as_str()) {
            return Err(Error::Compile(format!(
                "`{endpoint}` is an attribute parameter, not a connector. \
                 It takes a value (`{port}: \"…\"`), never a wire",
                port = endpoint.port,
            )));
        }
        known_port(module, &block.slug, &endpoint.port)?;
        let specs = builtin(&block.block_type).expect("type validated above");
        let dir = specs
            .iter()
            .find(|s| s.name == endpoint.port)
            .map(|s| s.dir)
            .expect("port validated above");
        let ok = match want {
            // Api connectors are wire-bidirectional (see PortDir::Api).
            PortDir::Output => matches!(dir, PortDir::Output | PortDir::Api),
            // Wire sinks accept inputs, params, and Api connectors alike.
            PortDir::Input | PortDir::Param | PortDir::Api => dir != PortDir::Output,
        };
        if !ok {
            return Err(Error::Compile(format!(
                "`{endpoint}` is an {} port and cannot be used as {}",
                if dir == PortDir::Output {
                    "output"
                } else {
                    "input"
                },
                if want == PortDir::Output {
                    "a wire source"
                } else {
                    "a wire sink"
                },
            )));
        }
    }
    Ok(())
}

/// One managed block's type and parameter bindings.
fn check_block(module: &Module, block: &super::ast::BlockDecl) -> Result<()> {
    if builtin(&block.block_type).is_none() {
        let hint = suggest(&block.block_type, BUILTIN_TYPES.iter().copied());
        return Err(Error::Compile(format!(
            "block `{}`: type `{}` is not in the verified builtin table and \
             cannot be created{hint}",
            block.slug, block.block_type
        )));
    }
    let mut mirrors = None;
    // `At:` is a fixed time of day; a time function fires on its own.
    if block.block_type == "PulseAt"
        && block.params().any(|(k, _)| k == "At")
        && let Some((_, v)) = block.params().find(|(k, _)| *k == "Pulse")
        && !matches!(module.resolve_value(v).as_deref(), Ok("time"))
    {
        return Err(Error::Compile(format!(
            "block `{}`: `At:` sets a fixed time of day, but `Pulse: {v}` is a time \
             function. Remove `At:`, or write `Pulse: \"time\"`",
            block.slug
        )));
    }
    for (key, v) in block.params() {
        // A bare object name is a wire to its default output once the
        // module is expanded; nothing to check about it as a value.
        if let Value::Ref(name) = v
            && key.starts_with(|c: char| c.is_ascii_uppercase())
            && module.names_object(name)
        {
            continue;
        }
        // A file holds program text — nothing else takes one.
        if let Value::File { .. } = v
            && !file_params(&block.block_type).contains(&key)
        {
            return Err(Error::Compile(format!(
                "block `{}`: `{key}: {v}`: only program text (`Code:` on a Code16 program block) \
                 takes a file. Write other values inline",
                block.slug
            )));
        }
        // A time of day (`At: 19:00`) binds a time-of-day parameter,
        // and such a parameter takes nothing else (#248).
        let clock = clock_params(&block.block_type).contains(&key);
        let resolved = match v {
            Value::Ref(name) => module.lets().find(|l| l.name == *name).map(|l| &l.value),
            v => Some(v),
        };
        match resolved {
            Some(Value::Clock(_)) if !clock => {
                return Err(Error::Compile(format!(
                    "block `{}`: `{key}: {v}`: only the fire time of a timed block \
                     (`At:` on PulseAt) takes a time of day",
                    block.slug
                )));
            }
            Some(other) if clock && !matches!(other, Value::Clock(_)) => {
                return Err(Error::Compile(format!(
                    "block `{}`: `{key}: {v}` takes a time of day, `{key}: 19:00` \
                     or `{key}: 06:30:15`",
                    block.slug
                )));
            }
            _ => {}
        }
        // A text-boolean attribute (`Analog:` on VirtualIn) is `on` or
        // `off` and nothing else.
        if bool_params(&block.block_type).contains(&key) {
            match resolved {
                Some(Value::Bool(_)) | None => {}
                Some(Value::Str(t)) if t == "true" || t == "false" => {
                    return Err(Error::Compile(format!(
                        "block `{}`: {}",
                        block.slug,
                        super::parser::bool_hint(key, t)
                    )));
                }
                Some(_) => {
                    return Err(Error::Compile(format!(
                        "block `{}`: `{key}: {v}` is not on or off. Write \
                         `{key}: on` or `{key}: off`",
                        block.slug
                    )));
                }
            }
        }
        // A value a save rewrites (`Poll: 5` on a virtual HTTP
        // input) would show as changed after every save. Whether a
        // VirtualIn without `Analog:` is digital is known only
        // against the base, so the compile checks that one.
        let digital = block.params().any(|(k, v)| {
            k == "Analog"
                && module
                    .resolve_value_for(v, &block.block_type, &block.slug, k)
                    .is_ok_and(|s| s == "false")
        });
        if let Ok(value) = module.resolve_value_for(v, &block.block_type, &block.slug, key)
            && let Some(e) = save_rewrite_error(
                &block.slug,
                &block.block_type,
                key,
                (&value, &v.to_string()),
                digital,
            )
        {
            return Err(Error::Compile(e));
        }
        // A choice is one of its words, as a string.
        if let Some(choices) = choice_values(&block.block_type, key) {
            let ok = matches!(resolved, Some(Value::Str(w)) if choices.iter().any(|(c, _)| c == w));
            if resolved.is_some() && !ok {
                return Err(Error::Compile(format!(
                    "block `{}`: `{key}: {v}` is not a choice of `{key}:`. Write one of {}",
                    block.slug,
                    crate::connectors::choice_list(choices)
                )));
            }
        }
        // A text attribute takes a string (a number reads as one).
        if text_params(&block.block_type).contains(&key) {
            match resolved {
                Some(Value::Str(t)) if t.is_empty() && !empty_ok(&block.block_type, key) => {
                    return Err(Error::Compile(format!(
                        "block `{}`: `{key}:` is empty. Leave it out to keep the value \
                         Loxone Config has",
                        block.slug
                    )));
                }
                Some(Value::Str(_) | Value::Number(_)) | None => {}
                Some(_) => {
                    return Err(Error::Compile(format!(
                        "block `{}`: `{key}: {v}` takes text, `{key}: \"…\"`",
                        block.slug
                    )));
                }
            }
        }
        // A light controller's circuit kind (`Circuit1: "dimmer"`).
        if let Some(n) = crate::connectors::circuit_param(&block.block_type, key) {
            let kinds = crate::connectors::CIRCUIT_KINDS;
            let fits = match resolved {
                Some(Value::Str(k)) => kinds.iter().any(|(s, _)| s == k),
                Some(_) => false,
                None => true, // a template parameter, checked where it is bound
            };
            if !fits {
                return Err(Error::Compile(format!(
                    "block `{}`: `{key}: {v}` is not a circuit kind. Write \
                     `{key}: \"switch\"`, `\"dimmer\"` or `\"lumitech\"` (AQ{n})",
                    block.slug
                )));
            }
            continue;
        }
        if block.block_type == "LightController2"
            && let Some(n) = key
                .strip_prefix("Circuit")
                .and_then(|n| n.parse::<usize>().ok())
        {
            return Err(Error::Compile(format!(
                "block `{}`: `{key}:` cannot be set from source: no real config shows \
                 circuit AQ{n}'s settings yet, so Lox Logic offers Circuit1 … Circuit5. \
                 Set it up in Loxone Config's mood editor",
                block.slug
            )));
        }
        // Attribute parameters (e.g. `Formula:` on Formula blocks)
        // bind like any parameter but are not connectors.
        if attr_params(&block.block_type).contains(&key) {
            continue;
        }
        // Message parameters live on the `<LoggerMailer>` child:
        // texts, and a duration for `MinimumTime`.
        if message_params(&block.block_type).contains(&key) {
            if key == "MinimumTime"
                && !matches!(v, Value::Number(_) | Value::Unit { .. } | Value::Ref(_))
            {
                return Err(Error::Compile(format!(
                    "block `{}`: `MinimumTime: {v}` takes a duration \
                     (`MinimumTime: 1h`, or seconds as a number)",
                    block.slug
                )));
            }
            continue;
        }
        // `mirrors:` on a minted ref names the mirrored object — an
        // identity binding, not a connector.
        if is_ref_type(&block.block_type) && key == "mirrors" {
            let Value::Ref(target) = v else {
                return Err(Error::Compile(format!(
                    "block `{}`: `mirrors:` takes the name of an extern or \
                     managed block, not a literal",
                    block.slug
                )));
            };
            if !module.externs().any(|e| &e.slug == target)
                && !module.blocks().any(|b| &b.slug == target)
            {
                return Err(Error::Compile(format!(
                    "block `{}` mirrors `{target}`, but no extern or managed \
                     block of this module has that name",
                    block.slug
                )));
            }
            mirrors = Some(target);
            continue;
        }
        // `device:` on an I/O names its device: a managed block or
        // an extern of one of the types it may hang below.
        if crate::periphery::is_device_binding(&block.block_type, key) {
            let Value::Ref(target) = v else {
                return Err(Error::Compile(format!(
                    "block `{}`: `device:` takes the name of the device (an extern \
                     or managed block), not a literal",
                    block.slug
                )));
            };
            let ty = module
                .blocks()
                .find(|b| &b.slug == target)
                .map(|b| b.block_type.as_str())
                .or_else(|| {
                    module
                        .externs()
                        .find(|e| &e.slug == target)
                        .map(|e| e.block_type.as_str())
                });
            let allowed = crate::periphery::device_types(&block.block_type);
            match ty {
                None => {
                    return Err(Error::Compile(format!(
                        "block `{}`: `device: {target}`. No extern or managed block \
                         of this module has that name",
                        block.slug
                    )));
                }
                Some(t) if !allowed.contains(&t) => {
                    return Err(Error::Compile(format!(
                        "block `{}`: a {} hangs below a {}, but `{target}` is a {t}",
                        block.slug,
                        block.block_type,
                        allowed.join(" or ")
                    )));
                }
                Some(_) => {}
            }
            continue;
        }
        // The mode a calendar entry switches on, and its raw number
        // (refused against the base, which numbers the modes), and
        // its date (checked with the module).
        if crate::logic::calendar::is_switches(&block.block_type, key)
            || crate::logic::calendar::is_date_key(&block.block_type, key)
            || (block.block_type == "CalendarEntry" && key == crate::logic::calendar::CAL_TYPE)
        {
            continue;
        }
        known_port(module, &block.slug, key)?;
        // A suffixed value must fit the port's documented unit.
        module.resolve_value_for(v, &block.block_type, &block.slug, key)?;
    }
    if !crate::periphery::device_types(&block.block_type).is_empty()
        && !block.params().any(|(k, _)| k == "device")
    {
        return Err(Error::Compile(format!(
            "block `{}`: a {} hangs below its device. Name it with `device: <slug>` \
             (a {} of this module, managed or extern)",
            block.slug,
            block.block_type,
            crate::periphery::device_types(&block.block_type).join(" or ")
        )));
    }
    if is_ref_type(&block.block_type) {
        if mirrors.is_none() {
            return Err(Error::Compile(format!(
                "block `{}`: a new {} mirrors another object. Name the target with \
                 `mirrors: <name>`, or use `extern` to reference an existing one in the base",
                block.slug, block.block_type
            )));
        }
        // A message ref shows a notification and nothing else.
        if block.block_type == "OutputRefLM"
            && let Some(target) = mirrors
        {
            let t = module
                .externs()
                .find(|e| &e.slug == target)
                .map(|e| e.block_type.as_str());
            if t != Some(MESSAGE_REF_TARGET) {
                return Err(Error::Compile(format!(
                    "block `{}`: an OutputRefLM mirrors a push notification, so \
                     `{target}` must be an extern `{MESSAGE_REF_TARGET}(…)`",
                    block.slug
                )));
            }
        }
        // Oracle session 11: a save rewrites a ref's Title= to the
        // mirrored object's title — a label of our own would be a lie.
        if block.title.is_some() {
            return Err(Error::Compile(format!(
                "block `{}`: a {}'s title is derived from its `mirrors:` \
                 target by Loxone Config. Remove the label",
                block.slug, block.block_type
            )));
        }
    }
    Ok(())
}

/// Error unless `key` is a port of the managed block `slug`.
fn known_port(module: &Module, slug: &str, key: &str) -> Result<()> {
    let block = module
        .blocks()
        .find(|b| b.slug == slug)
        .expect("caller resolved the slug to a block");
    let specs = builtin(&block.block_type).expect("caller validated the type");
    if specs.iter().any(|s| s.name == key) {
        return Ok(());
    }
    // The connector key of a port that has a name of its own.
    if let Some(name) = crate::port_names::renamed(&block.block_type, key) {
        return Err(Error::Compile(format!(
            "block `{slug}`: `{key}` is the connector key of port `{name}`. Write `{name}` \
             instead of `{key}`."
        )));
    }
    // Loxone Config 17 silently DELETES off-descriptor connectors (and
    // their wires) on save — verified via the Wine oracle with a grown `I3`
    // on `And`. Gates are fixed two-input; refusing here is what keeps
    // compiled logic from vanishing.
    if let Some(why) = crate::connectors::unclaimed_reason(&block.block_type, key) {
        return Err(Error::Compile(format!(
            "block `{slug}`: `{key}:` cannot be set from source: {why}"
        )));
    }
    let gate_hint = if matches!(block.block_type.as_str(), "And" | "Or")
        && key
            .strip_prefix('I')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    {
        "; And and Or gates have two inputs in Loxone Config, so cascade \
         2-input gates instead"
    } else {
        ""
    };
    // The canvas shows short labels (`Tr`, `Don`), not connector keys — a
    // name copied off the screen gets pointed at its key.
    let labeled: Vec<&str> = specs
        .iter()
        .filter(|s| port_meta(&block.block_type, s.key).and_then(|m| m.label) == Some(key))
        .map(|s| s.name)
        .collect();
    let hint = if labeled.is_empty() {
        suggest(
            key,
            specs
                .iter()
                .map(|s| s.name)
                .chain(attr_params(&block.block_type)),
        )
    } else {
        format!(
            "; `{key}` is the canvas label of port `{}`",
            labeled.join("` or `")
        )
    };
    Err(Error::Compile(format!(
        "unknown port `{key}` on block `{slug}` (type `{}`); known ports: {}{hint}{gate_hint}",
        block.block_type,
        specs.iter().map(|s| s.name).collect::<Vec<_>>().join(", ")
    )))
}

/// A "; did you mean `…`?" hint when a candidate is within a small edit
/// distance of the input (case-insensitive), or `""` when nothing is close.
pub(crate) fn suggest<'a>(input: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    let needle = input.to_ascii_lowercase();
    let cutoff = |candidate: &str| {
        if needle.len().min(candidate.len()) >= 6 {
            2
        } else {
            1
        }
    };
    candidates
        .into_iter()
        .filter_map(|c| {
            let d = edit_distance(&needle, &c.to_ascii_lowercase());
            (d <= cutoff(c)).then_some((d, c))
        })
        .min_by_key(|&(d, _)| d)
        .map(|(_, c)| format!("; did you mean `{c}`?"))
        .unwrap_or_default()
}

/// Levenshtein distance over bytes (inputs are ASCII identifiers).
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let subst = prev[j] + usize::from(ca != cb);
            cur[j + 1] = subst.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_basics() {
        assert_eq!(edit_distance("", ""), 0);
        assert_eq!(edit_distance("abc", "abc"), 0);
        assert_eq!(edit_distance("abc", "abd"), 1);
        assert_eq!(edit_distance("abc", ""), 3);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn suggest_finds_close_names_only() {
        assert_eq!(
            suggest("GreaterEqal", BUILTIN_TYPES.iter().copied()),
            "; did you mean `GreaterEqual`?"
        );
        // Case-insensitive.
        assert_eq!(
            suggest("greaterequal", BUILTIN_TYPES.iter().copied()),
            "; did you mean `GreaterEqual`?"
        );
        // Nothing close: no hint.
        assert_eq!(suggest("Sauna", BUILTIN_TYPES.iter().copied()), "");
        // Short names use the tight cutoff.
        assert_eq!(suggest("Q1", ["Q", "I1", "I2"]), "; did you mean `Q`?");
        assert_eq!(suggest("xyz", ["Q", "I1", "I2"]), "");
    }

    #[test]
    fn unknown_type_and_port_carry_suggestions() {
        let m = Module::parse("a = Monoflop(Tme: 5)\n").unwrap();
        let err = validate_ports(&m).unwrap_err().to_string();
        assert!(err.contains("did you mean `Time`?"), "{err}");

        let m = Module::parse("a = Monofop()\n").unwrap();
        let err = validate_ports(&m).unwrap_err().to_string();
        assert!(err.contains("did you mean `Monoflop`?"), "{err}");
    }

    #[test]
    fn wire_ports_and_directions_are_checked_statically() {
        // A binding's source must be an output port.
        let m = Module::parse("a = And()\nb = And(In2: a.In1)\n").unwrap();
        let err = validate_ports(&m).unwrap_err().to_string();
        assert!(err.contains("wire source"), "{err}");

        // A binding's own port is the sink: an output cannot take a wire.
        let m = Module::parse("a = And()\nb = And(Q: a.Q)\n").unwrap();
        let err = validate_ports(&m).unwrap_err().to_string();
        assert!(err.contains("wire sink"), "{err}");

        let m = Module::parse("a = And()\nb = And(I3: a.Q)\n").unwrap();
        let err = validate_ports(&m).unwrap_err().to_string();
        assert!(err.contains("unknown port `I3`"), "{err}");
        assert!(err.contains("cascade"), "{err}");
    }

    #[test]
    fn valid_module_passes() {
        let m = Module::parse("b = GreaterEqual(In2: 28)\na = And(In1: b.Q)\n").unwrap();
        validate_ports(&m).unwrap();
    }

    #[test]
    fn attr_params_bind_as_values_but_never_as_wires() {
        let m = Module::parse("f = Formula(Formula: \"I1+I2\", In1: 3)\n").unwrap();
        validate_ports(&m).unwrap();

        let m = Module::parse("a = And()\nf = Formula(Formula: a.Q)\n").unwrap();
        let err = validate_ports(&m).unwrap_err().to_string();
        assert!(err.contains("attribute parameter"), "{err}");

        // Typos are matched against attribute parameters too.
        let m = Module::parse("f = Formula(Formla: \"I1\")\n").unwrap();
        let err = validate_ports(&m).unwrap_err().to_string();
        assert!(err.contains("did you mean `Formula`?"), "{err}");
    }
}
