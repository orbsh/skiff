(() => {
  // crates/skiff-panel/ui/src/dom.ts
  var S = window.__skiff_solid;
  var createSignal = S.createSignal;
  var createEffect = S.createEffect;
  var createMemo = S.createMemo;
  var createRoot = S.createRoot;
  var onCleanup = S.onCleanup;
  var batch = S.batch;
  var render = S.render;
  var Show = S.Show;
  var For = S.For;
  function txt(value) {
    const node = document.createTextNode("");
    if (typeof value === "function") {
      createEffect(() => {
        node.data = String(value() ?? "");
      });
    } else {
      node.data = String(value ?? "");
    }
    return node;
  }
  function append(parent, child) {
    if (child == null || child === false) return;
    if (Array.isArray(child)) {
      for (const c of child) append(parent, c);
      return;
    }
    if (typeof child === "function") {
      parent.appendChild(txt(child));
      return;
    }
    parent.appendChild(child.nodeType ? child : document.createTextNode(String(child)));
  }
  function setProp(node, key, value) {
    if (value == null || value === false) {
      if (key === "value" || key === "checked" || key === "disabled") {
        node[key] = value ?? (key === "value" ? "" : false);
      } else {
        node.removeAttribute(key);
      }
      return;
    }
    if (key === "class" || key === "className") {
      node.setAttribute("class", String(value));
    } else if (key === "style") {
      if (typeof value === "string") node.setAttribute("style", value);
      else {
        for (const [k, v] of Object.entries(value)) {
          if (v == null) continue;
          if (k.startsWith("--")) node.style.setProperty(k, String(v));
          else node.style[k] = String(v);
        }
      }
    } else if (key === "value" || key === "checked" || key === "disabled" || key === "selected") {
      node[key] = value;
    } else if (key === "html") {
      node.innerHTML = String(value);
    } else if (key === "dataset" && typeof value === "object") {
      for (const [k, v] of Object.entries(value)) node.dataset[k] = String(v);
    } else if (key === "text") {
      node.textContent = String(value);
    } else {
      node.setAttribute(key, value === true ? "" : String(value));
    }
  }
  var EVENT_RE = /^on[A-Z]/;
  function bindProps(node, props) {
    if (!props) return;
    for (const [key, value] of Object.entries(props)) {
      if (EVENT_RE.test(key)) {
        const type = key.slice(2).toLowerCase();
        node.addEventListener(type, value);
      } else if (typeof value === "function") {
        createEffect(() => setProp(node, key, value()));
      } else if (key === "style" && value && typeof value === "object") {
        for (const [k, v] of Object.entries(value)) {
          if (typeof v === "function") {
            createEffect(() => {
              const val = v();
              if (k.startsWith("--")) node.style.setProperty(k, String(val ?? ""));
              else node.style[k] = String(val ?? "");
            });
          }
        }
        const statics = {};
        for (const [k, v] of Object.entries(value)) if (typeof v !== "function") statics[k] = v;
        setProp(node, "style", statics);
      } else {
        setProp(node, key, value);
      }
    }
  }
  function el(tag, props, ...children) {
    const node = document.createElement(tag);
    bindProps(node, props);
    for (const c of children) append(node, c);
    return node;
  }
  function svg(tag, attrs, ...children) {
    const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    bindProps(node, attrs);
    for (const c of children) append(node, c);
    return node;
  }
  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  // crates/skiff-panel/ui/src/widgets.ts
  var FLAME_VIEWBOX = "-6.5 -19 288 288";
  var STAR = "M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.12 2.12 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.12 2.12 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.12 2.12 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.12 2.12 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.12 2.12 0 0 0 1.597-1.16z";
  var HEART = "M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5z";
  var FLAME = "M128 239C76 239 39 205 39 158c0-38 23-64 48-91 17-19 27-39 29-56 27 22 42 48 44 76 16-11 27-25 34-43 25 29 42 64 42 106 0 53-40 89-108 89Z";
  var THUMBS_DOWN = "M15 3H6c-.83 0-1.54.5-1.84 1.22l-3.02 7.05c-.09.23-.14.47-.14.73v2c0 1.1.9 2 2 2h6.31l-.95 4.57-.03.32c0 .41.17.79.44 1.06L9.83 23l6.59-6.59c.36-.36.58-.86.58-1.41V5c0-1.1-.9-2-2-2zm4 0v12h4V3h-4z";
  var GLYPH = {
    imp: ["0 0 24 24", STAR],
    rate: ["0 0 24 24", HEART],
    urg: [FLAME_VIEWBOX, FLAME],
    avr: ["0 0 24 24", THUMBS_DOWN]
  };
  function svgOf(viewBox, shapes) {
    const root = svg("svg", { viewBox, "aria-hidden": "true" });
    for (const shape of shapes) {
      const { t, ...attrs } = shape;
      root.appendChild(svg(t, attrs));
    }
    return root;
  }
  function rankMark(kind) {
    const g = GLYPH[kind] || GLYPH.urg;
    return svgOf(g[0], [{ t: "path", d: g[1], fill: "currentColor" }]);
  }
  function plusSvg() {
    return svgOf("0 0 12 12", [{
      t: "path",
      d: "M6 2.6v6.8M2.6 6h6.8",
      fill: "none",
      stroke: "currentColor",
      "stroke-width": "1.3",
      "stroke-linecap": "round"
    }]);
  }
  function hintAttrs(hint, title, text) {
    const out = {};
    if (hint) out["data-hint"] = text;
    if (title != null) out.title = title;
    return out;
  }
  var PUSH_PIN = "M16 9V4h1c.55 0 1-.45 1-1s-.45-1-1-1H7c-.55 0-1 .45-1 1s.45 1 1 1h1v5c0 1.66-1.34 3-3 3v2h5.97v7l1 1 1-1v-7H19v-2c-1.66 0-3-1.34-3-3z";
  function pinGlyph(pinned, size = 13) {
    const root = svg("svg", {
      width: String(size),
      height: String(size),
      viewBox: "0 0 13 13",
      "aria-hidden": "true"
    });
    root.appendChild(svg("path", {
      d: PUSH_PIN,
      transform: `scale(${13 / 24})`,
      fill: pinned ? "currentColor" : "none",
      stroke: "currentColor",
      "stroke-width": pinned ? "0" : "1.6",
      "stroke-linejoin": "round"
    }));
    return root;
  }
  var COMMENT = "M21.99 4c0-1.1-.89-2-1.99-2H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h14l4 4V4z";
  var COMMENT_OUTLINE = "M20 2H4c-1.1 0-2 .9-2 2v18l4-4h14c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm0 14H6l-2 2V4h16v12z";
  function commentGlyph(has = false, size = 13) {
    const root = svg("svg", {
      width: String(size),
      height: String(size),
      viewBox: "0 0 13 13",
      "aria-hidden": "true"
    });
    root.appendChild(svg("path", {
      d: has ? COMMENT : COMMENT_OUTLINE,
      transform: `scale(${13 / 24})`,
      fill: has ? "currentColor" : "none",
      stroke: "currentColor",
      "stroke-width": has ? "0" : "1.4",
      "stroke-linejoin": "round"
    }));
    return root;
  }
  function markGlyph(read) {
    const root = svg("svg", {
      width: "13",
      height: "13",
      viewBox: "0 0 13 13",
      "aria-hidden": "true"
    });
    if (read) {
      root.appendChild(svg("path", {
        d: "M10.9 3.4 5.2 9.1 2.3 6.2",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.5",
        "stroke-linecap": "round",
        "stroke-linejoin": "round"
      }));
    } else {
      root.appendChild(svg("circle", { cx: "6.5", cy: "6.5", r: "2.1", fill: "currentColor" }));
    }
    return root;
  }
  function Mark(props) {
    const btn = el("button", { class: "rd", "data-hint": "unread \u2014 click to mark read" }, markGlyph(false));
    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      props.onToggle();
    });
    createEffect(() => {
      const read = !!props.read();
      btn.className = "rd" + (read ? " done" : "");
      btn.dataset.hint = read ? "read \u2014 click to mark unread" : "unread \u2014 click to mark read";
      clear(btn);
      btn.appendChild(markGlyph(read));
    });
    return btn;
  }
  function Pin(props) {
    const btn = el("button", { class: "rd", "data-hint": "pin this page" }, pinGlyph(false));
    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      props.onToggle();
    });
    createEffect(() => {
      const pinned = !!props.pinned();
      btn.className = "rd" + (pinned ? " pin" : "");
      btn.dataset.hint = pinned ? "pinned \u2014 click to unpin" : "pin this page";
      clear(btn);
      btn.appendChild(pinGlyph(pinned));
    });
    return btn;
  }
  function RankFuse(props) {
    const [open, setOpen] = createSignal(false);
    const [hover, setHover] = createSignal(null);
    const [stash, setStash] = createSignal(null);
    const cur = () => props.value() | 0;
    const shown = () => hover() != null ? hover() + 1 : cur();
    const has = () => shown() > 0;
    const chipBase = () => `${props.chipClass || "thr"}${props.axisClass ? " " + props.axisClass : ""}`;
    const chipTitle = props.quick ? "click to put it away, click again to bring it back" : props.title || props.label;
    const head = () => {
      const g = el("span", { class: "g" }, rankMark(props.kind));
      if (has()) g.appendChild(el("b", { class: "mark-n" }, String(shown())));
      return g;
    };
    const toggle = () => {
      if (!props.quick) return;
      const now = cur();
      if (now > 0) {
        setStash(now);
        props.onSet(null);
      } else if (stash() != null) props.onSet(stash());
      setOpen(false);
    };
    const chip = () => {
      const c = el("span", {
        class: chipBase(),
        ...hintAttrs(props.hint, props.quick ? chipTitle : props.title, chipTitle)
      }, head());
      c.addEventListener("click", (e) => {
        e.stopPropagation();
        toggle();
      });
      return c;
    };
    const chipHold = chip();
    const chipHead = chip();
    const picks = [1, 2, 3, 4, 5].map((n, i) => {
      const b = el("button", {
        class: "fuse-pick",
        ...hintAttrs(props.hint, void 0, `${props.label} ${n}`)
      }, rankMark(props.kind));
      b.addEventListener("mouseenter", () => setHover(i));
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        props.onSet(cur() === n ? null : n);
        setOpen(false);
      });
      return b;
    });
    const list = el("span", { class: "fuse-list" }, picks);
    list.addEventListener("mouseleave", () => setHover(null));
    const up = props.place !== "down";
    const card = el("span", {
      class: "fuse-card" + (props.horizontal ? " row" : "") + (up ? " up" : "")
    }, chipHead, list);
    const host = el("div", { class: "skiff-ui" });
    host.style.cssText = "position:fixed;z-index:2147483647;display:none;width:max-content;--tint:" + (props.tint || "currentColor");
    host.appendChild(card);
    let closeT = 0;
    let anchorAt = { x: 0, y: 0 };
    let watchRaf = 0;
    const cancel = () => {
      if (closeT) {
        clearTimeout(closeT);
        closeT = 0;
      }
    };
    const shut = () => {
      cancel();
      setOpen(false);
      setHover(null);
    };
    const removeHost = () => {
      cancel();
      if (watchRaf) {
        window.cancelAnimationFrame(watchRaf);
        watchRaf = 0;
      }
      host.style.display = "none";
      host.remove();
    };
    try {
      onCleanup(removeHost);
    } catch {
    }
    const scheduleClose = () => {
      cancel();
      closeT = window.setTimeout(shut, 160);
    };
    const place = () => {
      const r = chipHold.getBoundingClientRect();
      const w = host.offsetWidth || 120;
      const h = host.offsetHeight || 24;
      anchorAt = { x: r.left, y: r.top };
      host.style.left = Math.max(2, Math.min(r.left, window.innerWidth - w - 2)) + "px";
      host.style.top = (up ? Math.max(2, r.bottom - h) : r.top) + "px";
    };
    const root = el("span", {
      class: "fuse" + (props.axisClass ? " " + props.axisClass : ""),
      style: "--tint:" + (props.tint || "currentColor")
    }, chipHold);
    root.addEventListener("mousemove", () => {
      cancel();
      if (!open()) setOpen(true);
    }, { passive: true });
    root.addEventListener("mouseleave", scheduleClose);
    host.addEventListener("mouseenter", cancel);
    host.addEventListener("mouseleave", scheduleClose);
    const watch = () => {
      watchRaf = 0;
      if (!open()) return;
      const r = chipHold.getBoundingClientRect();
      if (!root.isConnected || Math.abs(r.left - anchorAt.x) > 1 || Math.abs(r.top - anchorAt.y) > 1) {
        shut();
        host.style.display = "none";
        host.remove();
        return;
      }
      watchRaf = window.requestAnimationFrame(watch);
    };
    createEffect(() => {
      const lit = hover() != null ? hover() + 1 : cur();
      chipHold.className = chipBase() + (cur() > 0 ? " on" : "") + (open() ? " hidden" : "");
      chipHead.className = chipBase() + (has() ? " on" : "");
      card.className = "fuse-card" + (props.horizontal ? " row" : "") + (up ? " up" : "");
      for (let i = 0; i < picks.length; i++) picks[i].className = "fuse-pick" + (i < lit ? " lit" : "");
      if (open()) {
        if (!host.isConnected) document.documentElement.appendChild(host);
        host.style.display = "block";
        place();
        if (!watchRaf) watchRaf = window.requestAnimationFrame(watch);
      } else {
        if (watchRaf) {
          window.cancelAnimationFrame(watchRaf);
          watchRaf = 0;
        }
        host.style.display = "none";
        host.remove();
      }
      clear(chipHold);
      chipHold.appendChild(head());
      clear(chipHead);
      chipHead.appendChild(head());
    });
    return root;
  }
  function Capsule(props) {
    const node = el("span", {
      class: "capsule",
      ...hintAttrs(props.hint, props.title, props.path)
    });
    const all = String(props.path || "").split("::").filter(Boolean);
    const last = all.length - 1;
    const leafOnly = props.leafOnly !== false;
    const segs = leafOnly ? all.slice(Math.max(0, last)) : all;
    segs.forEach((s, i) => node.appendChild(
      el("span", { class: "seg" + (leafOnly || i === last ? " leaf" : "") }, s)
    ));
    if (props.onRemove) {
      const x = el("span", {
        class: "cp-x",
        ...hintAttrs(props.hint, void 0, "remove " + props.path)
      }, "\u2715");
      x.addEventListener("click", (e) => {
        e.preventDefault();
        e.stopPropagation();
        props.onRemove();
      });
      node.appendChild(x);
    }
    return node;
  }
  function Plus(props) {
    const b = el("button", {
      class: "plus-b",
      "data-hint": props.title || "add a tag"
    }, plusSvg());
    b.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      props.onClick(b);
    });
    return b;
  }
  var parentOf = (path) => {
    const i = path.lastIndexOf("::");
    return i < 0 ? "" : path.slice(0, i);
  };
  function pickerRows(roots) {
    const rows = [];
    const walk = (nodes, prefix) => {
      for (const n of nodes || []) {
        const path = prefix ? `${prefix}::${n.name}` : n.name;
        const plain = n.rank == null && n.rank_axis == null;
        if (!prefix) {
          if (plain) rows.push({ id: n.id, name: n.name, path, pick: false });
        } else if (!n.root && plain) {
          rows.push({ id: n.id, name: n.name, path, pick: true });
        }
        if (n.children?.length) walk(n.children, path);
      }
    };
    walk(roots || [], "");
    return rows;
  }
  function TagPicker(props) {
    const [level, setLevel] = createSignal("");
    const [trail, setTrail] = createSignal([]);
    const cols = el("div", { class: "lcols" });
    let chosenSet = new Set(props.chosen ? props.chosen() : []);
    let base = null;
    let trailDom = [];
    let rowsRef = null;
    const rowsNow = () => props.rows() || [];
    const hasKids = (path, rows) => rows.some((r) => parentOf(r.path) === path);
    const at = (path, rows) => rows.filter((r) => parentOf(r.path) === path);
    const down = props.dir === "down";
    function placeTrail() {
      const colsTop = cols.getBoundingClientRect().top;
      for (const c of trailDom) {
        if (!c.row || !c.row.isConnected) continue;
        const pr = c.row.getBoundingClientRect();
        const h = c.el.getBoundingClientRect().height;
        const margin = down ? pr.top - colsTop - 4 : pr.bottom + 4 - colsTop - h;
        c.el.style.marginTop = margin + "px";
      }
    }
    function buildColumn(path, colIndex, rows) {
      const column = el("div", { class: "lcol" });
      const items = /* @__PURE__ */ new Map();
      const list = at(path, rows);
      if (!list.length) column.appendChild(el("div", { class: "mempty" }, "no tags here"));
      for (const r of list) {
        const pickable = r.pick !== false;
        const item = el("button", {
          class: "fitem" + (pickable && chosenSet.has(r.id) ? " on" : ""),
          "data-hint": r.path,
          title: r.path
        }, r.name || r.path.split("::").pop());
        if (pickable) items.set(r.id, item);
        const row = el("div", { class: "frow" }, item);
        const kids = hasKids(r.path, rows);
        if (kids) row.appendChild(el("span", { class: "fgo" }, "\u203A"));
        row.addEventListener("mousemove", () => {
          const cur = trail();
          const prefix = colIndex < 0 ? [] : cur.slice(0, colIndex + 1);
          const want = kids ? prefix.concat([{ path: r.path, row }]) : prefix;
          if (want.length !== cur.length || want.some((s, i) => s.path !== cur[i].path || s.row !== cur[i].row)) {
            setTrail(want);
          }
        });
        item.addEventListener("click", (e) => {
          e.stopPropagation();
          if (colIndex < 0 && !pickable) {
            setLevel(r.path);
            setTrail([]);
            return;
          }
          if (pickable) props.onToggle(r.id);
        });
        column.appendChild(row);
      }
      return { el: column, items, path };
    }
    createEffect(() => {
      const lv = level();
      const rows = rowsNow();
      if (base) base.el.remove();
      base = buildColumn(lv, -1, rows);
      cols.insertBefore(base.el, cols.firstChild);
    });
    createEffect(() => {
      const want = trail();
      const rows = rowsNow();
      if (rows !== rowsRef) {
        for (const c of trailDom) c.el.remove();
        trailDom = [];
        rowsRef = rows;
      }
      let keep = 0;
      while (keep < want.length && keep < trailDom.length && trailDom[keep].path === want[keep].path) {
        trailDom[keep].row = want[keep].row;
        keep++;
      }
      while (trailDom.length > keep) trailDom.pop().el.remove();
      for (let i = keep; i < want.length; i++) {
        const built = buildColumn(want[i].path, i, rows);
        trailDom.push({ ...built, path: want[i].path, row: want[i].row });
        cols.appendChild(built.el);
      }
      placeTrail();
    });
    createEffect(() => {
      chosenSet = props.chosen ? props.chosen() : /* @__PURE__ */ new Set();
      const mark = (items) => {
        for (const [id, item] of items) item.classList.toggle("on", chosenSet.has(id));
      };
      if (base) mark(base.items);
      for (const c of trailDom) mark(c.items);
    });
    return cols;
  }
  function openPicker(anchor, opts) {
    const [rows, setRows] = createSignal(opts.rows || []);
    const [chosen, setChosen] = createSignal(opts.chosen || /* @__PURE__ */ new Set());
    const host = el("div", { class: "skiff-ui" });
    host.style.cssText = "position:fixed;z-index:2147483647;display:block;width:max-content;visibility:hidden";
    document.documentElement.appendChild(host);
    const dispose = render(() => TagPicker({
      rows,
      chosen,
      dir: opts.dir || "up",
      onToggle: (id) => {
        const cur = chosen();
        const next = new Set(cur);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        setChosen(next);
        opts.onToggle(id);
      }
    }), host);
    let placed = false;
    let anchorAt = { x: 0, y: 0 };
    let watchRaf = 0;
    const place = () => {
      const r = anchor.getBoundingClientRect();
      anchorAt = { x: r.left, y: r.top };
      const w = host.getBoundingClientRect().width;
      if (!w) return;
      host.style.left = Math.max(4, Math.min(r.left, window.innerWidth - w - 4)) + "px";
      if (opts.placement === "auto" && r.bottom + 340 <= window.innerHeight) {
        host.style.top = r.bottom + 2 + "px";
        host.style.bottom = "";
      } else {
        host.style.top = "";
        host.style.bottom = window.innerHeight - r.top + 4 + "px";
      }
      if (!placed) {
        placed = true;
        host.style.visibility = "visible";
      }
    };
    place();
    if (!placed) requestAnimationFrame(place);
    let ro = null;
    if (window.ResizeObserver) {
      ro = new ResizeObserver(place);
      ro.observe(host);
    }
    let closeT = 0;
    const keep = () => {
      if (closeT) {
        clearTimeout(closeT);
        closeT = 0;
      }
    };
    let closed = false;
    const close = () => {
      if (closed) return;
      closed = true;
      keep();
      if (watchRaf) {
        window.cancelAnimationFrame(watchRaf);
        watchRaf = 0;
      }
      document.removeEventListener("mousedown", onDoc, true);
      document.removeEventListener("keydown", onKey, true);
      host.removeEventListener("mouseenter", keep);
      host.removeEventListener("mouseleave", leave);
      if (ro) ro.disconnect();
      if (typeof dispose === "function") {
        try {
          dispose();
        } catch {
        }
      }
      host.remove();
      opts.onClose?.();
    };
    const watch = () => {
      watchRaf = 0;
      if (closed) return;
      const r = anchor.getBoundingClientRect();
      if (!anchor.isConnected || Math.abs(r.left - anchorAt.x) > 1 || Math.abs(r.top - anchorAt.y) > 1) {
        close();
        return;
      }
      watchRaf = window.requestAnimationFrame(watch);
    };
    watchRaf = window.requestAnimationFrame(watch);
    const leave = () => {
      keep();
      closeT = window.setTimeout(close, 180);
    };
    const onDoc = (e) => {
      if (!host.contains(e.target) && e.target !== anchor) close();
    };
    const onKey = (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        close();
      }
    };
    host.addEventListener("mouseenter", keep);
    host.addEventListener("mouseleave", leave);
    window.setTimeout(() => {
      if (closed) return;
      document.addEventListener("mousedown", onDoc, true);
      document.addEventListener("keydown", onKey, true);
    }, 0);
    return { el: host, setRows, setChosen, close, keep, leave };
  }

  // crates/skiff-panel/ui/page-widgets.ts
  window.SkiffWidgets = {
    Mark,
    Pin,
    RankFuse,
    Capsule,
    Plus,
    TagPicker,
    openPicker,
    pickerRows,
    rankMark,
    plusSvg,
    svgOf,
    commentGlyph
  };
})();
