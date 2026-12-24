# ADR-0014 — Extractor pipelines: staged JS rules over a document model

Date: 2026-12-24  Status: **Accepted** — implemented: new store side table `ExtractHook` (ns 21:
`key`, `matcher`, `source`, `enabled`, `updated_at`; `ExtractRule` ns 15 unchanged because okm
refuses a field addition without a layout generation), `rule:<name>` rows, daemon `pipeline_for`,
page-side JS stages (`dom`/`emit`/`md` over a block model, `ctx.data`, `ctx.hide`/`ctx.text`,
`doc.insertAfterTitle`/`insertAtLine`/`line`), capture and export push the same pipeline, console
extractor surface edits match and source. Rule keys are `tpl:<name>`, `site:<host>` and the new
general `rule:<name>`.

## Context

The extractor turns a live DOM into Markdown. Today `extract.rs::rules_for` merges every layer into
one flat rule object (built-in defaults, the config file's `extract` group, config `sites` by host
suffix from broadest to longest, then store `tpl:` and `site:` rows; a site row wins over the template
it names, empty fields keep the layer below). `markdown.js::pageAsMarkdown` then runs one fixed
pipeline with that object: pick the `content` root, mark the `drop` selectors, walk the DOM into
markdown blocks, join them, optionally prepend `# title`, and collect meta. A rule can only fill
parameters. It cannot act on a position in the output, rewrite text while walking the DOM, hide a
block and move it elsewhere after rendering, or carry a value from one step to another.

That is not enough for real sites. On a WeChat article the account/author line (`#js_name` and
`#publish_time` inside `#meta_content`) lands right after the title in one capture, but its block
position is a property of the page's DOM order, not a contract: video, image and reposted articles
differ, and title/content-root choices shift it. The robust handle is the DOM container; a
`line == 2` output rule is a convenience for the default template, not a way to recognise the page.
An author page with its byline at the bottom needs the opposite shape: match the page by selector and
text regex, remove the footer block, remember what it said, and insert it after the title in a later
stage. Rules should also be able to refine or cancel what an earlier rule did, not only pick a field.

Constraints from the existing split:

- The DOM exists only in the page (ADR-0008). Extraction runs in Chrome, under skiff's injected
  script (`crates/skiff-window/src/markdown.js`); the daemon never parses HTML.
- There are two callers. Capture is synchronous: `collect`/`batch` push rules with
  `window.__skiff_rules(...)` and then call `window.__skiff_capture_now()`; export is async and asks
  `/extract_for`. Both must run the same pipeline.
- Rules are edited from the console's extractor surface and live in the store (ns 15 `ExtractRule`,
  with a config-file layer for defaults). They are user-authored local configuration, like key
  bindings and modifier scripts, not remote content.

## Decision

Extraction becomes a pipeline of named stages over an explicit document model, driven by small
JavaScript rules executed in the page. The default pipeline always runs; matching rules add hooks to
its stages and can replace or remove what earlier rules produced.

### Language: JavaScript, and only in the page

Rules are JavaScript because the DOM stage can only run where the DOM is, and the page is V8. There
is no second runtime to embed in the page for Lua/Python/WASM, and no DOM bridge worth building for
one. The daemon stays Rust: it resolves which rules match, stores them, and owns filename/frontmatter;
it does not run extraction hooks. A daemon-side script engine would be a second vocabulary with no
DOM and no advantage. JS here is a constrained rule dialect over the stage APIs, not a general
extension runner: no imports, no network, no timers, no access to `window.__skiff_*` beyond the
context object.

Rules are stored as source text, instantiated per extraction. A rule that throws is skipped and
reported (console/log/flash); the default pipeline continues. State lives for one extraction only.
Rules must not be able to hang extraction: every stage is called synchronously with no await.

Execution context matters: injecting the rule runner into the page's main world may hit a strict
page CSP (`unsafe-eval`) when a rule is compiled or evaluated. The implementation must verify this on
`mp.weixin.qq.com`; if the main world refuses, the runner runs in a CEF isolated world (with the DOM
still reachable) and both capture and export use that world. The design requires an execution path
that works on strict-CSP pages, not a fallback that silently drops rules.

