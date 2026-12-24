// The bar's skin and mount helpers. The widgets themselves (Mark/Pin/RankFuse/Capsule/Plus/
// TagPicker/openPicker) live once in crates/skiff-panel/ui/src/widgets.ts and are injected as
// window.SkiffWidgets (dist/skiff-widgets.js) before this script; the console binds the same
// TypeScript source.
//
// No templates and no JSX: `solid-js/html` parses its template with `innerHTML`, and a real page
// broke it (measured: `Cannot read properties of null (reading 'firstChild')` inside the parser on
// the first mount). The shared widgets build nodes with `createElement`/`createElementNS` and let
// Solid's signals drive only the parts that change.
(() => {
  if (window.SkiffUI) return;
  const { createSignal, createEffect, render } = window.__skiff_solid;
  if (!createSignal) throw new Error("SkiffUI: solid.js must load first");
  const W = window.SkiffWidgets;
  if (!W) throw new Error("SkiffUI: skiff-widgets.js must load first");
  const { Mark, Pin, RankFuse, Capsule, Plus, TagPicker, openPicker: sharedOpenPicker, rankMark, plusSvg, commentGlyph } = W;

  const el = (tag, props, ...kids) => {
    const n = document.createElement(tag);
    for (const k in props || {}) {
      const v = props[k];
      if (v == null) continue;
      if (k === "style") n.style.cssText = v;
      else if (k.startsWith("on")) n.addEventListener(k.slice(2).toLowerCase(), v);
      else n.setAttribute(k, v);
    }
    for (const kid of kids.flat()) {
      if (kid == null) continue;
      n.appendChild(kid.nodeType ? kid : document.createTextNode(String(kid)));
    }
    return n;
  };
  const clear = (node) => { while (node.firstChild) node.removeChild(node.firstChild); };

  // ---- the bar's left cluster: one Solid app, mounted into a hole the bar leaves for it ------------
  // The bar knows how to talk to the daemon; this file knows how a mark, a rating and a capsule look.
  // `state()` returns `{ read, pinned, importance, urgency, aversion, tags, tagIds }`, or null on an untracked page.
  // ---- the tag pill --------------------------------------------------------------------------------
  // The console's row holds its tags in one pill: `.tags` is an 18px frame with 1px of padding, the
  // capsules inside wear no border of their own (a box in a box at this size reads as two tags), and
  // the `＋` is a round 14px button with its own hairline — so an empty strip still shows one ring,
  // and a filled one shows two around the mark.
  const TagPill = (props) => {
    const s = () => props.state() || {};
    const scope = el("span", { class: "skiff-ui", style: "display:contents" });
    const pill = el("span", { class: "tags-pill" });
    const list = el("span", { class: "tags-list" });
    const add = el("button", { class: "b-add", "data-hint": props.title || "add a tag" }, plusSvg());
    add.addEventListener("click", (e) => { e.preventDefault(); e.stopPropagation(); props.onAdd(add); });
    add.addEventListener("mouseenter", () => {
      if (props.onAddEnter) props.onAddEnter(add);
    });
    add.addEventListener("mouseleave", () => {
      if (props.onAddLeave) props.onAddLeave();
    });
    pill.append(list, add);
    createEffect(() => {
      const st = props.state();
      pill.style.display = st ? "inline-flex" : "none";
      scope.style.display = st ? "contents" : "none";
      clear(list);
      if (!st) return;
      const ids = st.tagIds || [];
      const leafOnly = st.leafOnly !== false;
      (st.tags || []).forEach((path, i) => list.appendChild(Capsule({
        path, leafOnly, hint: true,
        onRemove: ids[i] != null ? () => props.onTags(ids.filter((_, k) => k !== i)) : null,
      })));
    });
    scope.appendChild(pill);
    return scope;
  };

  const uiT = (en, zh) => (window.__skiff_ui_lang === "zh" ? zh : en);

  // The reader page's bookmark control: directly after the pin, only on a `skiff://reader/` page.
  // The reader owns the chapter calculation and the daemon write; the bar only asks it.
  const BookmarkBtn = (props) => {
    const label = uiT("bookmark current chapter", "书签当前章节");
    const btn = el("button", { class: "rd bookmark", "data-hint": label, "aria-label": label });
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("width", "13");
    svg.setAttribute("height", "13");
    svg.setAttribute("viewBox", "0 0 13 13");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.1");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    const p = document.createElementNS("http://www.w3.org/2000/svg", "path");
    p.setAttribute("d", "M3.5 2.2h6v8.6L6.5 8.4 3.5 10.8z");
    svg.appendChild(p);
    btn.appendChild(svg);
    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (props.onBookmark) props.onBookmark();
    });
    return btn;
  };

  const CommentBtn = (props) => {
    const label = uiT("comment on page", "评论页面");
    const btn = el("button", { class: "rd comment", "data-hint": label, "aria-label": label }, commentGlyph(false));
    btn.addEventListener("click", (e) => { e.preventDefault(); e.stopPropagation(); if (props.onOpen) props.onOpen(btn); });
    btn.addEventListener("mouseenter", () => { if (props.onEnter) props.onEnter(btn); });
    btn.addEventListener("mouseleave", () => { if (props.onLeave) props.onLeave(); });
    createEffect(() => {
      const has = !!(props.comment && props.comment());
      btn.className = "rd comment" + (has ? " has" : "");
      clear(btn);
      btn.appendChild(commentGlyph(has));
    });
    return btn;
  };

  const Controls = (props) => {
    const s = () => props.state() || {};
    const root = el("span", { class: "skiff-ui", style: "display:contents" });
    root.append(
      Mark({ read: () => s().read, onToggle: () => props.onToggleRead() }),
      Pin({ pinned: () => s().pinned, onToggle: () => props.onTogglePin() }),
    );
    if (location.host === 'reader') {
      root.append(BookmarkBtn({ onBookmark: () => props.onBookmark && props.onBookmark() }));
    }
    root.append(
      RankFuse({
        kind: "imp", label: "importance", axisClass: "imp",
        tint: "oklch(0.78 0.14 75)", place: "up", hint: true,
        value: () => s().importance || 0,
        onSet: (v) => props.onRank("importance", v),
      }),
      RankFuse({
        kind: "urg", label: "urgency", axisClass: "urg",
        tint: "oklch(0.63 0.19 28.7)", place: "up", hint: true,
        value: () => s().urgency || 0,
        onSet: (v) => props.onRank("urgency", v),
      }),
      RankFuse({
        kind: "avr", label: "aversion", axisClass: "avr",
        tint: "oklch(0.70 0.15 305)", place: "up", hint: true,
        value: () => s().aversion || 0,
        onSet: (v) => props.onRank("aversion", v),
      }),
      CommentBtn({
        comment: () => s().comment,
        onOpen: (a) => props.onComment && props.onComment(a),
        onEnter: (a) => props.onCommentEnter && props.onCommentEnter(a),
        onLeave: () => props.onCommentLeave && props.onCommentLeave(),
      }),
    );
    createEffect(() => {
      root.style.display = props.state() ? "contents" : "none";
    });
    return root;
  };

  const openPicker = (anchor, opts) => {
    style();
    return sharedOpenPicker(anchor, opts);
  };

  // ---- the stylesheet: the console's grammar, scoped so a page cannot inherit it -------------------
  // Shared widget geometry comes from crates/skiff-panel/ui/styles.css; only the colours differ,
  // because the console is paper and this is a translucent strip over someone else's page.
  let styled = false;
  const style = () => {
    if (styled) return;
    styled = true;
    const css = `
.skiff-ui { display: contents; }
/* The roles, named as the console names them, painted with the strip's palette. Geometry is copied
   from crates/skiff-panel/ui/styles.css; only the colours differ, because the console is paper and this
   is a translucent strip over someone else's page. */
.skiff-ui { display: contents;
  color: var(--skiff-bar-fg, oklch(0.9 0 0));
  --m-line: color-mix(in oklab, currentColor 26%, transparent);
  --m-chip: color-mix(in oklab, currentColor 13%, transparent);
  --m-muted: color-mix(in oklab, currentColor 58%, transparent);
  --m-bg: var(--skiff-cmd-bg, oklch(0.22 0.01 60));
  --m-sel: oklch(0.72 0.11 215.8);
  --m-on: oklch(0.78 0.14 75);
  --m-red: oklch(0.65 0.19 28);
  --m-green: oklch(0.75 0.13 140); }

/* ---- scrollbars: a 4px thumb on a transparent track, the line style the page gutter uses ---- */
.skiff-ui * { scrollbar-width: thin; scrollbar-color: var(--m-muted) transparent; }
.skiff-ui *::-webkit-scrollbar { width: 4px; height: 4px; background: transparent; }
.skiff-ui *::-webkit-scrollbar-track { background: transparent; border: none; }
.skiff-ui *::-webkit-scrollbar-thumb { background: var(--m-muted); border: none; border-radius: 0; }
.skiff-ui *::-webkit-scrollbar-corner { background: transparent; }

/* ---- the tag pill: '.tags' in styles.css, 18px there, 16 here (the strip's own row) -------------- */
.skiff-ui .tags-pill { display: inline-flex; align-items: center; gap: 1px; flex: 0 1 auto;
  min-width: 0; height: 16px; box-sizing: border-box; padding: 1px;
  border: 1px solid var(--m-line); border-radius: 8px; }
.skiff-ui .tags-list { display: inline-flex; align-items: center; gap: 1px; min-width: 0;
  overflow-x: auto; overflow-y: hidden; scrollbar-width: none; }
.skiff-ui .tags-list::-webkit-scrollbar { display: none; }

/* ---- capsule: '.tags .capsule' — no frame of its own, the pill is the frame ----------------------- */
.skiff-ui .capsule { position: relative; display: inline-flex; align-items: stretch; flex: 0 0 auto;
  height: 13px; font-size: 10.5px; line-height: 1; color: inherit;
  background: var(--m-chip); border: none; border-radius: 6px; overflow: hidden; }
.skiff-ui .capsule > .seg { display: flex; align-items: center; height: auto; padding: 0 7px; white-space: nowrap; }
.skiff-ui .capsule > .seg + .seg { border-left: 1px solid var(--m-line); }
.skiff-ui .capsule > .seg.leaf { background: oklch(0.72 0.11 215.8 / 0.18); }
/* the ✕ floats over the left edge (laid out it would leave the hole its hiding saves) */
.skiff-ui .capsule > .cp-x { position: absolute; left: 1px; top: 50%; transform: translateY(-50%);
  width: 12px; height: 12px; display: flex; align-items: center; justify-content: center;
  background: var(--m-chip); border-radius: 50%; border: none; padding: 0;
  color: var(--m-red); font-size: 9px; line-height: 1; cursor: pointer; opacity: 0; }
.skiff-ui .capsule:hover > .cp-x, .skiff-ui .capsule:focus-within > .cp-x { opacity: 1; }

/* the circled ＋ wears the capsule's edge: empty, the pill shows two frames, which is the truth */
.skiff-ui .b-add { width: 13px; height: 13px; flex: 0 0 auto; padding: 0; margin: 0;
  display: inline-flex; align-items: center; justify-content: center; cursor: pointer;
  color: var(--m-green); background: var(--m-chip); border-radius: 50%;
  border: 1px solid var(--m-line); }
.skiff-ui .b-add:hover { border-color: var(--m-sel); }
.skiff-ui .b-add svg { width: 8px; height: 8px; display: block; }

/* ---- the mark: '.thr' is a framed readout, the number sits inside the glyph ----------------------- */
.skiff-ui .fuse { display: inline-flex; position: relative; }
/* The hidden hold keeps its box and its hit area; the card's head sits on top of it. */
.skiff-ui .fuse > span.hidden { opacity: 0; }
/* The rank readout has no frame of its own: the frame belongs to the popup card, which draws one
   overall ring around the head and the ladder when it opens (console row rank vs the popup card). */
.skiff-ui .thr { display: inline-flex; align-items: center; gap: 1px; flex: 0 0 auto;
  height: 16px; box-sizing: border-box; padding: 0 1.5px; cursor: pointer;
  color: var(--m-muted); background: none; border: 0; border-radius: 5px; }
.skiff-ui .thr:hover { color: inherit; }
.skiff-ui .thr.on { color: var(--tint); background: none; }
.skiff-ui .thr svg { width: 13px; height: 13px; display: block; }
.skiff-ui .thr b { font-weight: 600; }
.skiff-ui .g { position: relative; display: inline-flex; align-items: center; color: inherit; }
.skiff-ui .g svg { width: 13px; height: 13px; display: block; }
/* The number is the surface showing through the mark; the halo is the mark's own colour, so a thin
   flame and a solid star both carry a readable digit. */
.skiff-ui .mark-n { position: absolute; inset: 0; display: flex; align-items: center; justify-content: center;
  font-size: 8px; font-weight: 700; line-height: 1; color: var(--m-bg);
  text-shadow: 0 0 1px var(--tint), 0 0 2px var(--tint); pointer-events: none; }

/* ---- the card: '.fuse-card' — head on top, the ladder under it, its bottom edge on the chip -------- */
.skiff-ui .fuse-card { display: flex; flex-direction: column; align-items: flex-start;
  background: var(--skiff-bar-bg, oklch(0 0 0 / 0.1)); border-radius: 6px; padding: 0 0 3px; color: inherit;
  backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  -webkit-backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  box-shadow: 0 0 0 1px var(--m-line), 0 6px 16px oklch(0 0 0 / 0.28); }
/* the chip in the card is the same box as the chip in the line; only the edge belongs to the card,
   and the pointer resting on it must not light a ring inside it */
.skiff-ui .fuse-card > .thr { border-radius: 6px 6px 0 0; }
.skiff-ui .fuse-card > .thr:hover { color: var(--m-muted); }
.skiff-ui .fuse-card > .thr.on { color: var(--tint); background: transparent; }
/* In the bottom bar the ladder grows upward while the head still lands on the chip: reverse the
   card so the head is its bottom row, and give the bottom corners the chip's rounding. The
   options are a vertical column above the head; no gap separates the head from the first pick. */
.skiff-ui .fuse-card.up { flex-direction: column-reverse; padding: 3px 0 0; }
.skiff-ui .fuse-card.up > .thr { border-radius: 0 0 6px 6px; }
.skiff-ui .fuse-card.up > .fuse-list { flex-direction: column-reverse; padding: 0 1.5px; margin-bottom: -1.5px; }
.skiff-ui .fuse-list { align-self: stretch; display: flex; flex-direction: column; align-items: flex-start;
  padding: 0 1.5px; }
/* no padding and no gap: the marks touch, so the lit run reads as one bar of ink */
.skiff-ui .fuse-pick { position: relative; background: none; border: none; padding: 0; cursor: pointer;
  color: var(--m-muted); display: flex; justify-content: center; }
.skiff-ui .fuse-pick svg { width: 13px; height: 13px; display: block; }
.skiff-ui .fuse-pick.lit { color: var(--tint); }

/* ---- read mark: '.rd' — the dot nobody has finished, then a faint check, then the pinned pushpin ---- */
.skiff-ui .rd { flex: 0 0 auto; display: inline-flex; align-items: center; justify-content: center;
  width: 13px; height: 13px; padding: 0; margin: 0; background: none; border: none;
  cursor: pointer; color: var(--m-sel); }
.skiff-ui .rd.done { color: var(--m-line); }
.skiff-ui .rd.pin { color: var(--m-on); }
.skiff-ui .rd.comment { color: var(--m-muted); }
.skiff-ui .rd.comment.has { color: var(--m-on); }
.skiff-ui .rd:hover { color: inherit; }

.skiff-ui .lcols { display: flex; align-items: flex-start; }
.skiff-ui .lcol { display: flex; flex-direction: column; gap: 1px; min-width: 88px;
  max-height: 46vh; overflow: auto; padding: 4px;
  background: var(--skiff-bar-bg, oklch(0 0 0 / 0.1)); border-radius: 8px;
  backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  -webkit-backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  box-shadow: 0 0 0 1px color-mix(in oklab, currentColor 30%, transparent), 0 8px 24px oklch(0 0 0 / 0.3); }
.skiff-ui .frow { display: flex; align-items: stretch; }
.skiff-ui .fitem { flex: 1 1 auto; text-align: left; background: none; border: 0; color: inherit;
  font: inherit; font-size: 11px; padding: 3px 6px; border-radius: 4px; cursor: pointer;
  white-space: nowrap; }
.skiff-ui .frow:hover > .fitem, .skiff-ui .fitem:hover {
  background: color-mix(in oklab, currentColor 14%, transparent); }
.skiff-ui .frow:hover > .fgo { color: inherit; opacity: 1; }
.skiff-ui .fitem.on { background: oklch(0.725 0.143 77.7); color: oklch(0.344 0.007 48.5); font-weight: 600; }
.skiff-ui .fgo { flex: 0 0 auto; align-self: center; width: 14px; text-align: center;
  color: inherit; opacity: 0.6; font-size: 11px; line-height: 1; cursor: default; }
.skiff-ui .mempty { opacity: 0.6; font-size: 11px; padding: 4px 6px; }
.skiff-ui .plus-b { background: none; border: 0; padding: 0 1px; margin: 0; cursor: pointer;
  color: inherit; opacity: 0.45; display: inline-flex; align-items: center; }
.skiff-ui .plus-b:hover { opacity: 1; }
.skiff-ui .plus-b svg { width: 10px; height: 10px; display: block; }

/* ---- comment card: read-only hover view and inline editor built by statusbar.js --------------- */
.skiff-ui.comment-card { position: fixed; z-index: 2147483647; box-sizing: border-box;
  max-width: min(360px, calc(100vw - 16px)); padding: 8px 10px; border-radius: 8px;
  color: var(--skiff-bar-fg, oklch(0.9 0 0));
  background: var(--skiff-bar-bg, oklch(0 0 0 / 0.1));
  backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  -webkit-backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  box-shadow: 0 0 0 1px var(--m-line), 0 8px 24px oklch(0 0 0 / 0.3);
  font: var(--skiff-font, 12px monospace); pointer-events: auto; }
.skiff-ui.comment-card .comment-text { white-space: pre-wrap; overflow-wrap: anywhere;
  max-height: 220px; overflow: auto; line-height: 1.45; user-select: text; cursor: pointer; }
.skiff-ui.comment-card .comment-empty { color: var(--m-muted); cursor: pointer; }
.skiff-ui.comment-card .comment-foot { margin-top: 4px; color: var(--m-muted); font-size: 10px; }
.skiff-ui.comment-card textarea { display: block; width: 300px; max-width: calc(100vw - 36px);
  height: 96px; box-sizing: border-box; resize: vertical; padding: 5px 6px;
  border: 1px solid var(--m-line); border-radius: 5px; outline: none;
  color: inherit; background: var(--m-chip); font: inherit; }
.skiff-ui.comment-card textarea:focus { border-color: var(--m-sel); }
.skiff-ui.comment-card .comment-actions { display: flex; gap: 6px; justify-content: flex-end; margin-top: 6px; }
.skiff-ui.comment-card .comment-actions button { padding: 2px 9px; border-radius: 5px; cursor: pointer;
  border: 1px solid var(--m-line); color: inherit; background: var(--m-chip); font: inherit; font-size: 11px; }
.skiff-ui.comment-card .comment-actions button.save { border-color: var(--m-sel); color: var(--m-sel); }
`;
    if (typeof window.__skiff_style === 'function') {
      window.__skiff_style('skiff-ui-style', css);
      return;
    }
    const node = document.createElement("style");
    node.id = "skiff-ui-style";
    node.textContent = css;
    (document.head || document.documentElement).appendChild(node);
  };

  // mount a Solid app into a plain element; returns the setter for its one input
  const mount = (target, props, app) => {
    style();
    const [state, setState] = createSignal(props.state ? props.state() : null);
    render(() => app({ ...props, state }), target);
    return { set: (v) => setState(v) };
  };

  window.SkiffUI = { Mark, Pin, RankFuse, Capsule, Plus, Controls, TagPill, TagPicker, openPicker, mount, style, rankMark };
})();
