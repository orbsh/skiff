//! skiff-store — the okm collection layer for skiffd, implementing the
//! layout contract in `docs/SCHEMA.md` (R1 acceptance spec).
//!
//! Namespaces follow the SCHEMA declaration order. The page_tag link is a
//! relation table of its own (ns 3): the pair is the key and the reverse read
//! is a lead face over the same bytes (okm ADR-0051 + ADR-0054), so neither
//! direction carries a copy of identity and no row has to be kept in step.
//!
//! Payload notes that bind to okm's field whitelist (u8/u16/u32/u64,
//! i8/i16/i32/i64, String, Bytes, [u8;N], Quant, VarInt, Enum, Offset):
//! there is no `bool` and no payload `Option`, so flags are `u8` 0/1 and
//! "absent" timestamps are the `0` sentinel (real epoch-zero is outside
//! the wall-clock domain).
//!
//! Engine note: `FjallStore` clones share the underlying keyspace
//! (Arc-inner), so one `Database` fans out to every `Collection` handle.
//!
//! Feature note: the `engine` feature (default) adds the fjall assembly
//! points and lifecycle. Without it (`default-features = false`, how the
//! wasm panel consumes this crate) the crate is the schema layer only —
//! keys, documents, junction type, index markers, ns constants — every
//! byte-level fact shared single-source with mudrad, no engine types
//! (fjall does not compile for wasm32).

use okm_core::{Bytes, DocumentEncode, KeyEncode, Quant};
#[cfg(feature = "engine")]
use okm_core::{Collection, FjallStore, PrefixProbe, parts};

#[cfg(feature = "engine")]
use std::path::Path;

#[cfg(feature = "engine")]
pub mod lifecycle;
#[cfg(feature = "engine")]
pub use lifecycle::{TargetInfo, UpsertMode};

/// The store's error: okm's own refusal (ADR-0037/0038), re-exported so
/// the store's signatures name one type.
///
/// Absence and failure are different answers: every read verb here
/// answers `StoreResult<Option<_>>` / `StoreResult<Vec<_>>`, and every
/// write verb answers `StoreResult<()>` or `StoreResult<bool>`. mudrad's
/// verb layer answers `Result<_, String>`, so the daemon maps this into
/// its own error at the boundary (`.map_err(err_text)?`) — the typed
/// refusal stays visible all the way to the HTTP edge.
#[cfg(feature = "engine")]
pub use okm_core::Error as StoreError;

/// `Result` in the store's spelling — see [`StoreError`].
#[cfg(feature = "engine")]
pub type StoreResult<T> = std::result::Result<T, StoreError>;

// ================= keys =================

/// Tag identity: surrogate id only (tree position lives on the row).
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct TagKey {
    pub id: u32,
}

/// Page identity: surrogate id.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct PageKey {
    pub id: u64,
}

/// Instance identity: surrogate id (profile is an attribute, not identity).
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct InstanceKey {
    pub id: u32,
}

/// SiteWidth identity: surrogate id (`site` is indexed, never a key).
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct SiteWidthKey {
    pub id: u32,
}

/// Event identity: surrogate id, monotone — the replay cursor domain
/// (ADR-extension-protocol §4: consumers own their cursor, the log never
/// reorders what the single writer assigned).
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct EventKey {
    pub id: u64,
}

/// Modifier identity: surrogate id. `name` is the upsert identity (indexed),
/// never key materialized — the surrogate key discipline every table here
/// follows.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct ModifierKey {
    pub id: u64,
}

/// Extension-hook identity: surrogate id, `name` is the upsert identity.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct ExtensionKey {
    pub id: u64,
}

/// Page-profile identity: surrogate id, `name` is the upsert identity.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct ProfileKey {
    pub id: u64,
}

/// Proxy-rule identity: surrogate id, `name` is the upsert identity.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct ProxyRuleKey {
    pub id: u64,
}

/// Ad-filter identity: surrogate id, `filter` is the upsert identity
/// (indexed) — same discipline as `ModifierKey`.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct AdRuleKey {
    pub id: u64,
}

/// State identity: a fixed slot from the closed set in [`state`].
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct StateKey {
    pub slot: u8,
}

// ================= Tag (ns 1) =================

/// Bare-name addressing is a func index: the query side calls the same
/// path, so normalization cannot drift between write and read.
fn tag_name(tag: &Tag) -> [String; 1] {
    [tag.name.clone()]
}

/// A tag-forest node. `parent_id = -1` is the root sentinel (no real
/// parent). Flags are u8 0/1. `rank` orders siblings (`0` = unranked).
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(TagKey)]
#[ok_ns(1)]
#[ok_index(by_parent { fields(parent_id) })]
#[ok_index(by_name { func(tag_name) })]
pub struct Tag {
    pub parent_id: i32,
    pub name: String,
    pub alias: String,
    pub isolated: u8,
    pub required: u8,
    pub hidden: u8,
    pub deleted: u8,
    pub rank: i32,
    pub note: String,
}

/// The query side of the title lookup: lowercased, whitespace-split.
/// A token is whatever was typed, one character included — that is what
/// keeps recall free of a length floor.
fn query_tokens(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

// ================= Page (ns 2) =================

/// Target reverse lookup is a func index over the CDP string id
/// (`/open {tabId}` and `focus_page` resolve rows by it).
fn page_target(page: &Page) -> [String; 1] {
    [page.target_id.clone()]
}

/// URL identity is a func index over the base url: a `#fragment` is a position inside the same
/// document, not another page, so the lookup key and the index entry drop it together.
fn page_url(page: &Page) -> [String; 1] {
    [url_base(&page.url).to_string()]
}

/// `url` without its `#fragment` — the address identity compares on.
pub fn url_base(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// Whether `url` names a document skiff reads (`.pdf` / `.epub` / `.md`, query and fragment ignored).
///
/// Documents are not ordinary pages: one root per document, one view row per pane (ADR-0012), so
/// the page URL identity in [`SkiffStore::page_by_url`] leaves them alone.
pub fn is_document_url(url: &str) -> bool {
    let base = url_base(url);
    let path = base.split('?').next().unwrap_or(base);
    let lower = path.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://"))
        && (lower.ends_with(".pdf") || lower.ends_with(".epub") || lower.ends_with(".md"))
}

/// Host substring of a URL — the site-width join key.
pub fn url_site(url: &str) -> String {
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    after_scheme.split('/').next().unwrap_or("").to_string()
}

/// An open (or historically closed) browser page.
///
/// Timestamps are u64 wall-clock millis with `0` = never/absent.
/// `deleted_at != 0` is the soft-delete marker; only closed pages may be
/// deleted (an app-layer rule — every read path carries the filter).
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(PageKey)]
#[ok_ns(2)]
#[ok_index(by_instance { fields(instance_id) })]
#[ok_index(by_parent { fields(parent_id) })]
#[ok_index(by_target { func(page_target) })]
#[ok_index(by_url { func(page_url) })]
pub struct Page {
    pub instance_id: u32,
    pub target_id: String,
    pub url: String,
    pub title: String,
    pub position: u32,
    pub opened_at: u64,
    pub closed_at: u64,
    pub deleted_at: u64,
    pub parent_id: u64,
}

// ================= page_tag relation (ns 3) =================

/// Page↔Tag link: the pair IS the key (okm ADR-0051). `page` leads, so "tags
/// of a page" is one prefix read; the declared lead face orders the same key
/// bytes by `tag` for the reverse read, so `tag` is never copied into a
/// payload column and cannot disagree with the key.
/// Cross-tree multi-select = multiple links; within-tree single-select is
/// app law.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct PageTagKey {
    pub page: u64,
    pub tag: u32,
}

/// The link owns no payload: it exists, or it does not.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(PageTagKey)]
#[ok_ns(3)]
#[ok_lead(by_tag { fields(tag) })]
pub struct PageTag {}

// ================= Instance (ns 4) =================

fn instance_profile(inst: &Instance) -> [String; 1] {
    [inst.profile.clone()]
}

/// A chromium instance bound to one situation leaf. `running` is 0/1;
/// the row is advisory — `/proc` liveness probes are mudrad's job.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(InstanceKey)]
#[ok_ns(4)]
#[ok_index(by_profile { func(instance_profile) })]
pub struct Instance {
    pub profile: String,
    pub port: u32,
    pub pid: u32,
    pub running: u8,
    pub proxy: String,
    pub extensions: String,
}

// ================= SiteWidth (ns 5) =================

fn site_name(sw: &SiteWidth) -> [String; 1] {
    [sw.site.clone()]
}

/// Remembered window width per site. `site` stays a func index (variable
/// length, never key materialized); `proportion` is a 0..1 float on the
/// Quant fixed-point wire.
#[derive(DocumentEncode, Clone, PartialEq, Debug, Default)]
#[ok_ref(SiteWidthKey)]
#[ok_ns(5)]
#[ok_index(by_site { func(site_name) })]
pub struct SiteWidth {
    pub site: String,
    pub proportion: Quant<4>,
}

// ================= State (ns 6) =================

pub mod state {
    //! Closed slot set for the State collection. Slot ids are a
    //! persistent contract — append only, never renumber.
    pub const CURRENT_CONTEXT: u8 = 1;
    pub const WALKER_MODE: u8 = 2;
    pub const OP_MOD: u8 = 3;
    pub const SORT: u8 = 4;
    pub const DEV_MODE: u8 = 5;
    /// Retired 2026-12-14: a store-wide invalidation counter. skiff is one process, so the writer is
    /// also the notifier. The slot stays reserved — slot ids are append-only.
    pub const EPOCH: u8 = 6;
    pub const PAGE_ID: u8 = 7;
    pub const TAG_ID: u8 = 8;
    pub const INSTANCE_ID: u8 = 9;
    pub const SITE_WIDTH_ID: u8 = 10;
    pub const PANEL_PID: u8 = 11;
    /// Retired 2026-12-22: the History table is gone (address-bar search reads Page titles).
    /// The slot stays reserved — slot ids are append-only.
    pub const HISTORY_ID: u8 = 12;
    pub const EVENT_ID: u8 = 13;
    pub const HOOK_ID: u8 = 14;
    pub const AD_RULE_ID: u8 = 15;
    pub const EXTRACT_RULE_ID: u8 = 16;
    pub const SETTING_ID: u8 = 17;
    /// Extension-hook rows (ns 18): the config block moved out of config.kdl.
    pub const EXTENSION_ID: u8 = 19;
    /// Page-profile rows (ns 19): reader format rules by page/domain.
    pub const PROFILE_ID: u8 = 20;
    /// Proxy-rule rows (ns 20): per-domain proxy selection.
    pub const PROXY_ID: u8 = 21;
    /// One-shot marker for the built-in page-profile defaults (blog/WeChat markdown rules).
    pub const PROFILE_SEEDED: u8 = 22;
    /// Extraction pipeline hooks (ns 21): match conditions and JS source keyed by an extraction
    /// rule key, split off ExtractRule so ns 15's shape stays unchanged (ADR-0014).
    pub const EXTRACT_HOOK_ID: u8 = 23;
    /// The pages the browser process says are on screen: JSON `{"pages":[{"id","url","title"}…]}`, written
    /// by `/session_hold` and read by `/session` alone.
    ///
    /// A state slot and not a column on a page row, because the fact is about the session: closing a
    /// window closes every row it held, and the set of pages that were open is what the next start has to
    /// restore. One slot, one writer (the daemon), one reader (`/session`).
    pub const SESSION: u8 = 18;
}