### Stages and the document model

The DOM walk stops producing Markdown strings directly. It produces a block model first, then renders
it:

1. `select` — decide which rules match. Matching is data, not code, and reuses the Markdown profile
   condition shape: host suffix (`mp.weixin.qq.com`), `/regex/` against the URL/host, and a CSS
   `selector` plus `text` (literal or `/regex/`) evaluated against the live DOM. Layers keep the
   existing order (defaults → config `extract` group → config `sites` broadest→longest → store
   template → store `site:` rows broadest→longest); within a layer, more specific host first wins
   later. A rule matches at most once per extraction.
2. `dom` — hooks during traversal of the chosen root. A rule can query elements, rewrite text, hide
   or drop a node, replace a node, and write a value into `ctx.data`. This is where a CSS-selector
   text rewrite belongs.
3. `emit` — the walk ends in a block list: each block has a kind (`heading`, `paragraph`, `quote`,
   `list`, `code`, `table`, `image`, `rule`, `raw`), its inline content or rendered Markdown, and
   the source element when there was one. Emit ops act on this list: insert, wrap, remove, replace,
   or hide a block by block index or by `atLine` (`line == 2` → insert `> xxxx`). This is the output
   stage.
4. `md` — render the block model to Markdown and run document-level transforms on it: move a block
   after the title, insert a captured value, reorder, merge. This is where the footer byline removed
   in `dom` is put under the heading.
5. `finish` — the existing tail: deterministic title/`#` block, frontmatter/meta, and (daemon-side)
   filename.

The title is synthesized as an explicit heading block before any line-numbered stage runs, so line
numbers do not shift when `h1` changes. **Line numbers are 1-based non-empty rendered Markdown lines
of the current document, title included; blank separator lines never count.** In the WeChat sample
that makes the title line 1 and the account line line 2. Structural ops (moving, hiding, replacing)
use block indices; `atLine` is a predicate over the rendered line span of the block list, for rules
that think in the output text. Raw Markdown regex is not the structural API (code fences, lists and
quotes span lines).

### Context and cross-stage data

Every stage receives one context object:

```
ctx = {
  url, host, title,
  data,                     // plain object shared by all stages of this extraction
  query(sel), queryAll(sel),
  hide(nodeOrSel), text(node, replacement),
  doc,                       // blocks (emit) / rendered document (md)
}
```

`ctx.data` is the contract for data passed between stages. JavaScript closures also work — a rule
factory can close over a local variable and expose `dom` and `md` functions from the same instance —
but closures are not persisted, not shared across rules, and not visible to the console/debugger;
`ctx.data` is what rules should use. All stages run in the page during one extraction, so both the
context object and closures are alive for that run; nothing is carried across navigations, exports or
processes.

A footer-byline rule shows the shape (illustrative, not final API names):

```js
// match: { host: "example.com", selector: ".post-footer", text: /作者[：:]/ }
dom(ctx) {
  const el = ctx.query(".post-footer .author");
  if (!el) return;
  ctx.data.author = el.textContent.trim();
  ctx.hide(el);                    // hidden from this extraction only
},
md(ctx, doc) {
  if (ctx.data.author) doc.insertAfterTitle({ kind: "quote", text: ctx.data.author });
}
```

A WeChat rule can do both the robust DOM half and the convenience output half:

```js
// match: { host: "mp.weixin.qq.com" }
dom(ctx) {
  const name = ctx.query("#js_name")?.textContent?.trim() || "";
  const when = ctx.query("#publish_time")?.textContent?.trim() || "";
  if (name) {
    ctx.data.byline = when ? `${name} · ${when}` : name;
    ctx.hide("#meta_content");
  }
},
md(ctx, doc) {
  if (ctx.data.byline) doc.insertAfterTitle({ kind: "quote", text: ctx.data.byline });
}
```

### Composition and override

Matching rules all run, in the layer/specificity order above, as ops within each stage in that same
order. Later ops see the DOM/blocks/document as earlier ops left it, and `ctx.data` persists across
stages. Override means one of:

