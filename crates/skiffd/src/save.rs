//! File a link without opening it (mudra's `collect`, which is how a link gets saved).
//!
//! The point of the flow is that saving a link costs one row, not one rendering: the page is filed at
//! once — a closed row in the context's instance, exactly like a tab that was opened and shut — and the
//! title and the picture are taken afterwards, by a child that does not hold the store.
//!
//! Why a child: an off-screen capture needs CEF initialised (ADR-0007), and this process does not
//! initialise CEF — it owns the store. The two cannot swap places inside one process, so `skiffd collect`
//! runs as a separate invocation of the same binary and answers one JSON line. It never opens the store,
//! so there is no lock to fight over: the row is written here, the picture is written there.
//!
//! A capture that fails is not a failure to save. The link is already filed, the row is what the reader
//! asked for, and the missing picture is a missing picture.

use std::path::Path;

use serde_json::{Value, json};
use skiff_store::SkiffStore;

/// A url as a row wants it: an address someone typed or pasted, with a scheme if they left it off.
pub fn normalize(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() || url.contains("://") || url.starts_with("about:") {
        url.to_string()
    } else if url.starts_with("localhost") || url.starts_with("127.0.0.1") {
        format!("http://{url}")
    } else {
        format!("https://{url}")
    }
}

/// File `url` and, unless told not to, take its title and picture.
///
/// `control` is the browser process's control socket when the caller knows it: a running browser
/// captures inside its own process, sharing the profile/session with the windows. Without one (or
/// with no browser alive) the capture falls back to an offline collector invocation.
pub fn save(
    store: &mut SkiffStore,
    data_dir: &Path,
    url: &str,
    title: Option<&str>,
    no_thumb: bool,
    ctx: Option<&str>,
    control: Option<&Path>,
) -> Result<Value, String> {
    let url = normalize(url);
    if url.is_empty() {
        return Err("need a url".into());
    }
    let ctx = match ctx.map(str::trim).filter(|c| !c.is_empty()) {
        Some(ctx) => ctx.to_string(),
        None => crate::verbs::ctx_name(store)?,
    };
    // A page row belongs to an instance, and the instance row is the context's identity in the store —
    // not a claim that a process exists. Filing into a context that never opened a window creates the
    // row, which is what makes "save this link" mean something on a cold store.
    let instance = store.config_row(&ctx).map_err(|e| e.to_string())?;
    let page = store
        .collect_page(instance.id, &url, now_ms())
        .map_err(|e| e.to_string())?;

    let mut title_now = String::new();
    if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
        store
            .set_page_title(page, title)
            .map_err(|e| e.to_string())?;
        title_now = title.to_string();
    }

    let mut thumb = String::new();
    let mut colour = String::new();
    let mut background = String::new();
    if !no_thumb {
        let out = crate::pages::thumb_path(data_dir, page);
        if let Some(parent) = out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match capture(&url, &out, control, Some(page)) {
            Ok(got) => {
                thumb = out.to_string_lossy().into_owned();
                colour = got
                    .get("colour")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                background = got
                    .get("background")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let got_title = got
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string);
                // Only fill a title the reader did not give: the row is theirs once it exists.
                if title_now.is_empty()
                    && let Some(title) = got_title.clone()
                {
                    store
                        .set_page_title(page, &title)
                        .map_err(|e| e.to_string())?;
                    title_now = title;
                }
                let colors: Vec<String> = got
                    .get("colors")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let update = crate::pages::MetaUpdate {
                    title: if title_now.is_empty() {
                        None
                    } else {
                        Some(title_now.clone())
                    },
                    url: Some(url.clone()),
                    collected_at: Some(now_ms()),
                    background: Some(background.clone()),
                    colors: Some(colors),
                };
                if let Err(why) = crate::pages::merge_meta(data_dir, page, update) {
                    eprintln!("skiffd: page meta not stored: {why}");
                }
            }
            // Filed, picture missing: say so and keep going.
            Err(why) => eprintln!("skiffd: thumbnail not taken: {why}"),
        }
    }

    Ok(json!({
        "ok": true,
        "page_id": page,
        "ctx": ctx,
        "url": url,
        "title": title_now,
        "thumb": thumb,
        "colour": colour,
        "background": background,
    }))
}

/// One off-screen capture: through the running browser process when one is alive (same profile and
/// session as the windows), otherwise a separate invocation of this binary.
pub(crate) fn capture(
    url: &str,
    out: &Path,
    control: Option<&Path>,
    page_id: Option<u64>,
) -> Result<Value, String> {
    #[cfg(feature = "window")]
    if let Some(control) = control
        && skiff_window::host::alive(control)
    {
        let answer = skiff_window::host::request_with_timeout(
            control,
            &json!({
                "verb": "/osr_capture",
                "url": url,
                "out": out.to_string_lossy(),
                "scripts": false,
                "page_id": page_id.unwrap_or(0),
            }),
            std::time::Duration::from_secs(32),
        )?;
        if answer.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(answer);
        }
        let why = answer
            .get("err")
            .and_then(Value::as_str)
            .unwrap_or("capture refused");
        return Err(format!(
            "the browser process could not capture the page: {why}"
        ));
    }
    #[cfg(not(feature = "window"))]
    let _ = (control, page_id);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let output = std::process::Command::new(exe)
        .arg("collect")
        .arg(url)
        .arg("--out")
        .arg(out)
        .output()
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The collector prints one JSON line; CEF's own chatter goes to stderr.
    let line = stdout
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with('{'))
        .ok_or_else(|| format!("collector said nothing (exit {})", output.status))?;
    let got: Value = serde_json::from_str(line.trim()).map_err(|e| e.to_string())?;
    if got.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(line.trim().to_string());
    }
    Ok(got)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_gets_a_scheme_only_when_it_has_none() {
        assert_eq!(normalize("example.test/a"), "https://example.test/a");
        assert_eq!(normalize("  http://x.test  "), "http://x.test");
        assert_eq!(
            normalize("127.0.0.1:8792/a.html"),
            "http://127.0.0.1:8792/a.html"
        );
        assert_eq!(normalize("about:blank"), "about:blank");
        assert_eq!(normalize(""), "");
    }
}