/// One opaque raw value per State slot (text settings, u64 counters, the
/// epoch). The slot decides the interpretation; the codec stays generic.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(StateKey)]
#[ok_ns(6)]
pub struct State {
    pub value: Bytes,
}

// ================= Event (ns 8) =================

/// One extension-protocol event: the append-only log half of the
/// observe plane (ADR-extension-protocol §4). `args` is the
/// self-describing JSON snapshot — consumers never call back into mudra
/// to interpret an event. No indexes: the replay path is a primary-order
/// cursor scan and nothing else reads this collection. Nothing re-scans a
/// view because a log row landed. Retention is deferred (compaction design awaits a measured
/// need); ids never reused, the log is monotone by construction.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(EventKey)]
#[ok_ns(8)]
pub struct Event {
    pub kind: String,
    pub args: String,
    pub at: u64,
}

// ================= Modifier (ns 9) =================

fn modifier_name(m: &Modifier) -> [String; 1] {
    [m.name.clone()]
}

/// One page modifier (修改器): JS as *data* shaping a page. `name` is both the
/// human handle and the upsert identity (`modifier_upsert` is idempotent on
/// it). `matches` carries the shared rule condition as a JSON object
/// (`{domain, selector, text}`, see skiffd's rule module): domain `*`/absent =
/// all, suffix or `/regex/`; optional content selector (existence) and optional
/// text (page text, or the selector's node text when a selector is given;
/// literal or `/regex/`). The column name is kept from the old ns 9 layout so
/// existing rows stay readable; `enabled` is u8 (okm's derive has no bool).
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(ModifierKey)]
#[ok_ns(9)]
#[ok_index(by_name { func(modifier_name) })]
pub struct Modifier {
    pub name: String,
    pub matches: String,
    pub code: String,
    pub enabled: u8,
    pub updated_at: u64,
}

// ================= Extension hook (ns 18) =================

fn extension_name(e: &Extension) -> [String; 1] {
    [e.name.clone()]
}

/// One external-extension hook declaration: an induction guest (`cmd`) or a
/// loopback HTTP endpoint (`url` + `on`), attached to the event log. Moved out
/// of config.kdl: the console's `hook` surface manages these rows.
///
/// `on` is a comma-separated list of event kinds (HTTP endpoints have no hello
/// schema; stdio guests still declare their own kinds through hello).
/// `idle_ttl` is seconds, `0` = never reap; `resident`/`enabled` are u8 (`okm`
/// has no bool). `condition` is the shared rule condition as JSON
/// (`{domain, selector, text}`) filtering which pages deliver events to this
/// extension. `name` is the upsert identity (indexed).
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(ExtensionKey)]
#[ok_ns(18)]
#[ok_index(by_name { func(extension_name) })]
pub struct Extension {
    pub name: String,
    pub cmd: String,
    pub url: String,
    pub on: String,
    pub idle_ttl: u64,
    pub resident: u8,
    pub enabled: u8,
    pub condition: String,
    pub updated_at: u64,
}

fn profile_name(p: &Profile) -> [String; 1] {
    [p.name.clone()]
}

/// One page profile: reader formatting (theme, typography style, text size) selected by the shared
/// rule condition (`matches` JSON `{domain, selector, text}`). The markdown reader evaluates the
/// rule in-page because it owns the rendered DOM; the daemon owns validation and the CRUD surface
/// (console `profile` surface; `matches` also carries optional `margin` / `generate_md`). `name` is
/// the upsert identity.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(ProfileKey)]
#[ok_ns(19)]
#[ok_index(by_name { func(profile_name) })]
pub struct Profile {
    pub name: String,
    pub matches: String,
    pub theme: String,
    pub style: String,
    pub font_size: u64,
    pub enabled: u8,
    pub updated_at: u64,
}

/// One proxy rule: hosts matching `domain` (`*`/empty = all, suffix like `example.com`, or
/// `/regex/`) use `proxy` (`host:port` or `scheme://host:port`). Governed through
/// `/proxy_set|list|delete`; the browser compiles enabled rows into one PAC script.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(ProxyRuleKey)]
#[ok_ns(20)]
#[ok_index(by_name { func(proxy_rule_name) })]
pub struct ProxyRule {
    pub name: String,
    pub domain: String,
    pub proxy: String,
    pub enabled: u8,
    pub updated_at: u64,
}

fn proxy_rule_name(r: &ProxyRule) -> [String; 1] {
    [r.name.clone()]
}

fn ad_filter(a: &AdRule) -> [String; 1] {
    [a.filter.clone()]
}

/// One ad filter: a `declarativeNetRequest` `urlFilter` string, managed from
/// mudra instead of a text file. The extension keeps its curated static ruleset
/// (that is what works while the daemon is down); this collection is the part a
/// person edits — one home, one verb surface, and the panel can grow a view over
/// it later.
///
/// `filter` is the upsert identity (`||ads.example^`, `*$image,domain=x`), so a
/// second `adblock add` of the same string updates the note instead of stacking
/// duplicates. `enabled` is u8 (the derive has no bool). Writing does NOT bump
/// the epoch — the extension polls `/adblock`, so there is no panel to wake.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(AdRuleKey)]
#[ok_ns(10)]
#[ok_index(by_ad_filter { func(ad_filter) })]
pub struct AdRule {
    pub filter: String,
    pub note: String,
    pub enabled: u8,
    pub updated_at: u64,
}

// ================= ExtractRule (ns 15) =================

/// Identity of one extraction rule: surrogate id, `key` is the upsert identity
/// (indexed) — the discipline every table here follows.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct ExtractRuleKey {
    pub id: u64,
}

fn extract_rule_key(rule: &ExtractRule) -> [String; 1] {
    [rule.key.clone()]
}

/// One table, two kinds of row, because one hand edits them and one read answers
/// both: `tpl:<name>` is a template for EXTRACTING a page's content, `site:<host>`
/// binds a host to a template. A site row may fill the same fields as a template
/// and win over it — the exception is written where the exception is, not as a
/// second template.
///
/// In the store, not in the config file: templates are edited from the console,
/// and the config file is for what NixOS has to own. That is the same split
/// `/adblock` already makes (managed rules in ns 10, the hand-written list in
/// `<config>/adblock.txt`).
///
/// Empty string means "not set here" for every text field, so a site row that
/// only changes `images` does not have to repeat the template's selectors.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(ExtractRuleKey)]
#[ok_ns(15)]
#[ok_index(by_key { func(extract_rule_key) })]
pub struct ExtractRule {
    /// `tpl:<name>` or `site:<host>` — the upsert identity.
    pub key: String,
    /// site rows: the template this host starts from. Template rows leave it "".
    pub template: String,
    /// CSS chain, first hit wins ("" = built-in `article, main, [role=main]`).
    pub content: String,
    /// selectors to remove from the root ("" = built-in list).
    pub drop: String,
    /// pictures narrower or shorter than this are not content.
    pub min_width: u32,
    /// keep | drop | link
    pub images: String,
    /// keep | strip
    pub links: String,
    /// comma list drawn from `author, published, site, url`
    pub meta: String,
    /// write the title as the document's first `# ` line
    pub h1: u8,
    /// file name pattern: `{date}-{title}`, `{host}-{title}`, `{title}`
    pub filename: String,
    pub enabled: u8,
    pub updated_at: u64,
}

// ================= ExtractHook (ns 21) =================

/// Identity of one extraction hook: surrogate id, `key` is the upsert identity and matches the
/// `ExtractRule.key` it belongs to (`tpl:`/`site:`/`rule:`).
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct ExtractHookKey {
    pub id: u64,
}

fn extract_hook_key(h: &ExtractHook) -> [String; 1] {
    [h.key.clone()]
}

/// The pipeline half of an extraction rule (ADR-0014): the JSON page-match conditions and the JS
/// function body returning `{ dom, emit, md }` hooks. A side table rather than new fields on
/// `ExtractRule` (ns 15) — okm treats a shape change as a new layout generation, and a side record
/// is a side table (okm ADR-0093); ns 15 rows decode unchanged. `rule:<name>` rows live only here.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(ExtractHookKey)]
#[ok_ns(21)]
#[ok_index(by_key { func(extract_hook_key) })]
pub struct ExtractHook {
    /// `tpl:<name>`, `site:<host>` or `rule:<name>` — the upsert identity.
    pub key: String,
    /// JSON object of match conditions: `host`, `url`, `selector`, `text`.
    pub matcher: String,
    /// JS function body returning `{ dom(ctx), emit(ctx, doc), md(ctx, doc) }`.
    pub source: String,
    pub enabled: u8,
    pub updated_at: u64,
}

// ================= Setting (ns 14) =================

/// Identity of one setting row: surrogate id, `key` is the upsert identity.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct SettingKey {
    pub id: u64,
}

fn setting_key(s: &Setting) -> [String; 1] {
    [s.key.clone()]
}

/// One override of an extension-facing config key — `hintOpacity`, `seqTimeout`,
/// `statusBg`. This is the half of `config.kdl` a person changes to see the
/// effect; the other half (proxy, search URL, ports, guests) decides a launch and
/// stays in the file.
///
/// A table, not a blob in a State slot: the console edits one key at a time, and
/// one row per key means that edit touches one row. A single JSON blob would turn
/// every change into a read-modify-write of the whole set — two windows saving
/// different keys lose one — and would leave nothing in the store that can say
/// which keys are overridden.
///
/// `value` is text and the KEY carries the type (`config::kind_of`), so no second
/// column says "this is a number" in a way that could disagree with the key.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(SettingKey)]
#[ok_ns(14)]
#[ok_index(by_key { func(setting_key) })]
pub struct Setting {
    pub key: String,
    pub value: String,
    pub updated_at: u64,
}

