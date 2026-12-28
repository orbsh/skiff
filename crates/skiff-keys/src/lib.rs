//! The keymap as data: one declaration of the default bindings, read by the browser process
//! (key handling and its default table test), the daemon (`/keymap`) and the page-side help overlay.
//!
//! Actions are named once here; the browser process maps a name to the `Action` it runs. A config
//! `keybindings` map is key -> action overrides: an action with at least one override uses those
//! keys instead of its defaults, so rebinding moves a key rather than leaving the old one active.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn))]

use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub action: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub keys: &'static [&'static str],
}

/// One continuation of a key sequence: the second key, its handler action name, and the label the
/// page's continuation menu and the help sub-layout both show.
#[derive(Clone, Copy, Debug)]
pub struct SequenceItem {
    pub key: &'static str,
    pub action: &'static str,
    pub label: &'static str,
}

/// The second keys of the `yank` sequence (`y` opens the continuation). Declared here beside the
/// bindings so the handler, the page menu and the help overlay read one table.
pub const YANK_SEQUENCE: &[SequenceItem] = &[
    SequenceItem { key: "y", action: "yankUrl", label: "copy url" },
    SequenceItem { key: "t", action: "yankTitle", label: "copy title" },
    SequenceItem { key: "m", action: "yankMdPath", label: "copy markdown path" },
];

/// The sequence continuation rows for a binding action, if it opens one.
pub fn sequence_for(action: &str) -> Option<&'static [SequenceItem]> {
    match action {
        "yank" => Some(YANK_SEQUENCE),
        _ => None,
    }
}

pub const DEFAULTS: &[Binding] = &[
    Binding { action: "index", group: "Modes", label: "index", help: "toggle the index tab", keys: &["a"] },
    Binding { action: "indexSurfaces", group: "Modes", label: "index surfaces", help: "pick a console surface from the omnibar", keys: &["Alt+a"] },
    Binding { action: "pages", group: "Modes", label: "active pages", help: "show all open pages in the omnibar", keys: &["p"] },
    Binding { action: "command", group: "Modes", label: "command line", help: "open the omnibar command line", keys: &[":"] },
    Binding { action: "hint", group: "Modes", label: "hint here", help: "follow a link in this page (lowercase labels)", keys: &["s"] },
    Binding { action: "hintTab", group: "Modes", label: "hint in tab", help: "follow a link in a new tab (uppercase labels)", keys: &["S"] },
    Binding { action: "hintTabBg", group: "Modes", label: "hint in background tab", help: "follow a link in a background tab (uppercase labels)", keys: &["Alt+s"] },
    Binding { action: "omnibar", group: "Modes", label: "open", help: "open a url or search in this page", keys: &["o", "q"] },
    Binding { action: "omnibarTab", group: "Modes", label: "open in tab", help: "open a url or search in a new tab", keys: &["O", "Q"] },
    Binding { action: "omnibarWindow", group: "Modes", label: "open in sidecar", help: "open a url or search in a new sidecar window", keys: &["Alt+o"] },
    Binding { action: "insert", group: "Modes", label: "insert mode", help: "focus the first text field", keys: &["i"] },
    Binding { action: "help", group: "Modes", label: "help", help: "show this keymap", keys: &["?"] },
    Binding { action: "nextTab", group: "Tabs", label: "next tab", help: "switch to the next tab", keys: &["c", "Alt+j"] },
    Binding { action: "prevTab", group: "Tabs", label: "previous tab", help: "switch to the previous tab", keys: &["x", "Alt+k"] },
    Binding { action: "halfUp", group: "Move", label: "half page up", help: "scroll up half a viewport", keys: &["e"] },
    Binding { action: "pageUp", group: "Move", label: "page up", help: "scroll up one viewport", keys: &["E"] },
    Binding { action: "halfDown", group: "Move", label: "half page down", help: "scroll down half a viewport", keys: &["d"] },
    Binding { action: "pageDown", group: "Move", label: "page down", help: "scroll down one viewport", keys: &["D", "Space"] },
    Binding { action: "lineUp", group: "Move", label: "line up", help: "scroll up one line", keys: &["k"] },
    Binding { action: "lineDown", group: "Move", label: "line down", help: "scroll down one line", keys: &["j"] },
    Binding { action: "columnLeft", group: "Move", label: "column left", help: "scroll left one column", keys: &["h"] },
    Binding { action: "columnRight", group: "Move", label: "column right", help: "scroll right one column", keys: &["l"] },
    Binding { action: "top", group: "Move", label: "top", help: "jump to the top of the page", keys: &["g"] },
    Binding { action: "bottom", group: "Move", label: "bottom", help: "jump to the bottom of the page", keys: &["G"] },
    Binding { action: "historyBack", group: "Page", label: "back", help: "go back in page history", keys: &["w"] },
    Binding { action: "historyForward", group: "Page", label: "forward", help: "go forward in page history", keys: &["r"] },
    Binding { action: "reload", group: "Page", label: "reload", help: "reload the page", keys: &["f"] },
    Binding { action: "exportMd", group: "Page", label: "save markdown", help: "copy the page's markdown and images to a chosen directory", keys: &["m"] },
    Binding { action: "toggleMd", group: "Page", label: "markdown / page", help: "toggle between the captured markdown and the original page", keys: &["v"] },
    Binding { action: "openSource", group: "Page", label: "markdown source", help: "on a rendered markdown document, open the page it came from", keys: &["M"] },
    Binding { action: "fillPassword", group: "Page", label: "fill password", help: "ask the extension host for this site's credentials and fill the login form", keys: &["b"] },
    Binding { action: "find", group: "Page", label: "find in page", help: "find text in the page (skips skiff's status bar)", keys: &["/"] },
    Binding { action: "yank", group: "Page", label: "copy url / title / md path", help: "yy copies the page url (the original url in a markdown view), yt the title, ym the captured markdown storage path", keys: &["y"] },
    Binding { action: "close", group: "Page", label: "close page", help: "close the current tab (marks read)", keys: &["z"] },
    Binding { action: "closeUnread", group: "Page", label: "close page, mark unread, back to index", help: "close the current tab, mark it unread, and return to the index", keys: &["Z"] },
    Binding { action: "restoreClosed", group: "Page", label: "restore closed page", help: "reopen the most recently closed page; press again for older closed pages", keys: &["X"] },
    Binding { action: "readerToc", group: "Reader", label: "contents", help: "open the table of contents as an omnibar command", keys: &["t"] },
    Binding { action: "readerNext", group: "Reader", label: "next chapter", help: "jump to the next chapter (next page for a document without chapters)", keys: &["]"] },
    Binding { action: "readerPrev", group: "Reader", label: "previous chapter", help: "jump to the previous chapter (previous page without chapters)", keys: &["["] },
    Binding { action: "readerZoomIn", group: "Reader", label: "zoom in", help: "zoom the document in", keys: &["="] },
    Binding { action: "readerZoomOut", group: "Reader", label: "zoom out", help: "zoom the document out", keys: &["-"] },
    Binding { action: "readerZoomReset", group: "Reader", label: "fit width", help: "reset zoom to fit the page width", keys: &["_"] },
];

