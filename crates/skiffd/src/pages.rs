//! Per-page capture files under `<data>/pages/<id>/`.
//!
//! One directory per page row holds everything a capture produces:
//!
//!   index.md       the page as markdown, relative images pointing at `assets/`
//!   index.yaml     title, url, collected_at, background and palette colours
//!   thumbnail.webp the rail's hover preview (lossy WebP, 1280×900)
//!   assets/        page images, content-addressed by sha256 (`<hash>.<ext>`)
//!
//! The daemon owns this directory: the browser process renders (thumbnail + markdown text),
//! the daemon downloads images, hashes them and writes the files, so there is one writer and
//! no lock across processes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};

/// YAML here is a flat map we write and read ourselves: quoted JSON scalars and one flow array,
/// which is valid YAML. Keeping it parseable without a dependency beats pulling in a full YAML
/// parser for six keys.
static META_LOCK: Mutex<()> = Mutex::new(());

/// The metadata an `index.yaml` carries. Empty / `None` means "not known yet".
#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub title: String,
    pub url: String,
    pub collected_at: u64,
    pub background: String,
    pub colors: Vec<String>,
}

/// The fields a caller wants to merge (only `Some`/non-empty values overwrite).
#[derive(Clone, Debug, Default)]
pub struct MetaUpdate {
    pub title: Option<String>,
    pub url: Option<String>,
    pub collected_at: Option<u64>,
    pub background: Option<String>,
    pub colors: Option<Vec<String>>,
}

pub fn dir(data_dir: &Path, page_id: u64) -> PathBuf {
    data_dir.join("pages").join(page_id.to_string())
}

pub fn md_path(data_dir: &Path, page_id: u64) -> PathBuf {
    dir(data_dir, page_id).join("index.md")
}

pub fn yaml_path(data_dir: &Path, page_id: u64) -> PathBuf {
    dir(data_dir, page_id).join("index.yaml")
}

pub fn thumb_path(data_dir: &Path, page_id: u64) -> PathBuf {
    dir(data_dir, page_id).join("thumbnail.webp")
}

pub fn assets_dir(data_dir: &Path, page_id: u64) -> PathBuf {
    dir(data_dir, page_id).join("assets")
}

/// A capture has happened when both the picture and the metadata file are on disk.
pub fn captured(data_dir: &Path, page_id: u64) -> bool {
    thumb_path(data_dir, page_id).is_file() && yaml_path(data_dir, page_id).is_file()
}

/// Whether this page has an `index.md` that belongs to `url` (same base URL).
pub fn md_ready(data_dir: &Path, page_id: u64, url: &str) -> bool {
    if !md_path(data_dir, page_id).is_file() {
        return false;
    }
    let meta = read_meta(data_dir, page_id);
    !meta.url.is_empty() && url_base(&meta.url) == url_base(url)
}