// ================= Feed (ns 16) =================

/// Key of one feed subscription: the page row that represents the source.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct FeedKey {
    pub page: u64,
}

/// A subscribed feed's source address and HTTP cache validators. Kept beside the page row instead
/// of adding a `kind` column to Page: an existing store keeps opening unchanged, and a feed row is
/// still an ordinary page row in the index.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(FeedKey)]
#[ok_ns(16)]
pub struct Feed {
    pub url: String,
    pub site_url: String,
    pub etag: String,
    pub last_modified: String,
    pub fetched_at: u64,
    pub last_error: String,
}

// ================= FeedContent (ns 17) =================

/// Key of one feed's cached entry list (the source page id).
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct FeedContentKey {
    pub page: u64,
}

/// The feed's current entries as one JSON array of `{title, link, summary, content, published}`.
/// Entries are feed content, not page rows: only an entry the reader opens becomes a child page
/// row. One JSON column keeps the table schema fixed while the entry fields evolve.
#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(FeedContentKey)]
#[ok_ns(17)]
pub struct FeedContent {
    pub json: String,
}

// ================= PageState (ns 12) =================

/// Everything about a page that is neither structure (ns 2) nor a tag: the two
/// decisions, when it was finished, and every time it was opened.
///
/// Keyed by page id, and stored as ONE bytes field. That is not laziness: okm
/// compares a collection's declared field count against the stored one at open,
/// so a fourth column added next month would make every existing store refuse to
/// open (`SchemaMismatch`). One column keeps the schema still while the layout
/// inside it evolves, and the layout carries its own version byte so a reader
/// that meets an unknown one says so instead of guessing.
#[derive(KeyEncode, Clone, PartialEq, Eq, Debug, Default)]
pub struct PageStateKey {
    pub page: u64,
}

#[derive(DocumentEncode, Clone, PartialEq, Eq, Debug, Default)]
#[ok_ref(PageStateKey)]
#[ok_ns(12)]
pub struct PageState {
    /// mirrors the key, so a row is readable without decoding its key twice
    pub page: u64,
    /// the versioned layout, see [`PageStateBlob`]
    pub blob: Bytes,
}

/// The bytes under [`PageState::blob`].
///
/// ```text
/// { ver u8 }{ flags u8 }{ aversion u8 }{ pinned u64 }{ done u64 }{ comment_len u32 }{ comment… }{ times... }
///   ver    = 4 when a comment is present, 3 when aversion > 0, else 2 (so an older reader still
///            reads the other two axes of a row with no comment or negative rating)
///   flags  = importance << 4 | urgency   (both 0..=5, so a nibble each)
///   aversion = negative evaluation, 0..=5 (v3/v4; v1/v2 decode as 0)
///   done   = millis, 0 = not finished
///   comment_len + comment = UTF-8 free text, absent in v1/v2/v3 (v4/v5)
///   progress_len + progress = UTF-8 reading locator, percent u8 (v5 only)
///   times  = Times<Millis>: eight bytes an instant, no head of its own
/// ```
///
/// `done` is written only by a deliberate act — `z`/`:q` inside the page, or the
/// console's ⨯ — never by the watcher noticing a window disappear. A window the
/// WM closed or a process that died leaves the row unread; the log says "closed",
/// the reader never said "I am done with it".
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PageStateBlob {
    pub importance: u8,
    pub urgency: u8,
    /// Negative evaluation (1..=5, 0 = unrated). Positive feeling is left unmarked;
    /// the negative signal is the one worth collecting.
    pub aversion: u8,
    /// when the reader pinned it, millis; 0 = not pinned
    pub pinned: u64,
    /// when the reader finished it, millis; 0 = unread
    pub done: u64,
    /// free-text note about the page; empty = none. Stored in the same versioned blob so the
    /// PageState row needs no schema change and travels with the row in every delta.
    pub comment: String,
    /// Reading position for a document: `pdf:<page>:<fraction>` or `epub:<spine>:<fraction>`.
    /// Empty for ordinary pages.
    pub progress: String,
    /// Percentage through the document, 0..=100.
    pub percent: u8,
    /// every time this page was opened, oldest first
    pub opens: okm_core::okm_value::Times<okm_core::okm_value::Millis>,
}

impl PageStateBlob {
    pub const VERSION: u8 = 3;
    pub const VERSION_V2: u8 = 2;
    pub const VERSION_V4: u8 = 4;
    pub const VERSION_V5: u8 = 5;
    /// version 1 was `ver + flags + done`; the pin came second and took a
    /// column of its own, so a v1 row decodes at a different head
    const HEAD_V1: usize = 10;
    /// ver + flags + pinned + done (v2); no aversion byte.
    const HEAD_V2: usize = 18;
    /// ver + flags + aversion + pinned + done; the instants follow.
    pub const HEAD: usize = 19;
    /// v4 prefix: head + comment byte length; variable comment bytes and opens follow.
    const HEAD_V4: usize = Self::HEAD + 4;

    pub fn read(&self) -> bool {
        self.done != 0
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned != 0
    }

    /// Opening a page: append the instant, and keep the order (a clock that went
    /// backwards loses the record rather than corrupting the series).
    pub fn note_open(&mut self, ts: u64) {
        if self.opens.is_empty() {
            self.opens.push(ts);
        } else if !self.opens.push(ts) {
            // the clock stepped back; the series stays sorted
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let aversion = self.aversion.min(5);
        let version = if !self.progress.is_empty() || self.percent != 0 {
            Self::VERSION_V5
        } else if !self.comment.is_empty() {
            Self::VERSION_V4
        } else if aversion == 0 {
            Self::VERSION_V2
        } else {
            Self::VERSION
        };
        let fixed = match version {
            Self::VERSION_V2 => Self::HEAD_V2,
            Self::VERSION_V4 => Self::HEAD_V4 + self.comment.len(),
            Self::VERSION_V5 => Self::HEAD_V4 + self.comment.len() + 4 + self.progress.len() + 1,
            _ => Self::HEAD,
        };
        let mut out = Vec::with_capacity(fixed + self.opens.count() * 8);
        out.push(version);
        out.push((self.importance.min(5) << 4) | self.urgency.min(5));
        if version != Self::VERSION_V2 {
            out.push(aversion);
        }
        out.extend_from_slice(&self.pinned.to_be_bytes());
        out.extend_from_slice(&self.done.to_be_bytes());
        if version == Self::VERSION_V4 || version == Self::VERSION_V5 {
            out.extend_from_slice(&(self.comment.len() as u32).to_be_bytes());
            out.extend_from_slice(self.comment.as_bytes());
        }
        if version == Self::VERSION_V5 {
            out.extend_from_slice(&(self.progress.len() as u32).to_be_bytes());
            out.extend_from_slice(self.progress.as_bytes());
            out.push(self.percent.min(100));
        }
        out.extend_from_slice(&self.opens.encode());
        out
    }

    /// `None` for bytes this build cannot read: a short head, an unknown version,
    /// a torn instant or an out-of-order series. The caller treats that as "no
    /// state" — the same answer an absent row gives.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let flags = *bytes.get(1)?;
        let (aversion, pinned, done, comment, progress, percent, rest) = match *bytes.first()? {
            1 => {
                if bytes.len() < Self::HEAD_V1 {
                    return None;
                }
                let done = u64::from_be_bytes(bytes[2..Self::HEAD_V1].try_into().ok()?);
                (
                    0,
                    0,
                    done,
                    String::new(),
                    String::new(),
                    0,
                    &bytes[Self::HEAD_V1..],
                )
            }
            v if v == Self::VERSION_V2 => {
                if bytes.len() < Self::HEAD_V2 {
                    return None;
                }
                let pinned = u64::from_be_bytes(bytes[2..10].try_into().ok()?);
                let done = u64::from_be_bytes(bytes[10..Self::HEAD_V2].try_into().ok()?);
                (
                    0,
                    pinned,
                    done,
                    String::new(),
                    String::new(),
                    0,
                    &bytes[Self::HEAD_V2..],
                )
            }
            v if v == Self::VERSION || v == Self::VERSION_V4 || v == Self::VERSION_V5 => {
                if bytes.len() < Self::HEAD {
                    return None;
                }
                let aversion = *bytes.get(2)?;
                let pinned = u64::from_be_bytes(bytes[3..11].try_into().ok()?);
                let done = u64::from_be_bytes(bytes[11..Self::HEAD].try_into().ok()?);
                if v == Self::VERSION {
                    (
                        aversion,
                        pinned,
                        done,
                        String::new(),
                        String::new(),
                        0,
                        &bytes[Self::HEAD..],
                    )
                } else {
                    if bytes.len() < Self::HEAD_V4 {
                        return None;
                    }
                    let len = u32::from_be_bytes(bytes[Self::HEAD..Self::HEAD_V4].try_into().ok()?)
                        as usize;
                    let start = Self::HEAD_V4;
                    let end = start.checked_add(len)?;
                    if end > bytes.len() {
                        return None;
                    }
                    let comment = std::str::from_utf8(&bytes[start..end]).ok()?.to_string();
                    if v == Self::VERSION_V4 {
                        (
                            aversion,
                            pinned,
                            done,
                            comment,
                            String::new(),
                            0,
                            &bytes[end..],
                        )
                    } else {
                        let head = end + 4;
                        if head > bytes.len() {
                            return None;
                        }
                        let plen = u32::from_be_bytes(bytes[end..head].try_into().ok()?) as usize;
                        let pend = head.checked_add(plen)?;
                        if pend >= bytes.len() {
                            return None;
                        }
                        let progress = std::str::from_utf8(&bytes[head..pend]).ok()?.to_string();
                        let percent = bytes[pend].min(100);
                        (
                            aversion,
                            pinned,
                            done,
                            comment,
                            progress,
                            percent,
                            &bytes[pend + 1..],
                        )
                    }
                }
            }
            _ => return None,
        };
        Some(Self {
            importance: flags >> 4,
            urgency: flags & 0x0f,
            aversion,
            pinned,
            done,
            comment,
            progress,
            percent,
            opens: okm_core::okm_value::Times::decode(rest)?,
        })
    }
}