/// Parse a key spec (`"a"`, `"S"`, `"?"`, `"Alt+s"`, `"Space"`, `"Alt+Shift+s"`) into the byte and
/// Alt flag the pre-key handler sees. Shift is carried by the byte (an uppercase ASCII letter): the
/// pre-key event restores the shifted glyph and keeps only the Alt bit as a separate flag. `None` for
/// anything malformed or non-ASCII — the key table is ASCII.
pub fn parse_key(spec: &str) -> Option<(u8, bool)> {
    let s = spec.trim();
    if s.is_empty() {
        return None;
    }
    let mut alt = false;
    let mut shift = false;
    let mut rest = s;
    loop {
        if let Some(r) = rest.strip_prefix("Alt+") {
            alt = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("Shift+") {
            shift = true;
            rest = r;
        } else {
            break;
        }
    }
    let mut byte = match rest {
        "Space" | "space" | "SPC" | " " => b' ',
        _ => {
            let mut chars = rest.chars();
            let c = chars.next()?;
            if chars.next().is_some() || !c.is_ascii() {
                return None;
            }
            c as u8
        }
    };
    if shift && byte.is_ascii_lowercase() {
        byte = byte.to_ascii_uppercase();
    }
    Some((byte, alt))
}

/// The spec strings an override map binds to `action`, validated and in map order.
pub fn override_keys(overrides: &Map<String, Value>, action: &str) -> Vec<String> {
    overrides
        .iter()
        .filter_map(|(key, value)| {
            let name = value.as_str()?;
            (name == action && parse_key(key).is_some()).then(|| key.trim().to_string())
        })
        .collect()
}

/// The keys each default action answers to after `keybindings` overrides.
pub fn effective_keys(overrides: &Map<String, Value>, binding: &Binding) -> Vec<String> {
    let over = override_keys(overrides, binding.action);
    if over.is_empty() {
        binding.keys.iter().map(|s| s.to_string()).collect()
    } else {
        over
    }
}

/// Effective key -> action pairs: default keys, then overrides. An overridden action's default
/// keys are removed, so a rebind moves the action instead of adding a second key.
pub fn effective_map(overrides: &Map<String, Value>) -> Vec<((u8, bool), &'static str)> {
    let mut out: Vec<((u8, bool), &'static str)> = Vec::new();
    let overridden: Vec<&str> = DEFAULTS
        .iter()
        .filter(|b| !override_keys(overrides, b.action).is_empty())
        .map(|b| b.action)
        .collect();
    for b in DEFAULTS {
        if overridden.contains(&b.action) {
            continue;
        }
        for spec in b.keys {
            if let Some(parsed) = parse_key(spec) {
                out.push((parsed, b.action));
            }
        }
    }
    for b in DEFAULTS {
        for spec in override_keys(overrides, b.action) {
            if let Some(parsed) = parse_key(&spec) {
                out.push((parsed, b.action));
            }
        }
    }
    out
}

/// JSON for `/keymap` and the page-side help overlay: every default action, its effective keys, and
/// the groups in declaration order.
pub fn effective_json(overrides: &Map<String, Value>) -> Value {
    let bindings: Vec<Value> = DEFAULTS
        .iter()
        .map(|b| {
            let sequence: Vec<Value> = sequence_for(b.action)
                .unwrap_or(&[])
                .iter()
                .map(|item| json!({ "key": item.key, "label": item.label }))
                .collect();
            json!({
                "action": b.action,
                "group": b.group,
                "label": b.label,
                "help": b.help,
                "keys": effective_keys(overrides, b),
                "default": b.keys,
                "sequence": sequence,
            })
        })
        .collect();
    let overrides = Value::Object(overrides.clone());
    json!({ "bindings": bindings, "overrides": overrides })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_default_key() {
        for b in DEFAULTS {
            for spec in b.keys {
                assert!(parse_key(spec).is_some(), "{}: {spec}", b.action);
            }
        }
    }

    #[test]
    fn alt_shift_keeps_the_shifted_glyph_and_the_alt_flag() {
        assert_eq!(parse_key("Alt+Shift+s"), Some((b'S', true)));
        assert_eq!(parse_key("Alt+Shift+o"), Some((b'O', true)));
        assert_eq!(parse_key("Alt+Shift+w"), Some((b'W', true)));
        assert_eq!(parse_key("Shift+s"), Some((b'S', false)));
    }

    #[test]
    fn an_override_moves_the_action_instead_of_adding_a_key() {
        let mut overrides = Map::new();
        overrides.insert("u".into(), json!("halfUp"));
        let map = effective_map(&overrides);
        assert!(map.contains(&((b'u', false), "halfUp")));
        assert!(!map.iter().any(|((k, _), a)| *a == "halfUp" && *k == b'e'));
        assert!(map.iter().any(|((k, alt), act)| *k == b'a' && *act == "index" && !*alt));
    }

    #[test]
    fn effective_json_carries_effective_and_default_keys() {
        let mut overrides = Map::new();
        overrides.insert("u".into(), json!("halfUp"));
        let v = effective_json(&overrides);
        let half = v["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["action"] == "halfUp")
            .unwrap();
        assert_eq!(half["keys"], json!(["u"]));
        assert_eq!(half["default"], json!(["e"]));
    }

    #[test]
    fn the_yank_binding_carries_its_sequence_and_empty_for_others() {
        let v = effective_json(&Map::new());
        let bindings = v["bindings"].as_array().unwrap();
        let yank = bindings.iter().find(|b| b["action"] == "yank").unwrap();
        let keys: Vec<&str> = yank["sequence"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, ["y", "t", "m"]);
        let reload = bindings.iter().find(|b| b["action"] == "reload").unwrap();
        assert_eq!(reload["sequence"], json!([]));
    }

    #[test]
    fn x_is_the_default_restore_closed_key() {
        let binding = DEFAULTS
            .iter()
            .find(|b| b.action == "restoreClosed")
            .expect("restoreClosed default");
        assert_eq!(binding.keys, ["X"]);
        assert_eq!(parse_key("X"), Some((b'X', false)));
    }
}
