//! Store-config KDL export/import (`/config_export`, `/config_import`).
//!
//! Export is the sparse override set: only the rows the store holds, in the same group/node
//! spelling as `default.kdl`, so the file diffs and can be hand-edited. Content (pages, tags,
//! notes, events) is never part of it.
//!
//! Import validates the whole document before touching the store; `merge` replaces only what the
//! file names, `overwrite` clears the store's config surface first (absent entries revert to
//! `default.kdl`).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::config::{self, Kind};
use crate::rules::MatchRule;

#[derive(Default)]
struct Plan {
    settings: Vec<(String, String)>,
    modifiers: Vec<ModifierRow>,
    profiles: Vec<ProfileRow>,
    proxies: Vec<ProxyRow>,
    hooks: Vec<HookRow>,
    adblocks: Vec<AdRow>,
    extracts: Vec<skiff_store::ExtractRule>,
}

struct ProfileRow {
    name: String,
    rule: MatchRule,
    theme: String,
    style: String,
    font_size: u64,
    margin: u64,
    generate_md: u8,
    enabled: u8,
}

struct ModifierRow {
    name: String,
    rule: MatchRule,
    code: String,
    enabled: u8,
}

struct ProxyRow {
    name: String,
    domain: String,
    proxy: String,
    enabled: u8,
}

struct HookRow {
    name: String,
    cmd: String,
    url: String,
    on: String,
    idle_ttl: u64,
    resident: u8,
    enabled: u8,
    rule: MatchRule,
}

struct AdRow {
    filter: String,
    note: String,
    enabled: u8,
}