- a later op acts on the current result (hides a block an earlier rule emitted, rewrites text an
  earlier rule wrote, removes an earlier rule's node);
- a rule with the same key replaces the earlier row at the store layer;
- a more specific layer/host rule refines a broader one.

There is no implicit short-circuit: a matching rule does not disable the default pipeline or other
rules unless it explicitly removes or hides their output. Existing declarative fields (`content`,
`drop`, `cover`, `images`, `links`, `meta`, `h1`, `filename`) remain valid on rules and lower into
the default pipeline's parameters; a row that only fills those fields behaves as today. New rows
carry a `match` object and a JS `source`; old rows stay readable until migrated or edited.

### Storage and UI

`ExtractRule` keeps `key` as the identity (`tpl:<name>` / `site:<host>`) and keeps the legacy fields
so existing rows keep working. The pipeline half is a side table, `ExtractHook` (ns 21), keyed by
the same rule key and carrying `matcher` (JSON), `source` (JS text), `enabled`, `updated_at` — okm
refuses a field addition to ns 15 without a new layout generation, and a side record is a side
table (okm ADR-0093). A `rule:<name>` row has an empty `ExtractRule` row for identity/enabled plus
an `ExtractHook` row; `tpl:`/`site:` rows may carry a hook too. Existing rows without a hook read
as an empty pipeline plus their legacy fields, which is exactly the old behaviour. `/extract_rule_set`
writes both tables in one call; an empty source+matcher deletes the hook; `/extract_rule_del`
removes both rows.

The console's `extractor` surface edits key, match conditions, legacy fields and the JS source
(textarea with a fixed line gutter, not a full editor embedded in the console). Saving validates
syntax by parsing (not executing) the rule in the browser process before the store write, and the
surface shows parse errors beside the row.

### Paths that must agree

- Capture: `collect`/`batch` resolve the ordered rule plan and push source strings on
  `window.__skiff_rules(...)`; `markdown.js` instantiates them before the synchronous
  `__skiff_capture_now()` call. The source must arrive before the call (the current synchronous
  contract stays; no async rule fetch inside capture).
- Export: `m` asks `/extract_for` and runs the same stages asynchronously before `/export_md`.
- Reader/book export is outside the extractor (it has no DOM of a web page); it keeps its own
  converter.

## Consequences

- Rules become procedural without giving up the current field inheritance: the common case stays a
  few declarative fields, and sites that need more write a small JS hook.
- One extra model layer (blocks) between DOM and Markdown makes line/block ops and moves possible
  without regexing Markdown strings; the renderer must stay in step with ADR-0008's Markdown shapes
  so exports round-trip.
- Rule source is trusted local configuration. The implementer must prove the runner works on
  strict-CSP pages (isolated world if needed) before the feature is called done; falling back to
  "rules silently do nothing on some sites" is not acceptable.
- Rules that mutate DOM-visible nodes through skiff helpers are hidden/marked in the extraction
  view, never removed from the live page's DOM; extraction must not alter what the reader sees.
- Not in scope: general-purpose scripting (imports/network/timers), a Markdown parser dependency,
  daemon-side execution, persistent state between extractions, or cross-rule closure sharing.

## Alternatives considered

- **Declarative op JSON only** (stages as data, no JS): safe and serializable, but the escape hatch
  is always one weird site away, and expressing "read this node, then insert its text elsewhere"
  needs a state-machine vocabulary. Rejected for the hook stages; declarative `match` and legacy
  fields still cover the common case.
- **Another language in the page (Lua/WASM/Python)**: requires a second runtime embedded into every
  page and a DOM bridge, with no current consumer. Rejected.
- **Regex post-processing on Markdown in the daemon**: breaks on multi-line constructs, has no DOM
  to match against, and cannot carry the page's own structure. Rejected as the primary model.
- **One config per whole flow (current shape extended with fields)**: would make every new site
  pattern a new field in `ExtractRule` and a new branch in `pageAsMarkdown`. Rejected.