fn url_base(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// Read `index.yaml`. Missing/garbled fields come back empty rather than as an error: a reader
/// asking for a palette must not fail because the file is half-written.
pub fn read_meta(data_dir: &Path, page_id: u64) -> Meta {
    let mut meta = Meta::default();
    let Ok(text) = std::fs::read_to_string(yaml_path(data_dir, page_id)) else {
        return meta;
    };
    for line in text.lines() {
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let value = raw.trim();
        match key.trim() {
            "title" => meta.title = yaml_string(value),
            "url" => meta.url = yaml_string(value),
            "collected_at" => meta.collected_at = value.parse().unwrap_or(0),
            "background" => meta.background = yaml_string(value),
            "colors" => {
                meta.colors = serde_json::from_str::<Vec<String>>(value).unwrap_or_default()
            }
            _ => {}
        }
    }
    meta
}

fn yaml_string(value: &str) -> String {
    if let Ok(s) = serde_json::from_str::<String>(value) {
        s
    } else {
        value.trim_matches('"').to_string()
    }
}

fn write_meta_file(data_dir: &Path, page_id: u64, meta: &Meta) -> Result<(), String> {
    let path = yaml_path(data_dir, page_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let s = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());
    let colors = serde_json::to_string(&meta.colors).unwrap_or_else(|_| "[]".to_string());
    let body = format!(
        "title: {}\nurl: {}\ncollected_at: {}\nbackground: {}\ncolors: {}\n",
        s(&meta.title),
        s(&meta.url),
        meta.collected_at,
        s(&meta.background),
        colors
    );
    let tmp = path.with_extension("yaml.tmp");
    std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Merge metadata fields into `index.yaml`. Serialized through one process-wide lock because the
/// capture thread (palette/title) and the markdown worker (url/collected_at) can land together.
pub fn merge_meta(data_dir: &Path, page_id: u64, update: MetaUpdate) -> Result<(), String> {
    let _guard = META_LOCK.lock().map_err(|_| "page meta lock poisoned".to_string())?;
    let mut meta = read_meta(data_dir, page_id);
    if let Some(title) = update.title.filter(|t| !t.trim().is_empty()) {
        meta.title = title;
    }
    if let Some(url) = update.url.filter(|t| !t.trim().is_empty()) {
        meta.url = url;
    }
    if let Some(at) = update.collected_at {
        meta.collected_at = at;
    }
    if let Some(background) = update.background.filter(|t| !t.trim().is_empty()) {
        meta.background = background;
    }
    if let Some(colors) = update.colors.filter(|c| !c.is_empty()) {
        meta.colors = colors;
    }
    write_meta_file(data_dir, page_id, &meta)
}

/// Persist a captured markdown document: download every referenced image, store it
/// content-addressed under `assets/`, rewrite the `skiff-asset:<n>` tokens to relative
/// `assets/<hash>.<ext>` links (falling back to the original url when a fetch fails), write
/// `index.md` and merge `url` / `title` / `collected_at` into `index.yaml`.
///
/// Returns the number of markdown bytes written.
pub fn save_capture_md(
    data_dir: &Path,
    page_id: u64,
    url: &str,
    title: &str,
    markdown: &str,
    assets: &[String],
    proxy: Option<&str>,
) -> Result<usize, String> {
    let root = dir(data_dir, page_id);
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let assets_path = assets_dir(data_dir, page_id);
    std::fs::create_dir_all(&assets_path)
        .map_err(|e| format!("{}: {e}", assets_path.display()))?;

    let mut dests: Vec<String> = Vec::with_capacity(assets.len());
    for raw in assets.iter().take(64) {
        let link = match store_asset(&assets_path, raw, proxy) {
            Ok(link) => link,
            Err(_) => raw.clone(),
        };
        dests.push(link);
    }
    let body = rewrite_tokens(markdown, &dests);
    let path = md_path(data_dir, page_id);
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, &body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;

    merge_meta(
        data_dir,
        page_id,
        MetaUpdate {
            title: Some(title.to_string()),
            url: Some(url.to_string()),
            collected_at: Some(now_ms()),
            ..MetaUpdate::default()
        },
    )?;
    Ok(body.len())
}

/// Replace the capture tokens (`skiff-asset:<n>)`) with the resolved link, longest index first so
/// `skiff-asset:1` cannot clip `skiff-asset:10`.
fn rewrite_tokens(markdown: &str, dests: &[String]) -> String {
    let mut out = markdown.to_string();
    for i in (0..dests.len()).rev() {
        let token = format!("skiff-asset:{i})");
        if out.contains(&token) {
            out = out.replace(&token, &format!("{})", dests[i]));
        }
    }
    out
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn store_asset(assets_path: &Path, url: &str, proxy: Option<&str>) -> Result<String, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("not an http image".into());
    }
    let (bytes, mime) = fetch_asset(url, proxy)?;
    if bytes.is_empty() {
        return Err("empty image".into());
    }
    let ext = image_ext(&mime, url).ok_or_else(|| format!("unsupported image type {mime}"))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let name = format!("{hex}.{ext}");
    let target = assets_path.join(&name);
    if !target.is_file() {
        let tmp = assets_path.join(format!(".{hex}.tmp"));
        std::fs::write(&tmp, &bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    Ok(format!("assets/{name}"))
}

fn fetch_asset(url: &str, proxy: Option<&str>) -> Result<(Vec<u8>, String), String> {
    let mut builder = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("skiff/0.3 (+capture)");
    if let Some(proxy) = proxy.filter(|p| !p.trim().is_empty()) {
        let spec = if proxy.contains("://") {
            proxy.to_string()
        } else {
            format!("http://{proxy}")
        };
        if let Ok(parsed) = ureq::Proxy::new(&spec) {
            builder = builder.proxy(Some(parsed));
        }
    }
    let agent: ureq::Agent = builder.build().into();
    let mut response = agent
        .get(url)
        .header("Accept", "image/*,*/*;q=0.5")
        .call()
        .map_err(|e| format!("fetch {url}: {e}"))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("fetch {url}: HTTP {status}"));
    }
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(12 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("fetch {url}: {e}"))?;
    Ok((bytes, mime))
}

fn image_ext(mime: &str, url: &str) -> Option<String> {
    let by_mime = match mime {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/svg+xml" => Some("svg"),
        "image/bmp" => Some("bmp"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("ico"),
        "image/avif" => Some("avif"),
        _ => None,
    };
    if let Some(ext) = by_mime {
        return Some(ext.to_string());
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let suffix = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match suffix.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif" => Some(suffix),
        _ => None,
    }
}

/// Copy `index.md` and `assets/` into `dest` (`m`'s save-as). The chosen directory receives the
/// document and its image folder; assets are content-addressed, so merging into an existing
/// directory cannot collide. Returns the number of files written.
pub fn save_as(data_dir: &Path, page_id: u64, dest: &Path) -> Result<usize, String> {
    let md = md_path(data_dir, page_id);
    if !md.is_file() {
        return Err("no markdown captured yet".into());
    }
    if !dest.is_dir() {
        return Err(format!("not a directory: {}", dest.display()));
    }
    let mut files = 0usize;
    std::fs::copy(&md, dest.join("index.md"))
        .map_err(|e| format!("{}: {e}", dest.join("index.md").display()))?;
    files += 1;
    let src_assets = assets_dir(data_dir, page_id);
    if src_assets.is_dir() {
        let target_dir = dest.join("assets");
        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("{}: {e}", target_dir.display()))?;
        if let Ok(entries) = std::fs::read_dir(&src_assets) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name() else { continue };
                let target = target_dir.join(name);
                if std::fs::copy(&path, &target).is_ok() {
                    files += 1;
                }
            }
        }
    }
    Ok(files)
}