fn q(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn typed(kind: Kind, text: &str) -> String {
    match kind {
        Kind::Int | Kind::Float => text.trim().to_string(),
        Kind::Bool => {
            if matches!(text.trim(), "true" | "1" | "on" | "yes") {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Kind::Text | Kind::Json => q(text),
    }
}

/// Render the store's config surface as sparse KDL.
pub fn export(store: &skiff_store::SkiffStore) -> Result<String, String> {
    let mut out =
        String::from("// skiff store config (sparse overrides; import with merge or overwrite)\n");
    let settings: BTreeMap<String, String> = store
        .settings_all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(_, s)| (s.key, s.value))
        .collect();

    let infos = config::key_infos();
    let mut open_group: Option<&str> = None;
    for info in &infos {
        let Some(value) = settings.get(info.key) else {
            continue;
        };
        if open_group != Some(info.group) {
            if open_group.is_some() {
                out.push_str("}\n");
            }
            out.push_str(&format!("\n{} {{\n", info.group));
            open_group = Some(info.group);
        }
        let kind = config::kind_of(info.key).unwrap_or(Kind::Text);
        out.push_str(&format!("    {} {}\n", info.name, typed(kind, value)));
    }
    if open_group.is_some() {
        out.push_str("}\n");
    }

    if let Some(raw) = settings.get("keybindings")
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw)
        && !map.is_empty()
    {
        out.push_str("\nkeys {\n");
        let mut pairs: Vec<(String, String)> = map
            .into_iter()
            .filter_map(|(k, v)| v.as_str().map(|a| (k, a.to_string())))
            .collect();
        pairs.sort();
        for (spec, action) in pairs {
            out.push_str(&format!("    binding {} {}\n", q(&spec), q(&action)));
        }
        out.push_str("}\n");
    }

    for (_, m) in store.modifiers_all().map_err(|e| e.to_string())? {
        let rule = MatchRule::parse(&m.matches).unwrap_or_default();
        out.push_str("\nmodifier {\n");
        out.push_str(&format!("    name {}\n", q(&m.name)));
        out.push_str(&format!("    domain {}\n", q(&rule.domain)));
        out.push_str(&format!("    selector {}\n", q(&rule.selector)));
        out.push_str(&format!("    text {}\n", q(&rule.text)));
        out.push_str(&format!("    enabled {}\n", m.enabled != 0));
        out.push_str(&format!("    code {}\n", q(&m.code)));
        out.push_str("}\n");
    }

    for (_, p) in store.profiles_all().map_err(|e| e.to_string())? {
        let parsed = crate::rules::parse_profile_matches(&p.matches).unwrap_or_default();
        let rule = parsed.rule;
        out.push_str("\nprofile {\n");
        out.push_str(&format!("    name {}\n", q(&p.name)));
        out.push_str(&format!("    domain {}\n", q(&rule.domain)));
        out.push_str(&format!("    selector {}\n", q(&rule.selector)));
        out.push_str(&format!("    text {}\n", q(&rule.text)));
        out.push_str(&format!("    theme {}\n", q(&p.theme)));
        out.push_str(&format!("    style {}\n", q(&p.style)));
        out.push_str(&format!("    font_size {}\n", p.font_size));
        out.push_str(&format!("    margin {}\n", parsed.margin));
        out.push_str(&format!("    generate_md {}\n", parsed.generate_md != 0));
        out.push_str(&format!("    enabled {}\n", p.enabled != 0));
        out.push_str("}\n");
    }

    for (_, r) in store.proxy_rules_all().map_err(|e| e.to_string())? {
        out.push_str("\nproxy {\n");
        out.push_str(&format!("    name {}\n", q(&r.name)));
        out.push_str(&format!("    domain {}\n", q(&r.domain)));
        out.push_str(&format!("    proxy {}\n", q(&r.proxy)));
        out.push_str(&format!("    enabled {}\n", r.enabled != 0));
        out.push_str("}\n");
    }

    for (_, e) in store.extensions_all().map_err(|e| e.to_string())? {
        let rule = MatchRule::parse(&e.condition).unwrap_or_default();
        out.push_str("\nhook {\n");
        out.push_str(&format!("    name {}\n", q(&e.name)));
        if !e.cmd.is_empty() {
            out.push_str(&format!("    cmd {}\n", q(&e.cmd)));
        }
        if !e.url.is_empty() {
            out.push_str(&format!("    url {}\n", q(&e.url)));
            out.push_str(&format!("    on {}\n", q(&e.on)));
        }
        out.push_str(&format!("    idle_ttl {}\n", e.idle_ttl));
        out.push_str(&format!("    resident {}\n", e.resident != 0));
        out.push_str(&format!("    enabled {}\n", e.enabled != 0));
        out.push_str(&format!("    domain {}\n", q(&rule.domain)));
        out.push_str(&format!("    selector {}\n", q(&rule.selector)));
        out.push_str(&format!("    text {}\n", q(&rule.text)));
        out.push_str("}\n");
    }

    for (_, a) in store.ad_rules_all().map_err(|e| e.to_string())? {
        out.push_str("\nadblock {\n");
        out.push_str(&format!("    filter {}\n", q(&a.filter)));
        out.push_str(&format!("    note {}\n", q(&a.note)));
        out.push_str(&format!("    enabled {}\n", a.enabled != 0));
        out.push_str("}\n");
    }

    for (_, r) in store.extract_rules_all().map_err(|e| e.to_string())? {
        out.push_str("\nextract {\n");
        out.push_str(&format!("    key {}\n", q(&r.key)));
        for (name, value) in [
            ("template", r.template.as_str()),
            ("content", r.content.as_str()),
            ("drop", r.drop.as_str()),
            ("images", r.images.as_str()),
            ("links", r.links.as_str()),
            ("meta", r.meta.as_str()),
            ("filename", r.filename.as_str()),
        ] {
            if !value.is_empty() {
                out.push_str(&format!("    {name} {}\n", q(value)));
            }
        }
        if r.min_width != 0 {
            out.push_str(&format!("    min_width {}\n", r.min_width));
        }
        if r.h1 != 0 {
            out.push_str("    h1 true\n");
        }
        out.push_str(&format!("    enabled {}\n", r.enabled != 0));
        out.push_str("}\n");
    }
    Ok(out)
}

fn arg_str(node: &kdl::KdlNode, idx: usize) -> Option<String> {
    let args: Vec<&kdl::KdlEntry> = node
        .entries()
        .iter()
        .filter(|e| e.name().is_none())
        .collect();
    args.get(idx).and_then(|e| match e.value() {
        kdl::KdlValue::String(s) => Some(s.clone()),
        kdl::KdlValue::Bool(b) => Some(b.to_string()),
        kdl::KdlValue::Integer(i) => Some(i.to_string()),
        kdl::KdlValue::Float(f) => Some(f.to_string()),
        kdl::KdlValue::Null => None,
    })
}

fn child_str(node: &kdl::KdlNode, name: &str) -> Option<String> {
    let children = node.children()?;
    for child in children.nodes() {
        if child.name().value() == name {
            return arg_str(child, 0);
        }
    }
    None
}

fn child_bool(node: &kdl::KdlNode, name: &str) -> Option<bool> {
    let v = child_str(node, name)?;
    match v.trim() {
        "true" | "1" | "on" | "yes" => Some(true),
        "false" | "0" | "off" | "no" => Some(false),
        _ => None,
    }
}

fn parse_plan(text: &str) -> Result<Plan, Vec<String>> {
    let doc: kdl::KdlDocument = text
        .parse()
        .map_err(|e| vec![format!("KDL parse error: {e}")])?;
    let mut plan = Plan::default();
    let mut errors: Vec<String> = Vec::new();
    let mut keys: BTreeMap<String, String> = BTreeMap::new();
    let mut saw_keys = false;

    for node in doc.nodes() {
        let name = node.name().value();
        if name == "keys" {
            saw_keys = true;
            if let Some(children) = node.children() {
                for child in children.nodes() {
                    if child.name().value() != "binding" {
                        errors.push(format!("keys: unknown entry `{}`", child.name().value()));
                        continue;
                    }
                    match (arg_str(child, 0), arg_str(child, 1)) {
                        (Some(spec), Some(action))
                            if !spec.trim().is_empty() && !action.trim().is_empty() =>
                        {
                            if skiff_keys::parse_key(spec.trim()).is_none() {
                                errors.push(format!("keys: bad key spec {spec:?}"));
                            }
                            keys.insert(spec.trim().to_string(), action.trim().to_string());
                        }
                        _ => {
                            errors.push("keys: binding needs a key spec and an action".to_string())
                        }
                    }
                }
            }
            continue;
        }
        if name == "modifier" {
            let row = (|| -> Result<ModifierRow, String> {
                let name = child_str(node, "name").unwrap_or_default();
                if name.trim().is_empty() {
                    return Err("modifier: name required".into());
                }
                let rule = MatchRule {
                    domain: child_str(node, "domain").unwrap_or_default(),
                    selector: child_str(node, "selector").unwrap_or_default(),
                    text: child_str(node, "text").unwrap_or_default(),
                };
                rule.validate()?;
                let code = child_str(node, "code").unwrap_or_default();
                if code.trim().is_empty() {
                    return Err(format!("modifier {name}: code required"));
                }
                Ok(ModifierRow {
                    name,
                    rule,
                    code,
                    enabled: u8::from(child_bool(node, "enabled").unwrap_or(true)),
                })
            })();
            match row {
                Ok(r) => plan.modifiers.push(r),
                Err(e) => errors.push(e),
            }
            continue;
        }
        if name == "profile" {
            let row = (|| -> Result<ProfileRow, String> {
                let name = child_str(node, "name").unwrap_or_default();
                if name.trim().is_empty() {
                    return Err("profile: name required".into());
                }
                let rule = MatchRule {
                    domain: child_str(node, "domain").unwrap_or_default(),
                    selector: child_str(node, "selector").unwrap_or_default(),
                    text: child_str(node, "text").unwrap_or_default(),
                };
                rule.validate()
                    .map_err(|e| format!("profile {name}: {e}"))?;
                let theme_raw = child_str(node, "theme").unwrap_or_default();
                let theme = crate::rules::profile_theme(&theme_raw)
                    .map_err(|e| format!("profile {name}: {e}"))?;
                let style_raw = child_str(node, "style").unwrap_or_default();
                let style = crate::rules::profile_style(&style_raw)
                    .map_err(|e| format!("profile {name}: {e}"))?;
                let font_size = match child_str(node, "font_size") {
                    Some(v) => v.trim().parse::<u64>().map_err(|_| {
                        format!("profile {name}: font_size must be a non-negative integer")
                    })?,
                    None => 0,
                };
                if font_size > 48 {
                    return Err(format!("profile {name}: font_size must be 0..=48"));
                }
                let margin = match child_str(node, "margin") {
                    Some(v) => v.trim().parse::<u64>().map_err(|_| {
                        format!("profile {name}: margin must be a non-negative integer")
                    })?,
                    None => 0,
                };
                if margin > 480 {
                    return Err(format!("profile {name}: margin must be 0..=480"));
                }
                Ok(ProfileRow {
                    name,
                    rule,
                    theme: theme.to_string(),
                    style: style.to_string(),
                    font_size,
                    margin,
                    generate_md: u8::from(child_bool(node, "generate_md").unwrap_or(false)),
                    enabled: u8::from(child_bool(node, "enabled").unwrap_or(true)),
                })
            })();
            match row {
                Ok(r) => plan.profiles.push(r),
                Err(e) => errors.push(e),
            }
            continue;
        }
        if name == "proxy" {
            let row = (|| -> Result<ProxyRow, String> {
                let name = child_str(node, "name").unwrap_or_default();
                if name.trim().is_empty() {
                    return Err("proxy: name required".into());
                }
                let domain_raw = child_str(node, "domain").unwrap_or_else(|| "*".into());
                let domain = crate::rules::validate_proxy_domain(&domain_raw)
                    .map_err(|e| format!("proxy {name}: {e}"))?;
                let proxy_raw = child_str(node, "proxy").unwrap_or_default();
                let proxy = crate::rules::validate_proxy(&proxy_raw)
                    .map_err(|e| format!("proxy {name}: {e}"))?;
                Ok(ProxyRow {
                    name,
                    domain,
                    proxy,
                    enabled: u8::from(child_bool(node, "enabled").unwrap_or(true)),
                })
            })();
            match row {
                Ok(r) => plan.proxies.push(r),
                Err(e) => errors.push(e),
            }
            continue;
        }
        if name == "hook" {
            let row = (|| -> Result<HookRow, String> {
                let name = child_str(node, "name").unwrap_or_default();
                if name.trim().is_empty() {
                    return Err("hook: name required".into());
                }
                let cmd = child_str(node, "cmd").unwrap_or_default();
                let url = child_str(node, "url").unwrap_or_default();
                if cmd.is_empty() == url.is_empty() {
                    return Err(format!("hook {name}: exactly one of cmd or url"));
                }
                let on = child_str(node, "on").unwrap_or_default();
                if !url.is_empty() && !url.starts_with("http://") {
                    return Err(format!("hook {name}: url must be loopback http://"));
                }
                if !url.is_empty() && on.trim().is_empty() {
                    return Err(format!("hook {name}: http hook needs on"));
                }
                let rule = MatchRule {
                    domain: child_str(node, "domain").unwrap_or_default(),
                    selector: child_str(node, "selector").unwrap_or_default(),
                    text: child_str(node, "text").unwrap_or_default(),
                };
                rule.validate()?;
                let idle_ttl = match child_str(node, "idle_ttl") {
                    Some(v) => v.trim().parse::<u64>().map_err(|_| {
                        format!("hook {name}: idle_ttl must be a non-negative integer")
                    })?,
                    None => 60,
                };
                Ok(HookRow {
                    name,
                    cmd,
                    url,
                    on,
                    idle_ttl,
                    resident: u8::from(child_bool(node, "resident").unwrap_or(false)),
                    enabled: u8::from(child_bool(node, "enabled").unwrap_or(true)),
                    rule,
                })
            })();
            match row {
                Ok(r) => plan.hooks.push(r),
                Err(e) => errors.push(e),
            }
            continue;
        }
        if name == "adblock" {
            let filter = child_str(node, "filter").unwrap_or_default();
            if filter.trim().is_empty() {
                errors.push("adblock: filter required".to_string());
            } else if !filter.starts_with("||") && !filter.contains('/') && !filter.contains('*') {
                errors.push(format!("adblock: filter {filter:?} looks like a bare host"));
            } else {
                plan.adblocks.push(AdRow {
                    filter,
                    note: child_str(node, "note").unwrap_or_default(),
                    enabled: u8::from(child_bool(node, "enabled").unwrap_or(true)),
                });
            }
            continue;
        }
        if name == "extract" {
            let key = child_str(node, "key").unwrap_or_default();
            if !(key.starts_with("tpl:") || key.starts_with("site:")) || key.len() < 5 {
                errors.push("extract: key must be `tpl:<name>` or `site:<host>`".to_string());
                continue;
            }
            let row = skiff_store::ExtractRule {
                key,
                template: child_str(node, "template").unwrap_or_default(),
                content: child_str(node, "content").unwrap_or_default(),
                drop: child_str(node, "drop").unwrap_or_default(),
                min_width: child_str(node, "min_width")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .unwrap_or(0),
                images: child_str(node, "images").unwrap_or_default(),
                links: child_str(node, "links").unwrap_or_default(),
                meta: child_str(node, "meta").unwrap_or_default(),
                h1: u8::from(child_bool(node, "h1").unwrap_or(false)),
                filename: child_str(node, "filename").unwrap_or_default(),
                enabled: u8::from(child_bool(node, "enabled").unwrap_or(true)),
                updated_at: 0,
            };
            plan.extracts.push(row);
            continue;
        }
        // A settings group.
        let Some(children) = node.children() else {
            // `paths` / `server` are bootstrap, not store config: ignore with a note.
            if matches!(name, "paths" | "server") {
                continue;
            }
            errors.push(format!("{name}: not a config group"));
            continue;
        };
        for child in children.nodes() {
            let cname = child.name().value();
            let Some(key) = config::flat_key_of(name, cname) else {
                errors.push(format!("{name}.{cname}: unknown setting"));
                continue;
            };
            let Some(raw) = arg_str(child, 0) else {
                errors.push(format!("{name}.{cname}: missing value"));
                continue;
            };
            let kind = config::kind_of(key).unwrap_or(Kind::Text);
            let text = match kind {
                Kind::Int => raw.trim().to_string(),
                Kind::Float => raw.trim().to_string(),
                Kind::Bool => {
                    if child_bool(node, cname).unwrap_or_else(|| matches!(raw.trim(), "true" | "1"))
                    {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }
                }
                Kind::Text | Kind::Json => raw,
            };
            if config::parse_value(kind, &text).is_none() {
                errors.push(format!("{name}.{cname}: {text:?} is not a valid {kind:?}"));
                continue;
            }
            if let Some(choices) = config::choices_of(key)
                && !choices.contains(&text.as_str())
            {
                errors.push(format!(
                    "{name}.{cname}: must be one of {}",
                    choices.join(", ")
                ));
                continue;
            }
            if matches!(key, "searchNext" | "searchPrev") && skiff_keys::parse_key(&text).is_none()
            {
                errors.push(format!("{name}.{cname}: must be a key such as n or Alt+n"));
                continue;
            }
            plan.settings.push((key.to_string(), text));
        }
    }
    if saw_keys {
        plan.settings.push((
            "keybindings".to_string(),
            Value::Object(
                keys.into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect::<serde_json::Map<_, _>>(),
            )
            .to_string(),
        ));
    }
    if errors.is_empty() {
        Ok(plan)
    } else {
        Err(errors)
    }
}

/// Import `kdl` into `store`. `overwrite` clears the config surface first; `merge` leaves
/// unnamed rows alone. Returns counts of applied rows.
pub fn import(
    store: &mut skiff_store::SkiffStore,
    kdl_text: &str,
    mode: &str,
) -> Result<Value, String> {
    let overwrite = match mode {
        "merge" => false,
        "overwrite" => true,
        other => {
            return Err(format!(
                "import mode must be `merge` or `overwrite`, got {other:?}"
            ));
        }
    };
    let plan = parse_plan(kdl_text).map_err(|errs| errs.join("; "))?;
    let _ = json!({});
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if overwrite {
        for (_, s) in store.settings_all().map_err(|e| e.to_string())? {
            store.setting_delete(&s.key).map_err(|e| e.to_string())?;
        }
        for (_, m) in store.modifiers_all().map_err(|e| e.to_string())? {
            store
                .modifier_delete_by_name(&m.name)
                .map_err(|e| e.to_string())?;
        }
        for (_, e) in store.extensions_all().map_err(|e| e.to_string())? {
            store
                .extension_delete_by_name(&e.name)
                .map_err(|e| e.to_string())?;
        }
        for (_, p) in store.profiles_all().map_err(|e| e.to_string())? {
            store
                .profile_delete_by_name(&p.name)
                .map_err(|e| e.to_string())?;
        }
        for (_, r) in store.proxy_rules_all().map_err(|e| e.to_string())? {
            store
                .proxy_rule_delete_by_name(&r.name)
                .map_err(|e| e.to_string())?;
        }
        for (_, a) in store.ad_rules_all().map_err(|e| e.to_string())? {
            store
                .ad_rule_delete_by_filter(&a.filter)
                .map_err(|e| e.to_string())?;
        }
        for (_, r) in store.extract_rules_all().map_err(|e| e.to_string())? {
            store
                .extract_rule_delete(&r.key)
                .map_err(|e| e.to_string())?;
        }
    }
    for (key, value) in &plan.settings {
        store
            .setting_put(key, value, ts)
            .map_err(|e| e.to_string())?;
    }
    for m in &plan.modifiers {
        store
            .modifier_upsert(&m.name, &m.rule.to_json(), &m.code, m.enabled, ts)
            .map_err(|e| e.to_string())?;
    }
    for p in &plan.profiles {
        let matches = crate::rules::profile_matches_json(&p.rule, p.margin, p.generate_md);
        store
            .profile_upsert(
                &p.name,
                &matches,
                &p.theme,
                &p.style,
                p.font_size,
                p.enabled,
                ts,
            )
            .map_err(|e| e.to_string())?;
    }
    for r in &plan.proxies {
        store
            .proxy_rule_upsert(&r.name, &r.domain, &r.proxy, r.enabled, ts)
            .map_err(|e| e.to_string())?;
    }
    for h in &plan.hooks {
        store
            .extension_upsert(
                &h.name,
                &h.cmd,
                &h.url,
                &h.on,
                h.idle_ttl,
                h.resident,
                h.enabled,
                &h.rule.to_json(),
                ts,
            )
            .map_err(|e| e.to_string())?;
    }
    for a in &plan.adblocks {
        store
            .ad_rule_upsert(&a.filter, &a.note, a.enabled, ts)
            .map_err(|e| e.to_string())?;
    }
    for mut r in plan.extracts {
        r.updated_at = ts;
        store.extract_rule_put(&r).map_err(|e| e.to_string())?;
    }
    Ok(json!({
        "mode": mode,
        "settings": plan.settings.len(),
        "modifiers": plan.modifiers.len(),
        "profiles": plan.profiles.len(),
        "proxies": plan.proxies.len(),
        "hooks": plan.hooks.len(),
        "adblock": plan.adblocks.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_import_roundtrip_merge_and_overwrite() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = skiff_store::SkiffStore::open(dir.path()).expect("store");
        store.setting_put("statusHeight", "20", 1).unwrap();
        store
            .setting_put("browserProxy", "127.0.0.1:7890", 1)
            .unwrap();
        store.setting_put("stripActive", "expand", 1).unwrap();
        store
            .modifier_upsert(
                "m",
                &MatchRule {
                    domain: "example.com".into(),
                    selector: "article".into(),
                    text: "/x/".into(),
                }
                .to_json(),
                "1;",
                1,
                1,
            )
            .unwrap();
        store
            .extension_upsert(
                "h",
                "~/bin/guest",
                "",
                "",
                0,
                1,
                1,
                &MatchRule::default().to_json(),
                1,
            )
            .unwrap();
        store
            .profile_upsert(
                "site",
                &MatchRule {
                    domain: "example.com".into(),
                    selector: "".into(),
                    text: "".into(),
                }
                .to_json(),
                "gruvbox-light",
                "serif",
                18,
                1,
                1,
            )
            .unwrap();
        store
            .ad_rule_upsert("||ads.example^", "note", 1, 1)
            .unwrap();
        store
            .extract_rule_put(&skiff_store::ExtractRule {
                key: "site:example.com".into(),
                content: "article".into(),
                enabled: 1,
                ..Default::default()
            })
            .unwrap();
        store
            .setting_put("keybindings", r#"{"Alt+j":"nextTab"}"#, 1)
            .unwrap();
        let text = export(&store).unwrap();
        assert!(text.contains("statusHeight") || text.contains("height 20"));
        let dir2 = tempfile::tempdir().expect("tempdir");
        let mut other = skiff_store::SkiffStore::open(dir2.path()).expect("store2");
        let n = import(&mut other, &text, "merge").unwrap();
        assert_eq!(n["settings"], json!(4));
        assert_eq!(n["profiles"], json!(1));
        assert_eq!(
            other
                .setting_by_key("statusHeight")
                .unwrap()
                .unwrap()
                .1
                .value,
            "20"
        );
        assert!(
            other
                .modifier_by_name("m")
                .unwrap()
                .unwrap()
                .1
                .matches
                .contains("example.com")
        );
        let p = other.profile_by_name("site").unwrap().unwrap().1;
        assert_eq!(p.theme, "gruvbox-light");
        assert_eq!(p.style, "serif");
        assert_eq!(p.font_size, 18);
        assert_eq!(other.ad_rules_all().unwrap().len(), 1);
        assert_eq!(other.extract_rules_all().unwrap().len(), 1);
        let err = import(&mut other, "bogus { x 1 }", "merge").unwrap_err();
        assert!(err.contains("unknown setting"), "{err}");
    }
}