/// The three states a page's mark can be in. `Pinned` is the third: the reader
/// is keeping this page, so its log stops moving — coming back to it is not news.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PageMark {
    Unread,
    Read,
    Pinned,
}

impl PageMark {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "unread" => Some(Self::Unread),
            "read" => Some(Self::Read),
            "pinned" => Some(Self::Pinned),
            _ => None,
        }
    }
}

/// Which of the rating axes a write means. The daemon's `/set_rank` names it as a
/// string; the store only ever sees this. Importance and urgency are positive
/// marks; aversion is the negative one (a rating range 0..=5 on each).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RankAxis {
    Importance,
    Urgency,
    Aversion,
}

impl RankAxis {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "importance" => Some(Self::Importance),
            "urgency" => Some(Self::Urgency),
            "aversion" => Some(Self::Aversion),
            _ => None,
        }
    }
}

// ================= generated index markers =================

// `DocumentEncode` names each access-method marker
// `__OkmIndex_<Row>_<index>`. Aliases give scan call sites readable
// types; `Collection::scan::<I>` takes the marker as a type parameter.
// `pub` so the wasm panel (frame-level scans) addresses the same markers.
pub use __OkmIndex_AdRule_by_ad_filter as ByAdFilter;
pub use __OkmIndex_Extension_by_name as ByExtensionName;
pub use __OkmIndex_ExtractHook_by_key as ByExtractHookKey;
pub use __OkmIndex_ExtractRule_by_key as ByExtractKey;
pub use __OkmIndex_Instance_by_profile as ByProfile;
pub use __OkmIndex_Modifier_by_name as ByModifierName;
pub use __OkmIndex_Page_by_instance as ByInstance;
pub use __OkmIndex_Page_by_parent as ByPageParent;
pub use __OkmIndex_Page_by_target as ByTarget;
pub use __OkmIndex_Page_by_url as ByUrl;
pub use __OkmIndex_Profile_by_name as ByProfileName;
pub use __OkmIndex_ProxyRule_by_name as ByProxyRuleName;
pub use __OkmIndex_Setting_by_key as BySettingKey;
pub use __OkmIndex_SiteWidth_by_site as BySite;
pub use __OkmIndex_Tag_by_name as ByTagName;
pub use __OkmIndex_Tag_by_parent as ByTagParent;

// ================= engine-free byte layout =================

/// The table's key header, byte-identical to `Collection::header`
/// (engine-free mirror for the wasm panel's frame-level scans):
/// `[0xFF][part 1B] (if declared)[ns 2B]`. A layout-only reader that
/// never opens a `Collection` still addresses the same keyspace —
/// `PARTITION_PREFIX`/`NS_PREFIX` are the derive's single source.
pub fn primary_header<R: okm_core::Document>() -> Vec<u8> {
    let mut buf = Vec::with_capacity(4);
    buf.extend_from_slice(R::PARTITION_PREFIX);
    buf.extend_from_slice(R::NS_PREFIX);
    buf
}

/// Primary key entry (slot 0): `[header][slot 0][key payload]` — the
/// same assembly as `Collection::primary_key` (document.rs), no engine.
pub fn primary_key<R: okm_core::Document>(key: &R::Key) -> Vec<u8> {
    let mut buf = primary_header::<R>();
    // The slot carries its own width (ADR-0030: one byte for a fixed face, two
    // for a counting family) — hand-rolling `to_be_bytes` drifts the moment the
    // slot is a fixed face, which the primary face is.
    okm_core::write_slot(&mut buf, okm_core::PRIMARY_SLOT);
    buf.extend_from_slice(&key.encode());
    buf
}

/// Every key in one table, in key order.
///
/// `scan_keys` is a prefix read (okm ADR-0049) and takes its probe, so a
/// whole-table walk is that read with an empty prefix — one helper so the
/// "empty probe means every primary entry" detail is written once. Public
/// because mudrad walks its tables the same way.
#[cfg(feature = "engine")]
pub fn all_keys<K, R>(col: &Collection<FjallStore, K, R>) -> StoreResult<Vec<K>>
where
    K: KeyEncode,
    R: okm_core::Document<Key = K>,
{
    let mut out = Vec::new();
    for key in col.scan_keys(&PrefixProbe::<K>::empty()) {
        out.push(key?);
    }
    Ok(out)
}

// ================= store assembly =================

/// The row ids one write burst touched, drained by the caller that owns the
/// guard (the daemon) to shape its delta frame (ADR-console-delta-push).
///
/// The store deliberately stops here: it says *which rows moved*, never what a
/// client should render for them. A page's tag edges ride its page id — the
/// panel draws them as part of the row — so `tags` only carries tag rows.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Touched {
    pub pages: std::collections::BTreeSet<u64>,
    pub tags: std::collections::BTreeSet<u32>,
}

impl Touched {
    /// Nothing moved (a write that only advanced the epoch).
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty() && self.tags.is_empty()
    }
}

/// One fjall `Database`, every collection handle cloned from it. `put`
/// takes `&mut Collection`; mudrad is the single writer.
#[cfg(feature = "engine")]
pub struct SkiffStore {
    pub tags: Collection<FjallStore, TagKey, Tag>,
    pub pages: Collection<FjallStore, PageKey, Page>,
    pub page_tags: Collection<FjallStore, PageTagKey, PageTag>,
    pub instances: Collection<FjallStore, InstanceKey, Instance>,
    pub site_widths: Collection<FjallStore, SiteWidthKey, SiteWidth>,
    pub state: Collection<FjallStore, StateKey, State>,
    pub events: Collection<FjallStore, EventKey, Event>,
    pub modifiers: Collection<FjallStore, ModifierKey, Modifier>,
    pub extensions: Collection<FjallStore, ExtensionKey, Extension>,
    pub profiles: Collection<FjallStore, ProfileKey, Profile>,
    pub proxy_rules: Collection<FjallStore, ProxyRuleKey, ProxyRule>,
    pub ad_rules: Collection<FjallStore, AdRuleKey, AdRule>,
    pub extract_rules: Collection<FjallStore, ExtractRuleKey, ExtractRule>,
    pub extract_hooks: Collection<FjallStore, ExtractHookKey, ExtractHook>,
    pub settings: Collection<FjallStore, SettingKey, Setting>,
    pub feeds: Collection<FjallStore, FeedKey, Feed>,
    pub feed_contents: Collection<FjallStore, FeedContentKey, FeedContent>,
    pub states: Collection<FjallStore, PageStateKey, PageState>,
    db: FjallStore,
    /// Ids the writes since the last drain touched — the daemon shapes its
    /// delta from this (ADR-console-delta-push). The store never learns the
    /// wire shape; it only says which rows moved.
    pub(crate) touched: Touched,
}

/// The single fjall keyspace behind every collection (see okm's `FjallStore::open`:
/// created with index/filter blocks partitioned at every level, okm ADR-0093).
#[cfg(feature = "engine")]
const KEYSPACE: &str = "skiff";

#[cfg(feature = "engine")]
impl SkiffStore {
    /// Open every collection: `Collection::open` is the only entry point now —
    /// it attaches the declaration to the store's meta row (okm ADR-0074), so
    /// the assembly is fallible even when the engine opened.
    pub fn open(path: &Path) -> StoreResult<Self> {
        let store = FjallStore::open(path, KEYSPACE)
            .map_err(|e| StoreError::Engine(format!("fjall open: {e}")))?;
        let this = Self {
            tags: Collection::open(store.clone())?,
            pages: Collection::open(store.clone())?,
            page_tags: Collection::open(store.clone())?,
            instances: Collection::open(store.clone())?,
            site_widths: Collection::open(store.clone())?,
            state: Collection::open(store.clone())?,
            events: Collection::open(store.clone())?,
            modifiers: Collection::open(store.clone())?,
            extensions: Collection::open(store.clone())?,
            profiles: Collection::open(store.clone())?,
            proxy_rules: Collection::open(store.clone())?,
            ad_rules: Collection::open(store.clone())?,
            extract_rules: Collection::open(store.clone())?,
            extract_hooks: Collection::open(store.clone())?,
            settings: Collection::open(store.clone())?,
            feeds: Collection::open(store.clone())?,
            feed_contents: Collection::open(store.clone())?,
            states: Collection::open(store.clone())?,
            db: store,
            touched: Touched::default(),
        };
        this.heal_faces()?;
        Ok(this)
    }

    /// Re-derive every collection whose derived faces were built from another declaration (okm
    /// ADR-0048). Adding an `#[ok_index]` changes the declaration's face fingerprint, and rows
    /// written before it carry no entry for the new face until it is rebuilt — a lookup through
    /// that face would silently answer "not there". Open is the one call every opener passes, so
    /// the repair lives here; a matching fingerprint is one point read per table.
    fn heal_faces(&self) -> StoreResult<()> {
        fn heal<K, R>(col: &Collection<FjallStore, K, R>) -> StoreResult<()>
        where
            K: KeyEncode,
            R: okm_core::Document<Key = K>,
        {
            if matches!(col.faces_status()?, okm_core::FaceStatus::Match) {
                return Ok(());
            }
            col.rebuild_faces(512)?;
            Ok(())
        }
        heal(&self.tags)?;
        heal(&self.pages)?;
        heal(&self.page_tags)?;
        heal(&self.instances)?;
        heal(&self.site_widths)?;
        heal(&self.state)?;
        heal(&self.events)?;
        heal(&self.modifiers)?;
        heal(&self.extensions)?;
        heal(&self.profiles)?;
        heal(&self.ad_rules)?;
        heal(&self.extract_rules)?;
        heal(&self.settings)?;
        heal(&self.feeds)?;
        heal(&self.feed_contents)?;
        heal(&self.states)?;
        Ok(())
    }

    /// Reclaim the keyspace's dead bytes (fjall `major_compact`) and flush the result.
    ///
    /// Deletes and overwrites keep their bytes in the LSM until compaction runs. A migrated
    /// import followed by a dropped 67k-row table left 118 MB of dead data behind 5,535 live keys
    /// (0.9 MB of payload); a present-key point read then averaged 370 µs (p90 900 µs — the L2
    /// index block is not pinned or partitioned under fjall's defaults and is re-read in full on a
    /// block-cache miss; okm ADR-0093) and a 262-row page scan took 363 ms. After compact: one
    /// 348 KB table, point get 2.2 µs, the same scan 5.6 ms. Run through a stopped daemon or the
    /// `/compact` verb (one writer, so no reader sees a half-built face).
    pub fn compact(&self) -> StoreResult<()> {
        self.db
            .major_compact()
            .map_err(|e| StoreError::Engine(format!("fjall compact: {e}")))?;
        self.db
            .persist()
            .map_err(|e| StoreError::Engine(format!("fjall persist: {e}")))
    }

