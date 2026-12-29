# Extraction: a default pipeline with layered rules

Status: the rule pipeline is implemented (ADR-0014). Markdown is the one output target so far; the JSON
target the block model allows is design-only — there is no `/extract_json` verb and no JSON export path
today. The design record is `docs/ADR-0014-extractor-pipelines.md`; the markdown file shape is
`docs/ADR-0008-markdown-export.md`.

## The model

Extraction turns a live page into a document without a per-site template. Three pieces do it:

- **A default pipeline** walks the DOM once: pick the content root, skip dropped elements, walk what
  remains into a block list, render the block list. It needs no rule at all, and every page starts with
  it.
- **Specialized rules** are records matched by page features — host suffix, URL pattern, CSS selector,
  text pattern. A matched rule is a small hook into the pipeline's stages, not a replacement for the
  pipeline: it acts on the part the default gets wrong.
- **One engine** combines them. The page engine (`crates/skiff-window/src/markdown.js`) takes the
  ordered rule list the daemon supplies, runs every matching rule in layer order over one block model
  and one shared context, and renders the target.

Rules are rows in the store. The console's `extractor` surface edits them, and the same verbs edit them
from a script or by an AI; a rule is a diff against the default, not a full script per page template.
A page whose default output is already right needs no rule at all. Rules act on the block model, never
on Markdown text, so a rule set is independent of the target renderer.

## Layers and priority

Two parameter layers and one hook order; a later layer wins, and a field a rule leaves empty keeps the
layer below it.

Flat (legacy) parameters — `content`, `drop`, `cover`, `images`, `links`, `meta`, `filename`,
`minWidth`, `minHeight`, `maxImages`, `h1` — merge field by field, from low to high:

