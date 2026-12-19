// The events surface: the daemon's append-only log (ns 8) as a live tail.
// Read-only: `/events {tail}` answers the newest rows, so a re-pull overwrites
// the list. Refresh rides the same resync as the tree, debounced per burst.

import type { Scope } from "./api.js";
import type { View } from "./view.js";
import { createSignal, el, list, show, timeAgo, txt } from "./dom.js";

/// The view key the panel switches on.
export const VIEW = "event";

/// The tail window (the daemon caps at 500).
const TAIL = 200;

interface EventRow {
  id: number;
  kind: string;
  args?: any;
  at?: number;
}

/// One-line summary of an event's args: the lifecycle kinds all carry `url`,
/// so that leads and the rest follows in a fixed order; anything else falls
/// back to compact JSON. Style truncates the line and `title` carries the whole.
function argSummary(args: any): string {
  if (args && typeof args === "object" && !Array.isArray(args)) {
    const map = args as Record<string, any>;
    const parts: string[] = [];
    for (const key of ["url", "ctx", "page_id", "tag_ids"]) {
      if (Object.prototype.hasOwnProperty.call(map, key)) {
        const v = compact(map[key]);
        parts.push(`${key}=${v}`);
      }
    }
    if (parts.length) return parts.join("  ");
  }
  return compact(args);
}

function compact(value: any): string {
  const s = JSON.stringify(value);
  return s === undefined ? "null" : s;
}

export function mount(scope: Scope): View {
  const [rows, setRows] = createSignal<EventRow[]>([]);
  const [head, setHead] = createSignal(0);
  const [sel, setSel] = createSignal<string[]>([]);
  const [err, setErr] = createSignal("");

  let timer: ReturnType<typeof setTimeout> | null = null;
  let destroyed = false;

  const load = async () => {
    try {
      const r = await scope.request("/events", { tail: TAIL });
      if (destroyed) return;
      setRows(Array.isArray(r?.events) ? r.events : []);
      setHead(Number(r?.head) || 0);
      setErr("");
    } catch (e: any) {
      if (destroyed) return;
      setErr(String(e?.message || e));
    }
  };

  const pull = () => {
    if (destroyed) return;
    if (timer !== null) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      void load();
    }, 150);
  };

  // kinds in first-seen order: the chips must not reshuffle between re-pulls
  // (the tail is ascending, so the order is stable)
  const kinds = () => {
    const out: string[] = [];
    for (const e of rows()) {
      if (!out.includes(e.kind)) out.push(e.kind);
    }
    return out;
  };

  // newest first — a log reads top-down
  const shown = () => {
    const s = sel();
    return [...rows()]
      .reverse()
      .filter((e) => s.length === 0 || s.includes(e.kind));
  };

  const toggle = (kind: string) => {
    setSel((prev: string[]) => {
      const i = prev.indexOf(kind);
      if (i >= 0) return [...prev.slice(0, i), ...prev.slice(i + 1)];
      return [...prev, kind];
    });
  };

  const count = el(
    "span",
    { class: "count" },
    txt(() => `${shown().length} of ${rows().length} events · head #${head()}`),
  );

  const filts = el(
    "div",
    { class: "filts" },
    list(
      kinds,
      (k) => k,
      (k) =>
        el(
          "button",
          {
            class: () => (sel().includes(k) ? "chip on" : "chip"),
            onclick: () => toggle(k),
          },
          k,
        ),
    ),
  );

  const errLine = show(
    () => !!err(),
    () => el("div", { class: "err" }, txt(() => err())),
  );

  const body = list(
    shown,
    (e) => String(e.id),
    (e) => {
      const full = argSummary(e.args);
      return el(
        "div",
        { class: "ev" },
        el("span", { class: "ev-id" }, `#${e.id}`),
        el("span", { class: "ev-kind" }, e.kind),
        el("span", { class: "ev-args", title: full }, full),
        el("span", { class: "meta" }, timeAgo(Number(e.at) || 0)),
      );
    },
  );

  const root = el(
    "div",
    { class: "evs col" },
    el("header", { class: "hdr" }, count, filts),
    el("main", { class: "tree" }, errLine, body),
  );

  scope.onResync(pull);
  pull();

  return {
    el: root,
    full: true,
    destroy() {
      destroyed = true;
      if (timer !== null) {
        clearTimeout(timer);
        timer = null;
      }
    },
  };
}
