// The modifiers view — ns 9's page-shaping rule set (修改器: JS as data, one guarded
// source per matching page). Governed through `/modifier_list` / `/modifier_set` /
// `/modifier_delete`.
//
// A row carries the shared rule condition: `domain` (`*`/empty = all; suffix like
// `example.com`; or `/regex/`), optional `selector` (existence), optional `text`
// (literal or `/regex/`, matched against page text — or the selector's node text
// when a selector is given). No content fields means no DOM lookup at all.

import type { Scope } from "./api.js";
import type { View } from "./view.js";
import { el, show, list, txt, createSignal, createEffect, timeAgo } from "./dom.js";

interface ModifierRow {
  id: number;
  name: string;
  domain: string;
  selector: string;
  text: string;
  code: string;
  enabled: number;
  updated_at: number;
}

interface Draft {
  name: string;
  fresh: boolean;
  domain: string;
  selector: string;
  text: string;
  code: string;
}

function ruleSummary(m: { domain: string; selector: string; text: string }): string {
  const parts: string[] = [];
  parts.push((m.domain || "*").trim() || "*");
  if (m.selector) parts.push(`sel ${m.selector}`);
  if (m.text) parts.push(`txt ${m.text}`);
  return parts.join(" · ");
}

export function mount(scope: Scope): View {
  const [rows, setRows]: [() => ModifierRow[], (v?: any) => any] = createSignal([]);
  const [err, setErr] = createSignal("");
  const [open, setOpen] = createSignal(false);
  const [seq, setSeq] = createSignal(0);
  let draft: Draft = { name: "", fresh: false, domain: "", selector: "", text: "", code: "" };

  let pullAt = 0;
  const pull = () => {
    if (pullAt) clearTimeout(pullAt);
    pullAt = setTimeout(() => {
      pullAt = 0;
      scope.request("/modifier_list", {}).then(
        (r: any) => {
          setRows(Array.isArray(r?.modifiers) ? r.modifiers : []);
          setErr("");
        },
        (e: any) => setErr(String(e?.message ?? e)),
      );
    }, 150);
  };

  createEffect(() => {
    seq();
    pull();
  });
  scope.onResync(() => pull());

  const post = (path: string, body: any) => {
    scope.verb(path, body).then(
      () => setErr(""),
      (e: any) => setErr(String(e?.message ?? e)),
    ).finally(() => setSeq((g) => g + 1));
  };

  const toggle = (m: ModifierRow) => {
    post("/modifier_set", { name: m.name, enabled: m.enabled === 1 ? 0 : 1 });
  };
  const remove = (m: ModifierRow) => {
    if (window.confirm(`delete modifier ${JSON.stringify(m.name)}?`)) {
      post("/modifier_delete", { name: m.name });
    }
  };
  const edit = (m: ModifierRow) => {
    draft = {
      name: m.name,
      fresh: false,
      domain: m.domain || "",
      selector: m.selector || "",
      text: m.text || "",
      code: m.code,
    };
    setOpen(true);
  };
  const newModifier = () => {
    draft = { name: "", fresh: true, domain: "", selector: "", text: "", code: "" };
    setOpen(true);
  };
  const save = () => {
    const d = { ...draft };
    const name = d.name.trim();
    if (!name || !d.code.trim()) {
      setErr("a modifier needs a name and code");
      return;
    }
    // Every rule field is sent every time: emptying a field must clear it, not keep the old one.
    post("/modifier_set", {
      name,
      domain: d.domain,
      selector: d.selector,
      text: d.text,
      code: d.code,
    });
    setOpen(false);
  };

  const input = (placeholder: string, value: string, set: (v: string) => void) =>
    el("input", {
      class: "hk-in",
      type: "text",
      placeholder,
      value,
      onInput: (ev: Event) => set((ev.target as HTMLInputElement).value),
    });

  const editor = (): Node => {
    const d = draft;
    const nameField = d.fresh
      ? input("name", d.name, (v) => { draft.name = v; })
      : el("span", { class: "hk-name", title: "the upsert identity" }, d.name);
    return el(
      "div",
      { class: "hk-edit" },
      el("div", { class: "hk-f" }, nameField),
      el("div", { class: "hk-f" }, input(
        "domain: * or empty = all, suffix example.com, or /regex/",
        d.domain,
        (v) => { draft.domain = v; },
      )),
      el("div", { class: "hk-f" }, input(
        "selector: optional CSS selector (existence only; with text, matches its node text)",
        d.selector,
        (v) => { draft.selector = v; },
      )),
      el("div", { class: "hk-f" }, input(
        "text: optional literal or /regex/ (page text, or the selector's node text)",
        d.text,
        (v) => { draft.text = v; },
      )),
      el(
        "div",
        { class: "hk-f" },
        el(
          "textarea",
          {
            class: "hk-code-in",
            spellcheck: "false",
            placeholder: "code — the JavaScript injected into matching pages",
            onInput: (ev: Event) => {
              draft.code = (ev.target as HTMLTextAreaElement).value;
            },
          },
          d.code,
        ),
      ),
      el(
        "div",
        { class: "hk-f" },
        el("button", { class: "b", onClick: save }, "save"),
        el("button", { class: "b", onClick: () => setOpen(false) }, "cancel"),
      ),
    );
  };

  const modifierRow = (m: ModifierRow): Node => {
    const on = m.enabled === 1;
    const code = m.code || "";
    const preview = (code.split("\n")[0] || "").trim();
    return el(
      "div",
      { class: "ncard hk" },
      el(
        "div",
        { class: "row1" },
        el(
          "button",
          {
            class: on ? "b hk-on" : "b",
            title: "enabled: injected into matching pages (disable stops future documents only)",
            onClick: () => toggle(m),
          },
          on ? "on" : "off",
        ),
        el("span", { class: "hk-name" }, m.name),
        el("span", { class: "hk-match", title: ruleSummary(m) }, ruleSummary(m)),
        el("span", { class: "meta" }, timeAgo(m.updated_at || 0)),
        el("span", { class: "spacer" }),
        el("button", { class: "b", onClick: () => edit(m) }, "edit"),
        el("button", { class: "act del", title: "Delete", onClick: () => remove(m) }, "🗑"),
      ),
      el("div", { class: "hk-code", title: code }, preview),
    );
  };

  const root = el(
    "div",
    { class: "hks col" },
    el(
      "header",
      { class: "hdr" },
      el("span", { class: "count" }, txt(() => `${rows().length} modifiers`)),
      el("button", { class: "b", onClick: newModifier }, "＋ new modifier"),
    ),
    el(
      "main",
      { class: "tree" },
      show(() => err() !== "", () => el("div", { class: "err" }, txt(err))),
      show(() => open(), () => editor()),
      show(
        () => rows().length > 0,
        () =>
          list(
            () => rows(),
            (m) => [m.id, m.enabled, m.updated_at, m.domain, m.selector, m.text, m.code].join("\u0002"),
            (m) => modifierRow(m),
          ),
      ),
    ),
  );

  return {
    el: root,
    full: true,
    destroy() {
      if (pullAt) {
        clearTimeout(pullAt);
        pullAt = 0;
      }
    },
  };
}
