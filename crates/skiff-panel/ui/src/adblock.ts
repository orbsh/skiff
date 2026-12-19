// The adblock view — ns 10's filter list, governed through the same three verbs the
// CLI uses (`/adblock_set`, `/adblock_list`, `/adblock_delete`).
//
// What the list is and is not: the extension's curated static ruleset lives in the
// package and never appears here (it cannot change at runtime). This is the managed
// half — the filters a person adds — served to the extension's worker by `GET /adblock`
// on its five-minute poll, so a change here lands within that window and never needs a
// reload of the browser.
//
// Refresh is the view's own, like the hooks view: an ad-rule write moves nothing in the
// page tree, so each mutation bumps a local generation counter that re-reads the list —
// the shared resync only re-reads the tree and the page list.

import type { Scope } from "./api.js";
import type { View } from "./view.js";
import { el, show, list, txt, createSignal, createEffect, timeAgo } from "./dom.js";

interface AdRuleRow {
  id: number;
  filter: string;
  note: string;
  enabled: number;
  updated_at: number;
}

export function mount(scope: Scope): View {
  const [rows, setRows]: [() => AdRuleRow[], (v?: any) => any] = createSignal([]);
  const [err, setErr] = createSignal("");
  const [seq, setSeq] = createSignal(0);
  // the add form is two uncontrolled inputs: a signal here would write the value back
  // on every keystroke and move the caret (the hooks editor's lesson, same reason)
  const draft = { filter: "", note: "" };

  // One pull per burst, not one per hint: the slot is this view's own, so a hint
  // arriving 150ms after the last one moves the pull instead of stacking a second
  // round trip behind it.
  let pullAt = 0;
  const pull = () => {
    if (pullAt) clearTimeout(pullAt);
    pullAt = setTimeout(() => {
      pullAt = 0;
      scope.request("/adblock_list", {}).then(
        (r: any) => {
          setRows(Array.isArray(r?.rules) ? r.rules : []);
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

  const toggle = (r: AdRuleRow) => {
    post("/adblock_set", {
      filter: r.filter,
      note: r.note,
      enabled: r.enabled === 1 ? 0 : 1,
    });
  };

  const remove = (r: AdRuleRow) => {
    if (window.confirm(`delete filter ${JSON.stringify(r.filter)}?`)) {
      post("/adblock_delete", { filter: r.filter });
    }
  };

  const add = () => {
    const f = draft.filter.trim();
    if (!f) {
      setErr("a filter is required (e.g. ||ads.example^)");
      return;
    }
    const n = draft.note.trim();
    post("/adblock_set", { filter: f, note: n });
  };

  const ruleRow = (r: AdRuleRow): Node => {
    const on = r.enabled === 1;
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
            title: "enabled: handed to the extension on its next poll",
            onClick: () => toggle(r),
          },
          on ? "on" : "off",
        ),
        el("span", { class: "hk-name" }, r.filter),
        el("span", { class: "hk-match" }, r.note),
        el("span", { class: "meta" }, timeAgo(r.updated_at || 0)),
        el("span", { class: "spacer" }),
        el("button", { class: "act del", title: "Delete", onClick: () => remove(r) }, "🗑"),
      ),
    );
  };

  const root = el(
    "div",
    { class: "hk-wrap col" },
    el(
      "header",
      { class: "hdr" },
      el(
        "div",
        { class: "hk-edit" },
        el(
          "div",
          { class: "hk-f" },
          el("input", {
            class: "hk-in",
            type: "text",
            placeholder: "filter — a DNR urlFilter: ||ads.example^  /banner\\d+/  ||host^$image",
            onInput: (ev: Event) => {
              draft.filter = (ev.target as HTMLInputElement).value;
            },
          }),
        ),
        el(
          "div",
          { class: "hk-f" },
          el("input", {
            class: "hk-in",
            type: "text",
            placeholder: "note (why this one is here)",
            onInput: (ev: Event) => {
              draft.note = (ev.target as HTMLInputElement).value;
            },
          }),
        ),
        el(
          "div",
          { class: "hk-f" },
          el("button", { class: "b", onClick: add }, "add"),
          el(
            "span",
            { class: "meta" },
            "served at GET /adblock; the extension polls every 5 minutes",
          ),
        ),
      ),
    ),
    el(
      "main",
      { class: "tree" },
      show(
        () => err() !== "",
        () => el("div", { class: "err" }, txt(err)),
      ),
      // an error already explains an empty list; saying "none" beside "unknown endpoint"
      // reads like two different failures
      show(
        () => rows().length === 0 && err() === "",
        () =>
          el(
            "div",
            { class: "meta" },
            "no managed filters — the extension's built-in ruleset still applies",
          ),
      ),
      show(
        () => rows().length > 0,
        () =>
          list(
            () => rows(),
            (r) => [r.id, r.enabled, r.updated_at, r.filter, r.note].join("\u0002"),
            (r) => ruleRow(r),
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
