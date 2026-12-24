// The hooks view — external-extension declarations (ns 18, moved out of config.kdl).
// A hook is an induction guest (`cmd`) or a loopback HTTP endpoint (`url` + `on`)
// attached to the event log; the console is the management face:
// `/hook_list` / `/hook_set` / `/hook_delete`.
//
// The rule fields (`domain`, `selector`, `text`) use the same condition shape as a
// modifier; the daemon evaluates the domain half when delivering events (no URL =
// fail open), while the content half is meant for the page-side consumer.

import type { Scope } from "./api.js";
import type { View } from "./view.js";
import { el, show, list, txt, createSignal, createEffect, timeAgo } from "./dom.js";

interface HookRow {
  id: number;
  name: string;
  cmd: string;
  url: string;
  on: string;
  idle_ttl: number;
  resident: number;
  enabled: number;
  domain: string;
  selector: string;
  text: string;
  updated_at: number;
}

interface Draft {
  name: string;
  fresh: boolean;
  cmd: string;
  url: string;
  on: string;
  idle_ttl: string;
  resident: boolean;
  domain: string;
  selector: string;
  text: string;
}

function ruleSummary(h: HookRow): string {
  const parts: string[] = [];
  parts.push((h.domain || "*").trim() || "*");
  if (h.selector) parts.push(`sel ${h.selector}`);
  if (h.text) parts.push(`txt ${h.text}`);
  return parts.join(" · ");
}

export function mount(scope: Scope): View {
  const [rows, setRows]: [() => HookRow[], (v?: any) => any] = createSignal([]);
  const [err, setErr] = createSignal("");
  const [open, setOpen] = createSignal(false);
  const [seq, setSeq] = createSignal(0);
  let draft: Draft = {
    name: "",
    fresh: false,
    cmd: "",
    url: "",
    on: "",
    idle_ttl: "60",
    resident: false,
    domain: "",
    selector: "",
    text: "",
  };

  let pullAt = 0;
  const pull = () => {
    if (pullAt) clearTimeout(pullAt);
    pullAt = setTimeout(() => {
      pullAt = 0;
      scope.request("/hook_list", {}).then(
        (r: any) => {
          setRows(Array.isArray(r?.hooks) ? r.hooks : []);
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

  const toggle = (h: HookRow) => {
    post("/hook_set", { name: h.name, enabled: h.enabled === 1 ? 0 : 1 });
  };
  const remove = (h: HookRow) => {
    if (window.confirm(`delete hook ${JSON.stringify(h.name)}?`)) {
      post("/hook_delete", { name: h.name });
    }
  };
  const edit = (h: HookRow) => {
    draft = {
      name: h.name,
      fresh: false,
      cmd: h.cmd || "",
      url: h.url || "",
      on: h.on || "",
      idle_ttl: String(h.idle_ttl ?? 60),
      resident: h.resident === 1,
      domain: h.domain || "",
      selector: h.selector || "",
      text: h.text || "",
    };
    setOpen(true);
  };
  const newHook = () => {
    draft = {
      name: "",
      fresh: true,
      cmd: "",
      url: "",
      on: "",
      idle_ttl: "60",
      resident: false,
      domain: "",
      selector: "",
      text: "",
    };
    setOpen(true);
  };
  const save = () => {
    const d = { ...draft };
    const name = d.name.trim();
    if (!name) {
      setErr("a hook needs a name");
      return;
    }
    if (!d.cmd.trim() === !d.url.trim()) {
      setErr("a hook needs exactly one of cmd (stdio guest) or url (http endpoint)");
      return;
    }
    const ttl = Number(d.idle_ttl);
    if (!Number.isFinite(ttl) || ttl < 0) {
      setErr("idle_ttl must be a non-negative integer");
      return;
    }
    post("/hook_set", {
      name,
      cmd: d.cmd,
      url: d.url,
      on: d.on,
      idle_ttl: Math.floor(ttl),
      resident: d.resident,
      domain: d.domain,
      selector: d.selector,
      text: d.text,
    });
    setOpen(false);
  };

  const input = (placeholder: string, value: string, set: (v: string) => void, type = "text") =>
    el("input", {
      class: "hk-in",
      type,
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
        "cmd: stdio induction guest path (or leave empty for an http endpoint)",
        d.cmd,
        (v) => { draft.cmd = v; },
      )),
      el("div", { class: "hk-f" }, input(
        "url: loopback http://127.0.0.1:port/path endpoint",
        d.url,
        (v) => { draft.url = v; },
      )),
      el("div", { class: "hk-f" }, input(
        "on: comma-separated event kinds (required for an http endpoint)",
        d.on,
        (v) => { draft.on = v; },
      )),
      el("div", { class: "hk-f" }, input(
        "idle_ttl: seconds before a quiet guest is reaped; 0 = never reap",
        d.idle_ttl,
        (v) => { draft.idle_ttl = v; },
        "number",
      )),
      el(
        "div",
        { class: "hk-f" },
        el(
          "label",
          { class: "hk-chk" },
          el("input", {
            type: "checkbox",
            checked: d.resident,
            onChange: (ev: Event) => {
              draft.resident = (ev.target as HTMLInputElement).checked;
            },
          }),
          " resident (start at boot / never reap)",
        ),
      ),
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
        el("button", { class: "b", onClick: save }, "save"),
        el("button", { class: "b", onClick: () => setOpen(false) }, "cancel"),
      ),
    );
  };

  const hookRow = (h: HookRow): Node => {
    const on = h.enabled === 1;
    const carrier = h.url ? `http ${h.url}` : `stdio ${h.cmd}`;
    const mode = h.url ? `on ${h.on}` : (h.resident ? "resident" : `idle ${h.idle_ttl}s`);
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
            title: "enabled: declared to the extension host",
            onClick: () => toggle(h),
          },
          on ? "on" : "off",
        ),
        el("span", { class: "hk-name" }, h.name),
        el("span", { class: "hk-match", title: carrier }, carrier),
        el("span", { class: "meta" }, mode),
        el("span", { class: "hk-match", title: ruleSummary(h) }, ruleSummary(h)),
        el("span", { class: "meta" }, timeAgo(h.updated_at || 0)),
        el("span", { class: "spacer" }),
        el("button", { class: "b", onClick: () => edit(h) }, "edit"),
        el("button", { class: "act del", title: "Delete", onClick: () => remove(h) }, "🗑"),
      ),
    );
  };

  const root = el(
    "div",
    { class: "hks col" },
    el(
      "header",
      { class: "hdr" },
      el("span", { class: "count" }, txt(() => `${rows().length} hooks`)),
      el("button", { class: "b", onClick: newHook }, "＋ new hook"),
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
            (h) => [h.id, h.enabled, h.updated_at, h.cmd, h.url, h.on, h.resident, h.idle_ttl].join("\u0002"),
            (h) => hookRow(h),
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