1. built-in defaults (the engine's `RULES`, matching `extract::defaults()`);
2. config file `extract { }` group;
3. config file `extract.sites` — matched by host suffix, broadest to longest;
4. store `tpl:<name>` — the template named by the most specific matched `site:` row, else `article`
   (`tpl:article`);
5. store `site:<host>` rows — matched by host suffix, broadest to longest.

Pipeline hooks run in the same spirit, more specific later, and every rule whose match holds is kept:

1. config `extract.sites` entries that carry a `source` — broadest host suffix first;
2. the selected store template's hook (`tpl:<name>`);
3. store `site:<host>` hooks — broadest host suffix first;
4. store `rule:<name>` hooks — host condition pre-filtered by the daemon, broadest host first then key.

The match object is data in the Markdown-profile condition shape: `host` (suffix, a leading dot
ignored), `url` (literal substring or `/regex/`), `selector` (a CSS selector that must exist in the
document) and `text` (literal or `/regex/` tested against the selector's text, or against the page
body when no selector is given). The daemon filters by what it can see without the DOM (host suffix,
template, site rows); the page evaluates the full match object in `ruleMatches`, because selector and
text need the live document.

Priority is an order, not a number, and it is refinement rather than selection. All matching rules run
in the order above; within a stage a later op sees what an earlier op left and can hide, rewrite,
remove or replace it. A rule whose key equals an earlier row replaces that row at its layer, and a
more specific host or layer always comes later. There is no implicit short-circuit: a matching rule
does not disable the default pipeline or the other rules unless it explicitly removes or hides their
output. A rule carries only the part the default fails at.

## Stages and the block model

The DOM walk produces blocks, not strings. Rules and the renderer work on the same model.

- **select** — the daemon builds the ordered pipeline (`extract::pipeline_for`, `rules_for` for the
  flat parameters); the page engine then evaluates `ruleMatches` for each rule and instantiates its
  source with `new Function(source)()` (the factory returns the hooks; a load error is reported and
  the rule skipped).
- **dom(ctx)** — hooks run before the walk. A rule queries elements, rewrites extracted text, hides or
  removes a node from this extraction, or stores a value in `ctx.data`. The live page DOM is never
  altered: `ctx.hide` adds nodes to the extraction skip set, `ctx.text` writes the extraction rewrite
  map.
- **walk** — the DOM walk (`blocks(root, st)`) applies the skip/rewrite maps and turns the content
  root into block objects: `heading` (with `level`), `paragraph`, `quote`, `list`, `code`, `table`,
  `image`, `rule`, `raw`. A title block (`h1`) is synthesized before line-numbered stages run.
- **emit(ctx, doc)** — hooks act on the block list: insert, wrap, remove, replace, hide a block by
  block index or by a line predicate (`atLine`).
- **md(ctx, doc)** — hooks act on the rendered document: move a block, insert after the title, insert
  a value carried in `ctx.data`, reorder, merge.
- **finish** — the existing tail: `doc.toMarkdown()`, `meta()`, and the daemon-side filename
  (`extract::filename_for`) and frontmatter (`export.rs`).

The context object is one per extraction: `url`, `host`, `title`, `root`, `data` (a plain object
shared by every stage and every rule of this extraction), `query`/`queryAll`, `hide(target)`,
`text(target, valueOrFn)` and block factories. The document object (`doc`) exposes `blocks`,
`block`, `insert`, `insertAtLine`, `replaceAtLine`, `removeAtLine`, `line`, `removeWhere`,
`insertAfterTitle` and `toMarkdown`. Line numbers are 1-based non-empty rendered Markdown lines of the
current document, title included; blank separator lines never count. Structural ops use block indices;
`insertAtLine` is a convenience predicate for rules that think in output lines. Raw Markdown regex is
not the structural API — code fences, lists and quotes span lines.

Rules are synchronous JavaScript function bodies whose factory returns `{ dom, emit, md }`. There are
no imports, no network, no timers, no awaits. A rule that throws in a stage is reported
(`window.__skiff_rule_errors`, `console.warn`) and skipped; the default pipeline and the other rules
continue. Rule state lives for one extraction; `ctx.data` is the cross-stage contract, while closures
work only within one rule instance and are neither shared nor persisted.

Two callers run the same engine: export (`m`) asks `/extract_for` asynchronously and then runs
`pageAsMarkdown`; capture/collect/batch push the same plan with `window.__skiff_rules(rules, pipeline)`
and run `__skiff_capture_now()` synchronously. The source must arrive before the synchronous call.

## Where it lives

- Daemon: `crates/skiffd/src/extract.rs` — `defaults`, `rules_for` (flat merge), `pipeline_for` (hook
  order), `filename_for`, and the `host_of` suffix rule. Verbs `/extract_for`, `/extract_rule_ls`,
  `/extract_rule_set`, `/extract_rule_del`; the markdown file write and frontmatter in `export.rs`.
- Page engine: `crates/skiff-window/src/markdown.js` — `RULES` fallback defaults, `ruleMatches`,
  `blocks`, `makeDoc`, `makeContext`, `runStage`, `pageAsMarkdown`, and the export/capture entry points
  (`__skiff_export`, `__skiff_capture_now`, `__skiff_rules`).
- Store: `ExtractRule` (ns 15) holds the rule identity (`key`) and the legacy parameter fields;
  `ExtractHook` (ns 21) holds `matcher` (match JSON), `source` (JS), `enabled`, `updated_at` — a side
  table because okm refuses a field addition to an existing table without a layout generation. A
  `rule:<name>` row has an empty `ExtractRule` row plus its hook; `tpl:`/`site:` rows may carry a hook
  as well.
- Console: `crates/skiff-panel/ui/src/extractor.ts` edits key, match host/url/selector/text, legacy
  fields and JS source; saving parses the source (`new Function`, no execution) before the store
  write and shows parse errors beside the row.

Rules are evaluated in the page's main world; `new Function` was verified working on
`mp.weixin.qq.com`. ADR-0014 requires the runner to work on strict-CSP pages — an isolated world if
the main world refuses — rather than silently dropping rules.

## Targets: Markdown and JSON

The block model is the seam between what the page says (blocks: kind, inline text/Markdown, source
element) and how it is written (renderer). Markdown is the implemented renderer: `doc.toMarkdown()`
plus the meta/frontmatter/filename tail. A JSON target is a second renderer over the same blocks —
same selection, same stages, same rules, a different serializer — and is design-only: no verb, no
file path, and no renderer exist today. Because rules act on blocks, a JSON renderer reuses the rule
set unchanged.

## Not in the model

- No HTML parsing in the daemon (ADR-0008): the DOM exists only in the page, so the walk and all DOM
  hooks run there; the daemon resolves, stores and names files.
- No daemon-side script execution, no second runtime in the page (no Lua/WASM/Python), no DOM bridge.
- No imports, network or timers in rules; no persistent state across extractions; no cross-rule
  closure sharing.
- No numeric priority field: order is layer then specificity (host suffix length, then key).
- Reader/book export (PDF, EPUB, Markdown reader documents) is a separate converter in the reader,
  not this extractor.
- Declarative op JSON without JS was rejected as the only vocabulary (ADR-0014): `match` is data, the
  stage hooks are code; legacy parameter fields remain the declarative common case.

## Maintaining rules

A rule is a named record with a scope and a hook. Identity is `rule:<name>`, `site:<host>` or a
`tpl:<name>` row; `match` says when it applies; the hook says what the default misses. The console
surface and the store verbs (`/extract_rule_set`, `/extract_rule_del`, read with
`/extract_rule_ls`) are the same writing surface for a person and for an AI maintaining rules — there
is no separate authoring format or per-site script.

Verification goes through the same path the user uses: `skiffd md --stdout <url>` runs `/extract_for`
plus the page pipeline against the real page, so a rule can be checked before and after an edit; the
export verb and capture path apply the identical plan. A rule that needs the page's DOM order is
written against the selector that holds the value, not against a line number; a value that has to
travel between stages goes through `ctx.data`; and a rule that matches nothing is deleted rather than
left as a layer. Errors stay contained per rule and per stage so a broken rule never kills the default
extraction.