    /// Persist the fjall database (Buffer mode: flush at a durable point).
    pub fn persist(&self) -> fjall::Result<()> {
        self.db.persist()
    }

    /// The shared engine handle (FjallStore clones are Arc-handle views
    /// of the same keyspace). The daemon's panel WS receiver builds a
    /// bare `NestStorage` over this — frames execute byte-identical in
    /// the collections' keyspace (SCHEMA's wire-protocol section).
    pub fn engine(&self) -> FjallStore {
        self.db.clone()
    }
}

// ================= counters & epoch =================

#[cfg(feature = "engine")]
impl SkiffStore {
    /// Record a page row as touched (inserted, refreshed, closed, deleted, or
    /// given a different tag set — the panel renders `tag_ids` with the row).
    pub(crate) fn touch_page(&mut self, id: u64) {
        self.touched.pages.insert(id);
    }

    /// Record a tag row as touched (created). A tag edge does NOT touch its
    /// tag: the edge is part of the page's row.
    pub(crate) fn touch_tag(&mut self, id: u32) {
        self.touched.tags.insert(id);
    }

    /// Drain the touched set. Every call is a hand-off: the caller shapes the
    /// delta and the store starts collecting the next burst.
    pub fn take_touched(&mut self) -> Touched {
        std::mem::take(&mut self.touched)
    }

    fn state_u64(&self, slot: u8) -> StoreResult<u64> {
        // `0` is the absent sentinel for every counter/setting slot, so a
        // missing row is absence — a failed read is the `?`.
        let Some(s) = self.state.get_row(&StateKey { slot })? else {
            return Ok(0);
        };
        let mut b = [0u8; 8];
        b.copy_from_slice(&s.value.0[..8]);
        Ok(u64::from_be_bytes(b))
    }

    fn put_state_u64(&mut self, slot: u8, v: u64) -> StoreResult<()> {
        self.state.put(
            &StateKey { slot },
            &State {
                value: Bytes(v.to_be_bytes().to_vec()),
            },
        )
    }

    /// Allocate the next id from a per-table counter row. Under the
    /// single-writer model this is contention-free — chosen over a
    /// `HighWater` reduce for its simplicity (SCHEMA decision).
    pub fn next_id(&mut self, slot: u8) -> StoreResult<u64> {
        let v = self.state_u64(slot)? + 1;
        self.put_state_u64(slot, v)?;
        Ok(v)
    }

    /// Read a text setting slot; empty when unset.
    pub fn state_text(&self, slot: u8) -> StoreResult<String> {
        match self.state.get_row(&StateKey { slot })? {
            Some(s) => Ok(String::from_utf8_lossy(&s.value.0).into_owned()),
            None => Ok(String::new()),
        }
    }

    pub fn put_state_text(&mut self, slot: u8, text: &str) -> StoreResult<()> {
        self.state.put(
            &StateKey { slot },
            &State {
                value: Bytes(text.as_bytes().to_vec()),
            },
        )
    }
}

// ================= typed query surface =================

// Probe encodings mirror the write side: integer fields go big-endian
// (`fields(...)` encoding = the raw BE bytes), `func`-index String
// probes are the function result's naked bytes (one gram per prefix
// scan, like `okm-core/tests/index_test.rs` drives `ByLower`). Recall is
// the index's job; precision filters (deleted/hidden flags) run on the
// fetched rows — cheap over hundreds of tags / thousands of pages.
#[cfg(feature = "engine")]
impl SkiffStore {
    /// Children of a tag node, rank-ordered (root: `parent_id == -1`).
    /// Soft-deleted nodes drop out here — the tree column never shows them —
    /// and so does a row whose `parent_id` no longer says so: an index entry
    /// is left behind when the indexed field moves (`tag_move`), so the entry
    /// is only an entry; the row is the truth.
    pub fn tag_children(&self, parent_id: i32) -> StoreResult<Vec<(TagKey, Tag)>> {
        let mut rows: Vec<(TagKey, Tag)> = self
            .tags
            .scan::<ByTagParent>(&parent_id.to_be_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| {
                row.filter(|t| t.deleted == 0 && t.parent_id == parent_id)
                    .map(|t| (pk.decoded, t))
            })
            .collect();
        rows.sort_by_key(|(_, t)| t.rank);
        Ok(rows)
    }

    /// One page's state, or the default (unranked, unread, never opened) when it
    /// has no row yet — a page nobody has decided anything about is not an error.
    pub fn page_state(&self, page: u64) -> StoreResult<PageStateBlob> {
        Ok(self
            .states
            .get_row(&PageStateKey { page })?
            .and_then(|row| PageStateBlob::decode(&row.blob.0))
            .unwrap_or_default())
    }

    /// Every page's state, keyed by page id — one pass for a whole list.
    pub fn page_states(&self) -> StoreResult<std::collections::HashMap<u64, PageStateBlob>> {
        let mut out = std::collections::HashMap::new();
        for k in all_keys(&self.states)? {
            if let Some(row) = self.states.get_row(&k)?
                && let Some(blob) = PageStateBlob::decode(&row.blob.0)
            {
                out.insert(k.page, blob);
            }
        }
        Ok(out)
    }

    fn put_state(&mut self, page: u64, blob: &PageStateBlob) -> StoreResult<()> {
        self.states.put(
            &PageStateKey { page },
            &PageState {
                page,
                blob: Bytes(blob.encode()),
            },
        )?;
        self.touch_page(page);
        Ok(())
    }

    /// Write the page's free-text comment (`""` clears it). Outer whitespace is trimmed so a
    /// whitespace-only note counts as absent and the row keeps its old blob version.
    pub fn set_page_comment(&mut self, page: u64, comment: &str) -> StoreResult<()> {
        let next = comment.trim();
        let mut blob = self.page_state(page)?;
        if blob.comment == next {
            return Ok(());
        }
        blob.comment = next.to_string();
        self.put_state(page, &blob)?;
        Ok(())
    }

    /// Write the reading position of a document (`""` clears it): a compact locator
    /// (`pdf:<page>:<fraction>` / `epub:<spine>:<fraction>`) and the percentage 0..=100.
    pub fn set_page_progress(&mut self, page: u64, locator: &str, percent: u8) -> StoreResult<()> {
        let next = locator.trim();
        let percent = percent.min(100);
        let mut blob = self.page_state(page)?;
        if blob.progress == next && blob.percent == percent {
            return Ok(());
        }
        blob.progress = next.to_string();
        blob.percent = percent;
        self.put_state(page, &blob)?;
        Ok(())
    }

    /// Write one of the page's rating numbers (1..=5, 0 clears).
    pub fn set_page_rank(&mut self, page: u64, axis: RankAxis, value: u8) -> StoreResult<()> {
        let value = value.min(5);
        let mut blob = self.page_state(page)?;
        match axis {
            RankAxis::Importance => blob.importance = value,
            RankAxis::Urgency => blob.urgency = value,
            RankAxis::Aversion => blob.aversion = value,
        }
        self.put_state(page, &blob)?;
        Ok(())
    }

    /// Set the read mark (`unread` / `read`) without touching the pin, or set the pin outright.
    ///
    /// The two marks are orthogonal: the console row toggles read/unread and the page's status
    /// bar toggles pin. `PageMark::Pinned` remains for the existing `/set_state` callers and sets
    /// the pin while keeping `done`; unpinning is `set_pinned(page, false, ts)`. The open log is
    /// never touched here: the mark is what the reader says, the log is what happened, and a pin
    /// freezes the log without erasing it.
    pub fn set_mark(&mut self, page: u64, mark: PageMark, ts: u64) -> StoreResult<()> {
        let mut blob = self.page_state(page)?;
        let (pinned, done) = match mark {
            PageMark::Unread => (blob.pinned, 0),
            // already finished keeps the first answer: finishing twice is not
            // two facts
            PageMark::Read => (
                blob.pinned,
                if blob.done != 0 { blob.done } else { ts.max(1) },
            ),
            PageMark::Pinned => (ts.max(1), blob.done),
        };
        if (blob.pinned, blob.done) == (pinned, done) {
            // no change: a double click writes nothing
            return Ok(());
        }
        blob.pinned = pinned;
        blob.done = done;
        self.put_state(page, &blob)?;
        Ok(())
    }

    /// Pin or unpin without changing whether the page is read.
    pub fn set_pinned(&mut self, page: u64, pinned: bool, ts: u64) -> StoreResult<()> {
        let mut blob = self.page_state(page)?;
        let next = if pinned { ts.max(1) } else { 0 };
        if blob.pinned == next {
            return Ok(());
        }
        blob.pinned = next;
        self.put_state(page, &blob)?;
        Ok(())
    }

    /// The page was finished by an act of closing it (`z`/`:q`, the console's ⨯).
    /// A pinned page does not take the mark from a close: the reader said "keep
    /// this", and closing the window is not an answer to that.
    pub fn mark_done(&mut self, page: u64, ts: u64) -> StoreResult<()> {
        let blob = self.page_state(page)?;
        if blob.is_pinned() || blob.done != 0 {
            return Ok(());
        }
        self.set_mark(page, PageMark::Read, ts)
    }

    /// Back to unread — the manual toggle. The open log stays: "I finished it
    /// once" and "it is unread now" are both true.
    pub fn mark_unread(&mut self, page: u64) -> StoreResult<()> {
        self.set_mark(page, PageMark::Unread, 0)
    }