/// Palette reader for `/page_palette`: the fields the rail asks for, in the shape it expects.
pub fn palette_json(meta: &Meta) -> serde_json::Value {
    serde_json::json!({
        "background": meta.background,
        "colors": meta.colors,
    })
}

/// Mutable map of metadata for inspection/tests (kept tiny on purpose).
pub fn meta_map(data_dir: &Path, page_id: u64) -> BTreeMap<String, String> {
    let meta = read_meta(data_dir, page_id);
    let mut map = BTreeMap::new();
    map.insert("title".into(), meta.title);
    map.insert("url".into(), meta.url);
    map.insert("background".into(), meta.background);
    map.insert("collected_at".into(), meta.collected_at.to_string());
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_round_trips_through_merge() {
        let dir = tempfile::TempDir::new().unwrap_or_else(|_| std::process::exit(1));
        let base = dir.path();
        merge_meta(
            base,
            7,
            MetaUpdate {
                title: Some("A title: with colon".into()),
                url: Some("https://x.test/a".into()),
                collected_at: Some(1234),
                background: Some("#2b4f7f".into()),
                colors: Some(vec!["#aabbcc".into(), "#ddeeff".into()]),
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let got = read_meta(base, 7);
        assert_eq!(got.title, "A title: with colon");
        assert_eq!(got.url, "https://x.test/a");
        assert_eq!(got.collected_at, 1234);
        assert_eq!(got.background, "#2b4f7f");
        assert_eq!(got.colors, vec!["#aabbcc", "#ddeeff"]);
        // a later merge keeps fields it did not name
        merge_meta(
            base,
            7,
            MetaUpdate {
                title: Some("New".into()),
                ..MetaUpdate::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let got = read_meta(base, 7);
        assert_eq!(got.title, "New");
        assert_eq!(got.url, "https://x.test/a");
    }

    #[test]
    fn capture_tokens_are_rewritten_longest_first() {
        let md = "![a](skiff-asset:0) ![b](skiff-asset:1) ![c](skiff-asset:10)";
        let dests = vec!["assets/x.png".to_string(), "https://r.test/1.jpg".to_string()];
        // Only 0 and 1 exist; 10 must not be clipped by the 1 replacement when a caller passed 10.
        let out = rewrite_tokens(md, &dests);
        assert_eq!(
            out,
            "![a](assets/x.png) ![b](https://r.test/1.jpg) ![c](skiff-asset:10)"
        );
        let many: Vec<String> = (0..11).map(|i| format!("assets/{i}.png")).collect();
        let out = rewrite_tokens(md, &many);
        assert!(out.contains("assets/0.png"));
        assert!(out.contains("assets/1.png"));
        assert!(out.contains("assets/10.png"));
    }

    #[test]
    fn image_ext_prefers_mime_then_suffix() {
        assert_eq!(image_ext("image/webp", "https://x.test/a.png").as_deref(), Some("webp"));
        assert_eq!(image_ext("", "https://x.test/a.JPG?x=1").as_deref(), Some("jpg"));
        assert_eq!(image_ext("text/html", "https://x.test/a.html"), None);
    }

    #[test]
    fn md_ready_requires_the_same_base_url() {
        let dir = tempfile::TempDir::new().unwrap_or_else(|_| std::process::exit(1));
        let base = dir.path();
        std::fs::create_dir_all(assets_dir(base, 3)).unwrap_or_else(|_| std::process::exit(1));
        std::fs::write(md_path(base, 3), "# x\n").unwrap_or_else(|_| std::process::exit(1));
        merge_meta(
            base,
            3,
            MetaUpdate {
                url: Some("https://x.test/post#top".into()),
                ..MetaUpdate::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(md_ready(base, 3, "https://x.test/post#frag"));
        assert!(!md_ready(base, 3, "https://x.test/other"));
    }
}
