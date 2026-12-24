// Extractors — the table `/extract_rules` answers from: how a page's content is
// found, not how the result is written. Same split as `/adblock`: config.kdl owns
// the defaults, everything tuned by looking at the result lives in the store,
// edited here and effective on the next export.
//
// One row is a template (`tpl:name`) or a host's binding (`site:host`). One way to
// edit: click the row, it loads into the form, change, save.

import { createRoot, createSignal, el, txt, show, list } from "./dom.js";
import type { Scope } from "./api.js";
import type { View } from "./view.js";

const VIEW = "extractor";

export function mount(scope: Scope): View {
  const [rows, setRows] = createSignal([]);
  const [err, setErr] = createSignal("");

  // Controlled inputs: a row has to be loaded INTO the form, which is the one
  // thing an uncontrolled input cannot do.
  const [key, setKey] = createSignal("");
  const [template, setTemplate] = createSignal("");
  const [content, setContent] = createSignal("");
  const [drop, setDrop] = createSignal("");
  const [images, setImages] = createSignal("");
  const [links, setLinks] = createSignal("");
  const [meta, setMeta] = createSignal("");
  const [filename, setFilename] = createSignal("");
  const [minWidth, setMinWidth] = createSignal("");
  const [h1, setH1] = createSignal(false);
  const [matchHost, setMatchHost] = createSignal("");
  const [matchUrl, setMatchUrl] = createSignal("");
  const [matchSelector, setMatchSelector] = createSignal("");
  const [matchText, setMatchText] = createSignal("");
  const [source, setSource] = createSignal("");

  let live = true;
  let timer: any = 0;
  let loadSeq = 0;

  async function pull(): Promise<void> {
    const my = ++loadSeq;
    try {
      const answer = await scope.request("/extract_rule_ls", {});
      if (!live || my !== loadSeq) return;
      const rules = Array.isArray(answer?.rules) ? answer.rules : [];
      setRows(rules);
      setErr("");
    } catch (e: any) {
      if (!live || my !== loadSeq) return;
      setErr(e?.message ? String(e.message) : String(e));
    }
  }

  // A burst of events is one reason to re-read, not N of them.
  function schedulePull(ms: number): void {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = 0;
      if (live) void pull();
    }, ms);
  }

  async function post(path: string, body: any): Promise<void> {
    try {
      await scope.verb(path, body);
      if (live) setErr("");
    } catch (e: any) {
      if (live) setErr(e?.message ? String(e.message) : String(e));
    }
    if (live) schedulePull(150);
  }

  function save(): void {
    const k = key().trim();
    if (
      !(k.startsWith("tpl:") || k.startsWith("site:") || k.startsWith("rule:")) ||
      k.length < 5
    ) {
      setErr("key must be tpl:<name>, site:<host> or rule:<name>");
      return;
    }
    const match: Record<string, string> = {};
    if (matchHost().trim()) match.host = matchHost().trim();
    if (matchUrl().trim()) match.url = matchUrl().trim();
    if (matchSelector().trim()) match.selector = matchSelector().trim();
    if (matchText().trim()) match.text = matchText().trim();
    const body: Record<string, any> = {
      key: k,
      template: template(),
      content: content(),
      drop: drop(),
      images: images(),
      links: links(),
      meta: meta(),
      filename: filename(),
      h1: h1(),
      match,
      source: source(),
    };
    if (source().trim()) {
      try {
        new Function(source());
      } catch (e: any) {
        setErr("source: " + (e?.message ? String(e.message) : String(e)));
        return;
      }
    }
    const mw = minWidth().trim();
    if (/^[0-9]+$/.test(mw)) {
      const n = Number(mw);
      if (Number.isFinite(n)) body.minWidth = n;
    }
    void post("/extract_rule_set", body);
  }

  function remove(k: string): void {
    const ok = window.confirm(`delete rule ${JSON.stringify(k)}?`);
    if (ok) void post("/extract_rule_del", { key: k });
  }

  function load(r: any): void {
    setKey(String(r?.key ?? ""));
    setTemplate(String(r?.template ?? ""));
    setContent(String(r?.content ?? ""));
    setDrop(String(r?.drop ?? ""));
    setImages(String(r?.images ?? ""));
    setLinks(String(r?.links ?? ""));
    setMeta(String(r?.meta ?? ""));
    setFilename(String(r?.filename ?? ""));
    const mw = r?.minWidth ?? r?.min_width;
    setMinWidth(!mw || Number(mw) === 0 ? "" : String(mw));
    setH1(!!r?.h1);
    let m: any = r?.match ?? r?.matcher ?? {};
    if (typeof m === "string") {
      try {
        m = JSON.parse(m);
      } catch {
        m = {};
      }
    }
    if (!m || typeof m !== "object") m = {};
    setMatchHost(String(m.host ?? ""));
    setMatchUrl(String(m.url ?? ""));
    setMatchSelector(String(m.selector ?? ""));
    setMatchText(String(m.text ?? ""));
    setSource(String(r?.source ?? ""));
  }

  function area(label: string, ph: string, sig: () => string, set: (v: string) => void): HTMLElement {
    return el(
      "div",
      { class: "hk-f" },
      el("span", { class: "meta" }, label),
      el("textarea", {
        class: "hk-in",
        rows: 8,
        placeholder: ph,
        style: "min-height:120px;font-family:ui-monospace,SFMono-Regular,monospace",
        value: sig,
        onInput: (ev: any) => set(ev.target.value),
      }),
    );
  }

  function field(label: string, ph: string, sig: () => string, set: (v: string) => void): HTMLElement {
    return el(
      "div",
      { class: "hk-f" },
      el("span", { class: "meta" }, label),
      el("input", {
        class: "hk-in",
        type: "text",
        placeholder: ph,
        value: sig,
        onInput: (ev: any) => set(ev.target.value),
      }),
    );
  }

  let destroy: () => void = () => {};
  let root: HTMLElement;

  createRoot((dispose) => {
    root = el(
      "div",
      { class: "hk-wrap col" },
      el(
        "header",
        { class: "hdr" },
        el(
          "div",
          { class: "hk-edit" },
          field("key", "tpl:article  or  site:mp.weixin.qq.com  or  rule:<name>", key, setKey),
          field("template", "site rows: which template (empty = article)", template, setTemplate),
          field("match host", "rule rows: host suffix (empty = any host)", matchHost, setMatchHost),
          field("match url", "rule rows: /regex/ or literal against the full url", matchUrl, setMatchUrl),
          field("match selector", "rule rows: a CSS selector that must exist", matchSelector, setMatchSelector),
          field("match text", "rule rows: literal or /regex/ against selector/page text", matchText, setMatchText),
          field(
            "content",
            "selector chain, first hit is the root (empty = article, main, [role=main])",
            content,
            setContent,
          ),
          field("drop", "removed inside the root (empty = the built-in list)", drop, setDrop),
          field("images", "keep / drop / link", images, setImages),
          field("links", "keep / strip", links, setLinks),
          field("meta", "page facts for the frontmatter: author, published, site", meta, setMeta),
          field("filename", "{date}-{host}-{title} — the id always leads", filename, setFilename),
          field("minWidth", "narrower pictures are not content", minWidth, setMinWidth),
          el(
            "div",
            { class: "hk-f" },
            el(
              "label",
              { class: "meta" },
              el("input", {
                type: "checkbox",
                checked: h1,
                onChange: (ev: any) => setH1(!!ev.target.checked),
              }),
              " h1: write the title as the first line",
            ),
          ),
          area(
            "source (JS)",
            "return { dom(ctx) { ... }, emit(ctx, doc) { ... }, md(ctx, doc) { ... } }",
            source,
            setSource,
          ),
          el(
            "div",
            { class: "hk-f" },
            el("button", { class: "b", onClick: () => save() }, "save"),
            el("span", { class: "meta" }, "stored in the store (ns 15); the next export uses it"),
          ),
        ),
      ),
      el(
        "main",
        { class: "tree" },
        show(
          () => !!err(),
          () => el("div", { class: "hk-err" }, txt(err)),
        ),
        show(
          () => rows().length === 0 && !err(),
          () =>
            el(
              "div",
              { class: "meta" },
              "no rules yet — exports use the built-in article template",
            ),
        ),
        show(
          () => rows().length > 0,
          () =>
            list(
              () => rows(),
              (r: any) => JSON.stringify([r?.key, r?.updated_at, r?.enabled, r?.filename]),
              (r: any) => {
                const k = String(r?.key ?? "");
                const what = k.startsWith("tpl:") ? "tpl" : "site";
                const desc = `${r?.template || "—"} · images ${r?.images || "—"} · meta ${
                  r?.meta || "—"
                } · ${r?.filename || "—"}`;
                return el(
                  "div",
                  { class: "ncard hk" },
                  el(
                    "div",
                    { class: "row1" },
                    el("span", { class: "meta" }, what),
                    el(
                      "button",
                      { class: "hk-name", title: "点它把这一行装进上面的表单", onClick: () => load(r) },
                      k,
                    ),
                    el("span", { class: "hk-match" }, desc),
                    el(
                      "span",
                      { class: "meta" },
                      txt(() => (r?.enabled ? "" : "disabled")),
                    ),
                    el("span", { class: "spacer" }),
                    el(
                      "button",
                      { class: "act del", title: "Delete", onClick: () => remove(k) },
                      "🗑",
                    ),
                  ),
                );
              },
            ),
        ),
      ),
    );

    destroy = () => {
      live = false;
      if (timer) {
        clearTimeout(timer);
        timer = 0;
      }
      dispose();
    };
  });

  scope.onResync(() => {
    if (live) schedulePull(150);
  });

  void pull();

  return { el: root, full: true, destroy };
}