    /// Non-deleted rows whose target id is exactly `target_id`, read through the `by_target` face.
    pub(crate) fn pages_at_target(&self, target_id: &str) -> StoreResult<Vec<(PageKey, Page)>> {
        if target_id.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .pages
            .scan::<ByTarget>(target_id.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| {
                row.filter(|p| p.deleted_at == 0 && p.target_id == target_id)
                    .map(|p| (pk.decoded, p))
            })
            .collect())
    }

    /// Non-deleted rows whose base url is `url`'s base, read through the `by_url` face.
    ///
    /// The probe is a prefix of the entry's field bytes, so the row decides: a row that navigated
    /// in place left its old entry behind (okm writes one entry per put and purges on a different
    /// verb), and a base that is a prefix of another url matches it — `url_base(&p.url) == base`
    /// is the filter, not the probe.
    pub(crate) fn pages_at_url(&self, url: &str) -> StoreResult<Vec<(PageKey, Page)>> {
        let base = url_base(url);
        Ok(self
            .pages
            .scan::<ByUrl>(base.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| {
                row.filter(|p| p.deleted_at == 0 && url_base(&p.url) == base)
                    .map(|p| (pk.decoded, p))
            })
            .collect())
    }

    /// The row `url` is already in the list under (fragment ignored), if any: a live row first,
    /// else the newest closed id.
    ///
    /// This is the URL identity the open door resolves before minting a row: a link the list
    /// already holds is focused or revived under its own id, not copied (docs/SCHEMA.md, "Page
    /// URL identity"). Soft-deleted rows never answer — delete means "not this", ingesting the url
    /// again is a new intent — and document urls answer `None`, because a document keeps its own
    /// rule (one root per document, one view row per pane, ADR-0012).
    pub fn page_by_url(&self, url: &str) -> StoreResult<Option<PageKey>> {
        if is_document_url(url) {
            return Ok(None);
        }
        let mut closed: Option<PageKey> = None;
        for (k, p) in self.pages_at_url(url)? {
            if p.closed_at == 0 {
                return Ok(Some(k));
            }
            if closed.as_ref().is_none_or(|c| k.id > c.id) {
                closed = Some(k);
            }
        }
        Ok(closed)
    }

    /// The open page at `url`, if there is one — the extension's close path
    /// names the page by address (it has a chrome tab id, not a CDP target).
    pub fn open_page_by_url(&self, url: &str) -> StoreResult<Option<PageKey>> {
        Ok(self
            .pages_at_url(url)?
            .into_iter()
            .find(|(_, p)| p.closed_at == 0 && p.url == url)
            .map(|(k, _)| k))
    }

    /// The pinned page at `url` (fragments ignored), preferring a live row over a closed one and the
    /// newest id among equals. A pinned page is never opened twice: the browser asks this before
    /// minting a row so opening the link again goes to the page the reader kept instead, and a
    /// navigation that names one is redirected there instead of leaving the pinned page.
    pub fn pinned_page_by_url(&self, url: &str) -> StoreResult<Option<PageKey>> {
        let mut closed: Option<PageKey> = None;
        for (k, p) in self.pages_at_url(url)? {
            if !self.page_state(k.id)?.is_pinned() {
                continue;
            }
            if p.closed_at == 0 {
                return Ok(Some(k));
            }
            if closed.as_ref().is_none_or(|c| k.id > c.id) {
                closed = Some(k);
            }
        }
        Ok(closed)
    }

    /// A page was opened (a new window, or a closed one revived): append the
    /// instant. Not called for focus changes — those are not opens.
    pub fn note_open(&mut self, page: u64, ts: u64) -> StoreResult<()> {
        let mut blob = self.page_state(page)?;
        if blob.is_pinned() {
            // pinned: the record is frozen. Opening it again says nothing about
            // how the reader keeps this page, which is what the pin is for.
            return Ok(());
        }
        blob.note_open(ts);
        self.put_state(page, &blob)
    }

    /// Rows addressed by bare tag name (the `/tags` API semantics). The row
    /// must still carry that name: a rename leaves the old index entry behind,
    /// and answering it would report a tag under a name it no longer has.
    pub fn tag_by_name(&self, name: &str) -> StoreResult<Vec<(TagKey, Tag)>> {
        Ok(self
            .tags
            .scan::<ByTagName>(name.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| {
                row.filter(|t| t.deleted == 0 && t.name == name)
                    .map(|t| (pk.decoded, t))
            })
            .collect())
    }

    /// Pages of one instance. Live by default; `include_deleted` widens
    /// to the closed-and-soft-deleted history.
    pub fn pages_of_instance(
        &self,
        instance_id: u32,
        include_deleted: bool,
    ) -> StoreResult<Vec<(PageKey, Page)>> {
        Ok(self
            .pages
            .scan::<ByInstance>(&instance_id.to_be_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| {
                // The index entry names a value the row may not carry any more:
                // okm derives entries per document and lets the old one dangle
                // when an indexed field moves (its `purge` exists for exactly
                // that). A revived page can move instances, so the row decides —
                // the entry is only the way in.
                row.filter(|p| {
                    p.instance_id == instance_id && (include_deleted || p.deleted_at == 0)
                })
                .map(|p| (pk.decoded, p))
            })
            .collect())
    }

    /// Every live page row, in one scan; the caller groups by instance.
    ///
    /// A per-instance index probe costs O(keyspace) per call (the LSM has to
    /// build its iterator regardless of how many rows match — measured ~2 ms
    /// warm, 67 ms cold on a 67k-key store), so thirteen instances made
    /// `/ctx_pages` pay thirteen times for a list it needs once.
    pub fn live_pages(&self) -> StoreResult<Vec<(PageKey, Page)>> {
        let mut out = Vec::new();
        for k in all_keys(&self.pages)? {
            if let Some(p) = self.pages.get_row(&k)?
                && p.deleted_at == 0
            {
                out.push((k, p));
            }
        }
        Ok(out)
    }

    /// Every page's tag ids in one scan: `page_tag` holds one row per edge, so
    /// one pass answers the whole list. The per-page `tags_of_page` probe has
    /// the same O(keyspace) setup cost, which is what made `/ctx_pages`
    /// quadratic in the archive (measured: 125 rows → 125 probes ≈ 250 ms).
    pub fn tags_of_all_pages(&self) -> StoreResult<std::collections::HashMap<u64, Vec<u32>>> {
        let mut out: std::collections::HashMap<u64, Vec<u32>> = std::collections::HashMap::new();
        for k in all_keys(&self.page_tags)? {
            out.entry(k.page).or_default().push(k.tag);
        }
        Ok(out)
    }

    /// Subtree of pages opened by `parent` (CDP openerId sorting).
    pub fn page_children(&self, parent_id: u64) -> StoreResult<Vec<(PageKey, Page)>> {
        Ok(self
            .pages
            .scan::<ByPageParent>(&parent_id.to_be_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| {
                // same guard as `pages_of_instance`: the parent link moves
                // (openerId backfill), the old entry stays
                row.filter(|p| p.parent_id == parent_id && p.deleted_at == 0)
                    .map(|p| (pk.decoded, p))
            })
            .collect())
    }

    /// The live row whose CDP target id is exactly `target_id`. Consumers
    /// are CDP-driven (`/open {tabId}`, focus): a target that exists is
    /// an open page, so closed rows do not match.
    ///
    /// A rebind of target_id does NOT move the index entry: okm writes one
    /// entry per document per write and lets the previous one dangle, so a
    /// revived row leaves its old target behind in the index. Hence the row
    /// equality check below — without it a lookup for a target the row has
    /// lost would still answer with that row.
    pub fn page_by_target(&self, target_id: &str) -> StoreResult<Option<(PageKey, Page)>> {
        Ok(self
            .pages
            .scan::<ByTarget>(target_id.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| {
                row.filter(|p| p.target_id == target_id && p.closed_at == 0 && p.deleted_at == 0)
                    .map(|p| (pk.decoded, p))
            })
            .max_by_key(|(_, p)| p.opened_at))
    }

    /// Pages whose title contains every whitespace-separated token of `query`, case-insensitively.
    ///
    /// The title is the only text searched: the index search filters rows by what they are
    /// called, not by where they point (a fragment of the address is not a title match). Soft-deleted
    /// rows are absent; ordering is the console's own sort, so this method only decides membership.
    pub fn pages_by_title(&self, query: &str) -> StoreResult<Vec<(PageKey, Page)>> {
        let tokens = query_tokens(query);
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        let mut rows: Vec<(PageKey, Page)> = Vec::new();
        for k in all_keys(&self.pages)? {
            if let Some(p) = self.pages.get_row(&k)?
                && p.deleted_at == 0
            {
                let title = p.title.to_lowercase();
                if tokens.iter().all(|token| title.contains(token)) {
                    rows.push((k, p));
                }
            }
        }
        Ok(rows)
    }

    /// Instance rows for a situation leaf name.
    pub fn instance_by_profile(&self, profile: &str) -> StoreResult<Vec<(InstanceKey, Instance)>> {
        Ok(self
            .instances
            .scan::<ByProfile>(profile.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|r| (pk.decoded, r)))
            .collect())
    }

    /// Every remembered width, site-ordered (port of `col show`'s SQL
    /// ORDER BY site; the scan yields id order, so re-sort on the name).
    pub fn site_widths_all(&self) -> StoreResult<Vec<SiteWidth>> {
        let mut rows: Vec<SiteWidth> = Vec::new();
        for k in all_keys(&self.site_widths)? {
            if let Some(row) = self.site_widths.get_row(&k)? {
                rows.push(row);
            }
        }
        rows.sort_by(|a, b| a.site.cmp(&b.site));
        Ok(rows)
    }

    /// Remember (or replace) a site's proportion. Writing the same proportion again is a silent no-op,
    /// which is what the `bool` says.
    pub fn site_width_put(&mut self, site: &str, proportion: f64) -> StoreResult<bool> {
        let q = okm_core::Quant::<4>::new(proportion);
        if let Some((k, mut row)) = self.site_width(site)? {
            if row.proportion == q {
                return Ok(false);
            }
            row.proportion = q;
            self.site_widths.put(&k, &row)?;
        } else {
            let k = SiteWidthKey {
                id: self.next_id(state::SITE_WIDTH_ID)? as u32,
            };
            self.site_widths.put(
                &k,
                &SiteWidth {
                    site: site.to_string(),
                    proportion: q,
                },
            )?;
        }
        Ok(true)
    }

    /// The SiteWidth row for a host, if remembered.
    pub fn site_width(&self, site: &str) -> StoreResult<Option<(SiteWidthKey, SiteWidth)>> {
        Ok(self
            .site_widths
            .scan::<BySite>(site.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .find_map(|(_, pk, row)| row.map(|r| (pk.decoded, r))))
    }

    /// Append one event to the log; returns the assigned id (the live
    /// fan-out rides it — a replayed consumer and a live consumer see
    /// the same id). Append-only: no update or delete path exists, and
    /// the epoch never moves for a log write (panel-invisible collection).
    pub fn emit_event(&mut self, kind: &str, args: String, at: u64) -> StoreResult<u64> {
        let id = self.next_id(state::EVENT_ID)?;
        self.events.put(
            &EventKey { id },
            &Event {
                kind: kind.to_string(),
                args,
                at,
            },
        )?;
        Ok(id)
    }

    /// Replay the log after `cursor` (id-ordered, capped). A consumer
    /// owns its checkpoint: it advances the cursor only past the rows it
    /// has durably handled.
    pub fn events_since(&self, cursor: u64, limit: usize) -> StoreResult<Vec<(u64, Event)>> {
        let mut out = Vec::new();
        for k in all_keys(&self.events)?
            .into_iter()
            .filter(|k| k.id > cursor)
            .take(limit)
        {
            if let Some(e) = self.events.get_row(&k)? {
                out.push((k.id, e));
            }
        }
        Ok(out)
    }

    /// The log's current head id (the counter, no allocation) — an
    /// extension session starts its cursor here: a fresh subscriber does
    /// not replay history (the aura ADR-0014 subscribe rule; a consumer
    /// that wants the past advances its own cursor through `/events`).
    pub fn event_head(&self) -> StoreResult<u64> {
        self.state_u64(state::EVENT_ID)
    }

    // ---- modifiers (ns 9): the page-shaping rule path -------------------

    /// One modifier by its upsert identity (`name`), through the by_name func
    /// index — the write path's lookup, so the probe encoding cannot drift
    /// from the index's.
    pub fn modifier_by_name(&self, name: &str) -> StoreResult<Option<(ModifierKey, Modifier)>> {
        Ok(self
            .modifiers
            .scan::<ByModifierName>(name.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|m| (pk.decoded, m)))
            .next())
    }

    /// Idempotent upsert on `name`: an existing modifier is updated in place
    /// (same id, new payload), `updated_at` advances either way. Returns
    /// `(id, created)`.
    pub fn modifier_upsert(
        &mut self,
        name: &str,
        matches: &str,
        code: &str,
        enabled: u8,
        at: u64,
    ) -> StoreResult<(u64, bool)> {
        let row = Modifier {
            name: name.to_string(),
            matches: matches.to_string(),
            code: code.to_string(),
            enabled,
            updated_at: at,
        };
        match self.modifier_by_name(name)? {
            Some((k, _)) => {
                self.modifiers.put(&k, &row)?;
                Ok((k.id, false))
            }
            None => {
                let k = ModifierKey {
                    id: self.next_id(state::HOOK_ID)?,
                };
                self.modifiers.put(&k, &row)?;
                Ok((k.id, true))
            }
        }
    }

    /// Every modifier, id order (the operator-facing read).
    pub fn modifiers_all(&self) -> StoreResult<Vec<(ModifierKey, Modifier)>> {
        let mut rows: Vec<(ModifierKey, Modifier)> = Vec::new();
        for k in all_keys(&self.modifiers)? {
            if let Some(m) = self.modifiers.get_row(&k)? {
                rows.push((k, m));
            }
        }
        rows.sort_by_key(|(k, _)| k.id);
        Ok(rows)
    }

    /// The enabled modifiers, id order.
    pub fn modifiers_enabled(&self) -> StoreResult<Vec<Modifier>> {
        Ok(self
            .modifiers_all()?
            .into_iter()
            .filter(|(_, m)| m.enabled == 1)
            .map(|(_, m)| m)
            .collect())
    }

    /// Delete by name; `false` when there was nothing to delete.
    pub fn modifier_delete_by_name(&mut self, name: &str) -> StoreResult<bool> {
        match self.modifier_by_name(name)? {
            Some((k, _)) => self.modifiers.purge(&k),
            None => Ok(false),
        }
    }

    // ---- extension hooks (ns 18): induction/http declarations -------------

    /// One extension hook by its upsert identity (`name`).
    pub fn extension_by_name(&self, name: &str) -> StoreResult<Option<(ExtensionKey, Extension)>> {
        Ok(self
            .extensions
            .scan::<ByExtensionName>(name.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|e| (pk.decoded, e)))
            .next())
    }

    /// Idempotent upsert on `name`; returns `(id, created)`.
    #[allow(clippy::too_many_arguments)]
    pub fn extension_upsert(
        &mut self,
        name: &str,
        cmd: &str,
        url: &str,
        on: &str,
        idle_ttl: u64,
        resident: u8,
        enabled: u8,
        condition: &str,
        at: u64,
    ) -> StoreResult<(u64, bool)> {
        let row = Extension {
            name: name.to_string(),
            cmd: cmd.to_string(),
            url: url.to_string(),
            on: on.to_string(),
            idle_ttl,
            resident,
            enabled,
            condition: condition.to_string(),
            updated_at: at,
        };
        match self.extension_by_name(name)? {
            Some((k, _)) => {
                self.extensions.put(&k, &row)?;
                Ok((k.id, false))
            }
            None => {
                let k = ExtensionKey {
                    id: self.next_id(state::EXTENSION_ID)?,
                };
                self.extensions.put(&k, &row)?;
                Ok((k.id, true))
            }
        }
    }

    /// Every extension hook, id order.
    pub fn extensions_all(&self) -> StoreResult<Vec<(ExtensionKey, Extension)>> {
        let mut rows: Vec<(ExtensionKey, Extension)> = Vec::new();
        for k in all_keys(&self.extensions)? {
            if let Some(e) = self.extensions.get_row(&k)? {
                rows.push((k, e));
            }
        }
        rows.sort_by_key(|(k, _)| k.id);
        Ok(rows)
    }

    /// Delete by name; `false` when there was nothing to delete.
    pub fn extension_delete_by_name(&mut self, name: &str) -> StoreResult<bool> {
        match self.extension_by_name(name)? {
            Some((k, _)) => self.extensions.purge(&k),
            None => Ok(false),
        }
    }

    // ---- page profiles (ns 19): reader format rules ---------------------

    /// One profile by its upsert identity (`name`).
    pub fn profile_by_name(&self, name: &str) -> StoreResult<Option<(ProfileKey, Profile)>> {
        Ok(self
            .profiles
            .scan::<ByProfileName>(name.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|p| (pk.decoded, p)))
            .next())
    }

    /// Idempotent upsert on `name`; returns `(id, created)`.
    #[allow(clippy::too_many_arguments)]
    pub fn profile_upsert(
        &mut self,
        name: &str,
        matches: &str,
        theme: &str,
        style: &str,
        font_size: u64,
        enabled: u8,
        at: u64,
    ) -> StoreResult<(u64, bool)> {
        let row = Profile {
            name: name.to_string(),
            matches: matches.to_string(),
            theme: theme.to_string(),
            style: style.to_string(),
            font_size,
            enabled,
            updated_at: at,
        };
        match self.profile_by_name(name)? {
            Some((k, _)) => {
                self.profiles.put(&k, &row)?;
                Ok((k.id, false))
            }
            None => {
                let k = ProfileKey {
                    id: self.next_id(state::PROFILE_ID)?,
                };
                self.profiles.put(&k, &row)?;
                Ok((k.id, true))
            }
        }
    }

    /// Every profile, id order.
    pub fn profiles_all(&self) -> StoreResult<Vec<(ProfileKey, Profile)>> {
        let mut rows: Vec<(ProfileKey, Profile)> = Vec::new();
        for k in all_keys(&self.profiles)? {
            if let Some(p) = self.profiles.get_row(&k)? {
                rows.push((k, p));
            }
        }
        rows.sort_by_key(|(k, _)| k.id);
        Ok(rows)
    }

    /// Delete by name; `false` when there was nothing to delete.
    pub fn profile_delete_by_name(&mut self, name: &str) -> StoreResult<bool> {
        match self.profile_by_name(name)? {
            Some((k, _)) => self.profiles.purge(&k),
            None => Ok(false),
        }
    }

    // ---- proxy rules (ns 20): per-domain proxy selection ------------------

    /// One proxy rule by its upsert identity (`name`).
    pub fn proxy_rule_by_name(&self, name: &str) -> StoreResult<Option<(ProxyRuleKey, ProxyRule)>> {
        Ok(self
            .proxy_rules
            .scan::<ByProxyRuleName>(name.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|r| (pk.decoded, r)))
            .next())
    }

    /// Idempotent upsert on `name`; returns `(id, created)`.
    #[allow(clippy::too_many_arguments)]
    pub fn proxy_rule_upsert(
        &mut self,
        name: &str,
        domain: &str,
        proxy: &str,
        enabled: u8,
        at: u64,
    ) -> StoreResult<(u64, bool)> {
        let row = ProxyRule {
            name: name.to_string(),
            domain: domain.to_string(),
            proxy: proxy.to_string(),
            enabled,
            updated_at: at,
        };
        match self.proxy_rule_by_name(name)? {
            Some((k, _)) => {
                self.proxy_rules.put(&k, &row)?;
                Ok((k.id, false))
            }
            None => {
                let k = ProxyRuleKey {
                    id: self.next_id(state::PROXY_ID)?,
                };
                self.proxy_rules.put(&k, &row)?;
                Ok((k.id, true))
            }
        }
    }

    /// Every proxy rule, id order.
    pub fn proxy_rules_all(&self) -> StoreResult<Vec<(ProxyRuleKey, ProxyRule)>> {
        let mut rows: Vec<(ProxyRuleKey, ProxyRule)> = Vec::new();
        for k in all_keys(&self.proxy_rules)? {
            if let Some(r) = self.proxy_rules.get_row(&k)? {
                rows.push((k, r));
            }
        }
        rows.sort_by_key(|(k, _)| k.id);
        Ok(rows)
    }

    /// Delete by name; `false` when there was nothing to delete.
    pub fn proxy_rule_delete_by_name(&mut self, name: &str) -> StoreResult<bool> {
        match self.proxy_rule_by_name(name)? {
            Some((k, _)) => self.proxy_rules.purge(&k),
            None => Ok(false),
        }
    }

    // ---- ad filters (ns 10): the rules the adblock extension pulls ---------

    pub fn ad_rule_by_filter(&self, filter: &str) -> StoreResult<Option<(AdRuleKey, AdRule)>> {
        Ok(self
            .ad_rules
            .scan::<ByAdFilter>(filter.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|r| (pk.decoded, r)))
            .next())
    }

    /// Idempotent upsert on `filter`; returns `(id, created)`.
    pub fn ad_rule_upsert(
        &mut self,
        filter: &str,
        note: &str,
        enabled: u8,
        at: u64,
    ) -> StoreResult<(u64, bool)> {
        let row = AdRule {
            filter: filter.to_string(),
            note: note.to_string(),
            enabled,
            updated_at: at,
        };
        match self.ad_rule_by_filter(filter)? {
            Some((k, _)) => {
                self.ad_rules.put(&k, &row)?;
                Ok((k.id, false))
            }
            None => {
                let k = AdRuleKey {
                    id: self.next_id(state::AD_RULE_ID)?,
                };
                self.ad_rules.put(&k, &row)?;
                Ok((k.id, true))
            }
        }
    }

    pub fn ad_rules_all(&self) -> StoreResult<Vec<(AdRuleKey, AdRule)>> {
        let mut rows: Vec<(AdRuleKey, AdRule)> = Vec::new();
        for k in all_keys(&self.ad_rules)? {
            if let Some(r) = self.ad_rules.get_row(&k)? {
                rows.push((k, r));
            }
        }
        rows.sort_by_key(|(k, _)| k.id);
        Ok(rows)
    }

    /// The enabled filters, id order — what `/adblock` serves the extension.
    pub fn ad_rules_enabled(&self) -> StoreResult<Vec<String>> {
        Ok(self
            .ad_rules_all()?
            .into_iter()
            .filter(|(_, r)| r.enabled == 1)
            .map(|(_, r)| r.filter)
            .collect())
    }

    pub fn ad_rule_delete_by_filter(&mut self, filter: &str) -> StoreResult<bool> {
        match self.ad_rule_by_filter(filter)? {
            Some((k, _)) => self.ad_rules.purge(&k),
            None => Ok(false),
        }
    }

    // ---- export rules (ns 13): templates and per-site bindings ------------

    pub fn extract_rule_by_key(
        &self,
        key: &str,
    ) -> StoreResult<Option<(ExtractRuleKey, ExtractRule)>> {
        Ok(self
            .extract_rules
            .scan::<ByExtractKey>(key.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|r| (pk.decoded, r)))
            .next())
    }

    /// Upsert on `key`. The whole row is passed because a template is ten fields
    /// and a positional call of that length says nothing at the call site.
    pub fn extract_rule_put(&mut self, row: &ExtractRule) -> StoreResult<(u64, bool)> {
        match self.extract_rule_by_key(&row.key)? {
            Some((k, _)) => {
                self.extract_rules.put(&k, row)?;
                Ok((k.id, false))
            }
            None => {
                let k = ExtractRuleKey {
                    id: self.next_id(state::EXTRACT_RULE_ID)?,
                };
                self.extract_rules.put(&k, row)?;
                Ok((k.id, true))
            }
        }
    }

    pub fn extract_rules_all(&self) -> StoreResult<Vec<(ExtractRuleKey, ExtractRule)>> {
        let mut rows: Vec<(ExtractRuleKey, ExtractRule)> = Vec::new();
        for k in all_keys(&self.extract_rules)? {
            if let Some(r) = self.extract_rules.get_row(&k)? {
                rows.push((k, r));
            }
        }
        rows.sort_by_key(|(k, _)| k.id);
        Ok(rows)
    }

    pub fn extract_rule_delete(&mut self, key: &str) -> StoreResult<bool> {
        match self.extract_rule_by_key(key)? {
            Some((k, _)) => self.extract_rules.purge(&k),
            None => Ok(false),
        }
    }

    // ---- extraction hooks (ns 21): match conditions + JS source by rule key ----

    pub fn extract_hook_by_key(
        &self,
        key: &str,
    ) -> StoreResult<Option<(ExtractHookKey, ExtractHook)>> {
        Ok(self
            .extract_hooks
            .scan::<ByExtractHookKey>(key.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|r| (pk.decoded, r)))
            .next())
    }

    pub fn extract_hook_put(&mut self, row: &ExtractHook) -> StoreResult<(u64, bool)> {
        match self.extract_hook_by_key(&row.key)? {
            Some((k, _)) => {
                self.extract_hooks.put(&k, row)?;
                Ok((k.id, false))
            }
            None => {
                let k = ExtractHookKey {
                    id: self.next_id(state::EXTRACT_HOOK_ID)?,
                };
                self.extract_hooks.put(&k, row)?;
                Ok((k.id, true))
            }
        }
    }

    pub fn extract_hooks_all(&self) -> StoreResult<Vec<(ExtractHookKey, ExtractHook)>> {
        let mut rows: Vec<(ExtractHookKey, ExtractHook)> = Vec::new();
        for k in all_keys(&self.extract_hooks)? {
            if let Some(r) = self.extract_hooks.get_row(&k)? {
                rows.push((k, r));
            }
        }
        rows.sort_by_key(|(k, _)| k.id);
        Ok(rows)
    }

    pub fn extract_hook_delete(&mut self, key: &str) -> StoreResult<bool> {
        match self.extract_hook_by_key(key)? {
            Some((k, _)) => self.extract_hooks.purge(&k),
            None => Ok(false),
        }
    }

    /// The row that IS this url (the newest live one). Used where the url is the
    /// only handle the caller has — an export arrives with a url, and the file it
    /// writes is named after the row.
    pub fn page_id_for_url(&self, url: &str) -> StoreResult<Option<u64>> {
        let mut best: Option<(u64, u64)> = None;
        for k in all_keys(&self.pages)? {
            if let Some(p) = self.pages.get_row(&k)?
                && p.url == url
                && p.deleted_at == 0
                && best.is_none_or(|(_, opened)| p.opened_at > opened)
            {
                best = Some((k.id, p.opened_at));
            }
        }
        Ok(best.map(|(id, _)| id))
    }

    pub fn setting_by_key(&self, key: &str) -> StoreResult<Option<(SettingKey, Setting)>> {
        Ok(self
            .settings
            .scan::<BySettingKey>(key.as_bytes())
            .collect::<okm_core::error::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(_, pk, row)| row.map(|r| (pk.decoded, r)))
            .next())
    }

    /// Upsert on `key`: one row per key, so a save cannot leave a second copy of
    /// the same override behind for a reader to find instead.
    pub fn setting_put(&mut self, key: &str, value: &str, now_ms: u64) -> StoreResult<(u64, bool)> {
        let row = Setting {
            key: key.to_string(),
            value: value.to_string(),
            updated_at: now_ms,
        };
        match self.setting_by_key(key)? {
            Some((k, _)) => {
                self.settings.put(&k, &row)?;
                Ok((k.id, false))
            }
            None => {
                let k = SettingKey {
                    id: self.next_id(state::SETTING_ID)?,
                };
                self.settings.put(&k, &row)?;
                Ok((k.id, true))
            }
        }
    }

    pub fn setting_delete(&mut self, key: &str) -> StoreResult<bool> {
        match self.setting_by_key(key)? {
            Some((k, _)) => self.settings.purge(&k),
            None => Ok(false),
        }
    }

    pub fn feed_get(&self, page: u64) -> StoreResult<Option<Feed>> {
        self.feeds.get_row(&FeedKey { page })
    }

    /// Upsert a feed row and mark its page touched (the row's kind follows from this table).
    pub fn feed_put(&mut self, page: u64, feed: &Feed) -> StoreResult<()> {
        self.feeds.put(&FeedKey { page }, feed)?;
        self.touch_page(page);
        Ok(())
    }

    pub fn feeds_all(&self) -> StoreResult<Vec<(FeedKey, Feed)>> {
        let mut rows = Vec::new();
        for k in all_keys(&self.feeds)? {
            if let Some(r) = self.feeds.get_row(&k)? {
                rows.push((k, r));
            }
        }
        Ok(rows)
    }

    pub fn feed_content_get(&self, page: u64) -> StoreResult<Option<String>> {
        Ok(self
            .feed_contents
            .get_row(&FeedContentKey { page })?
            .map(|row| row.json))
    }

    /// Replace the feed's cached entry list; touches the source page so a delta reaches consoles.
    pub fn feed_content_put(&mut self, page: u64, json: &str) -> StoreResult<()> {
        self.feed_contents.put(
            &FeedContentKey { page },
            &FeedContent {
                json: json.to_string(),
            },
        )?;
        self.touch_page(page);
        Ok(())
    }

    pub fn settings_all(&self) -> StoreResult<Vec<(SettingKey, Setting)>> {
        let mut rows: Vec<(SettingKey, Setting)> = Vec::new();
        for k in all_keys(&self.settings)? {
            if let Some(r) = self.settings.get_row(&k)? {
                rows.push((k, r));
            }
        }
        rows.sort_by(|a, b| a.1.key.cmp(&b.1.key));
        Ok(rows)
    }

    /// Tag ids linked to a page — the forward direction, one prefix read on
    /// the relation table's own key (`page` leads it).
    pub fn tags_of_page(&self, page: &PageKey) -> StoreResult<Vec<TagKey>> {
        let probe = PrefixProbe::<PageTagKey>::new(page.id.to_be_bytes().to_vec());
        let mut out = Vec::new();
        for key in self.page_tags.scan_keys(&probe) {
            out.push(TagKey { id: key?.tag });
        }
        Ok(out)
    }

    /// Pages carrying a tag — the reverse direction, read through the declared
    /// lead face (`by_tag`). Its segment is the key's own `tag` bytes, so the
    /// tail is the whole pair and the page id comes straight out of it.
    pub fn pages_of_tag(&self, tag: &TagKey) -> StoreResult<Vec<PageKey>> {
        // Keys, not documents: the answer is the key tail of every entry and
        // nothing in the payload, so the payload tuple names `parts::Key` alone
        // and no row is ever fetched (the face's segment is the key's own bytes,
        // exactly the probe).
        self.page_tags
            .scan_exact::<__OkmLead_PageTag_by_tag>(&tag.id.to_be_bytes()[..])
            .parts::<(parts::Key,)>()
            .map(|hit| {
                hit.map(|(pk,)| PageKey {
                    id: pk.decoded.page,
                })
            })
            .collect::<okm_core::error::Result<Vec<_>>>()
    }

    /// Link a page to a tag (idempotent: the pair is the key, so a repeat
    /// write is the same entry).
    pub fn link_page_tag(&mut self, page: &PageKey, tag: &TagKey) -> StoreResult<()> {
        self.page_tags.put(
            &PageTagKey {
                page: page.id,
                tag: tag.id,
            },
            &PageTag {},
        )?;
        // the row renders its tag ids, so an edge change is a page-row change
        self.touch_page(page.id);
        Ok(())
    }

    pub fn unlink_page_tag(&mut self, page: &PageKey, tag: &TagKey) -> StoreResult<()> {
        self.page_tags.purge(&PageTagKey {
            page: page.id,
            tag: tag.id,
        })?;
        self.touch_page(page.id);
        Ok(())
    }
}
