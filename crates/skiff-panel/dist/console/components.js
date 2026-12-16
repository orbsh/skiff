// Shared console widgets: rank fuse, tag capsule/plus, and the tag cascade picker.
// Template-free DOM + Solid signals, so these can be lifted into a shared component layer later.
import { el, svg, createSignal, createEffect, clear } from "./dom.js";
const STAR = "M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.12 2.12 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.12 2.12 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.12 2.12 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.12 2.12 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.12 2.12 0 0 0 1.597-1.16z";
const HEART = "M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5z";
const FLAME = "M128 239C76 239 39 205 39 158c0-38 23-64 48-91 17-19 27-39 29-56 27 22 42 48 44 76 16-11 27-25 34-43 25 29 42 64 42 106 0 53-40 89-108 89Z";
const FLAME_VIEWBOX = "-6.5 -19 288 288";
export function rankSvg(kind) {
    if (kind === "imp")
        return svg("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" }, svg("path", { d: STAR, fill: "currentColor" }));
    if (kind === "rate")
        return svg("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" }, svg("path", { d: HEART, fill: "currentColor" }));
    return svg("svg", { viewBox: FLAME_VIEWBOX, "aria-hidden": "true" }, svg("path", { d: FLAME, fill: "currentColor" }));
}
export function rankFuse(o) {
    const [open, setOpen] = createSignal(false);
    const [hover, setHover] = createSignal(null);
    const [stash, setStash] = createSignal(null);
    const cur = () => o.value() | 0;
    const shown = () => (hover() != null ? hover() + 1 : cur());
    const has = () => shown() > 0;
    const head = () => {
        const g = el("span", { class: "g" }, rankSvg(o.kind));
        if (has())
            g.appendChild(el("b", { class: "mark-n" }, String(shown())));
        return g;
    };
    let card;
    let hold;
    const base = () => `${o.chipClass} ${o.axisClass}`.trim();
    const toggle = () => {
        if (!o.quick)
            return;
        const now = cur();
        if (now > 0) {
            setStash(now);
            o.onSet(null);
        }
        else if (stash() != null)
            o.onSet(stash());
        setOpen(false);
    };
    const chip = () => {
        const c = el("span", {
            class: base(),
            title: o.quick ? "click to put it away, click again to bring it back" : o.label,
            onClick: (e) => { e.stopPropagation(); toggle(); },
        }, head());
        return c;
    };
    hold = chip();
    const cardChip = chip();
    const picks = [1, 2, 3, 4, 5].map((n, i) => {
        const b = el("button", {
            class: "fuse-pick",
            title: `${o.label} ${n}`,
            onMouseEnter: () => setHover(i),
            onClick: (e) => {
                e.stopPropagation();
                o.onSet(cur() === n ? null : n);
                setOpen(false);
            },
        }, rankSvg(o.kind));
        return b;
    });
    const list = el("span", { class: "fuse-list", onMouseLeave: () => setHover(null) }, picks);
    card = el("span", { class: "fuse-card" + (o.horizontal ? " row" : "") }, cardChip, list);
    const root = el("span", { class: `fuse ${o.axisClass}`, style: `--tint: ${o.tint}` }, hold);
    root.appendChild(card);
    const openCard = () => {
        const r = hold.getBoundingClientRect();
        setOpen(true);
        card.style.left = `${r.left}px`;
        card.style.top = `${r.top}px`;
    };
    root.addEventListener("mouseenter", openCard);
    root.addEventListener("mouseleave", () => { setOpen(false); setHover(null); });
    createEffect(() => {
        const lit = hover() != null ? hover() + 1 : cur();
        hold.className = base() + (cur() > 0 ? " on" : "") + (open() ? " hidden" : "");
        cardChip.className = base() + (has() ? " on" : "");
        card.style.display = open() ? "flex" : "none";
        for (let i = 0; i < picks.length; i++)
            picks[i].className = "fuse-pick" + (i < lit ? " lit" : "");
        clear(hold);
        hold.appendChild(head());
        clear(cardChip);
        cardChip.appendChild(head());
    });
    return root;
}
export function plusSvg() {
    return svg("svg", { class: "plus", viewBox: "0 0 12 12", "aria-hidden": "true" }, svg("path", { d: "M6 2.6v6.8M2.6 6h6.8", fill: "none", stroke: "currentColor", "stroke-width": "1.3", "stroke-linecap": "round" }));
}
export function capsule(path, leafOnly, onRemove) {
    const all = String(path || "").split("::").filter(Boolean);
    const last = all.length - 1;
    const node = el("span", { class: "capsule", title: path });
    const segs = leafOnly ? all.slice(Math.max(0, last)) : all;
    segs.forEach((s, i) => node.appendChild(el("span", { class: "seg" + ((leafOnly || i === last) ? " leaf" : "") }, s)));
    if (onRemove) {
        const x = el("span", { class: "cp-x", title: "Remove", onClick: (e) => { e.preventDefault(); e.stopPropagation(); onRemove(); } }, "✕");
        node.appendChild(x);
    }
    return node;
}
export function pickerRows(roots) {
    const rows = [];
    const walk = (nodes, prefix) => {
        for (const n of nodes || []) {
            const path = prefix ? `${prefix}::${n.name}` : n.name;
            const plain = n.rank == null && n.rank_axis == null;
            if (!prefix) {
                if (plain)
                    rows.push({ id: n.id, name: n.name, path, pick: false });
            }
            else if (!n.root && plain) {
                rows.push({ id: n.id, name: n.name, path, pick: true });
            }
            if (n.children?.length)
                walk(n.children, path);
        }
    };
    walk(roots || [], "");
    return rows;
}
const parentOf = (path) => {
    const i = path.lastIndexOf("::");
    return i < 0 ? "" : path.slice(0, i);
};
export function openTagPicker(anchor, opts) {
    const down = opts.dir !== "up";
    let chosen = new Set(opts.chosen);
    let level = "";
    let trail = [];
    const cols = el("div", { class: "lcols" });
    const host = el("div", { style: "position:fixed;z-index:60;display:block;width:max-content" }, cols);
    document.documentElement.appendChild(host);
    let baseCol = null;
    let baseItems = new Map();
    let trailDom = [];
    let closed = false;
    let closeT = 0;
    const hasKids = (path) => opts.rows.some((r) => parentOf(r.path) === path);
    const at = (path) => opts.rows.filter((r) => parentOf(r.path) === path);
    const mark = () => {
        for (const [id, item] of baseItems)
            item.classList.toggle("on", chosen.has(id));
        for (const c of trailDom)
            for (const [id, item] of c.items)
                item.classList.toggle("on", chosen.has(id));
    };
    const placeTrail = () => {
        const colsTop = cols.getBoundingClientRect().top;
        for (const c of trailDom) {
            if (!c.row.isConnected)
                continue;
            const pr = c.row.getBoundingClientRect();
            const h = c.el.getBoundingClientRect().height;
            const margin = down ? pr.top - colsTop - 4 : pr.bottom + 4 - colsTop - h;
            c.el.style.marginTop = `${margin}px`;
        }
    };
    const buildCol = (path, colIndex) => {
        const col = el("div", { class: "lcol" });
        const items = new Map();
        const list = at(path);
        if (!list.length)
            col.appendChild(el("div", { class: "mempty" }, "no tags here"));
        for (const r of list) {
            const pickable = r.pick !== false;
            const item = el("button", {
                class: "fitem" + (pickable && chosen.has(r.id) ? " on" : ""),
                title: r.path,
            }, r.name || r.path.split("::").pop());
            if (pickable)
                items.set(r.id, item);
            const row = el("div", { class: "frow" }, item);
            const kids = hasKids(r.path);
            if (kids)
                row.appendChild(el("span", { class: "fgo" }, "›"));
            row.addEventListener("mousemove", () => {
                const prefix = colIndex < 0 ? [] : trail.slice(0, colIndex + 1).map((s) => ({ ...s }));
                const want = kids ? prefix.concat([{ path: r.path, row }]) : prefix;
                if (want.length !== trail.length || want.some((s, i) => s.path !== trail[i].path || s.row !== trail[i].row)) {
                    trail = want;
                    syncTrail();
                }
            });
            item.addEventListener("click", (e) => {
                e.stopPropagation();
                if (colIndex < 0 && !pickable) {
                    level = r.path;
                    trail = [];
                    renderBase();
                    syncTrail();
                    return;
                }
                if (pickable)
                    opts.onToggle(r.id);
            });
            col.appendChild(row);
        }
        return [col, items];
    };
    const renderBase = () => {
        if (baseCol)
            baseCol.remove();
        [baseCol, baseItems] = buildCol(level, -1);
        cols.insertBefore(baseCol, cols.firstChild);
        mark();
        place();
    };
    const syncTrail = () => {
        const top = cols.getBoundingClientRect().top;
        let keep = 0;
        while (keep < trail.length && keep < trailDom.length && trailDom[keep].path === trail[keep].path) {
            trailDom[keep].row = trail[keep].row;
            keep++;
        }
        while (trailDom.length > keep)
            trailDom.pop().el.remove();
        for (let i = keep; i < trail.length; i++) {
            const [col, items] = buildCol(trail[i].path, i);
            let margin = 0;
            const pr = trail[i].row.getBoundingClientRect();
            if (down)
                margin = pr.top - top - 4;
            else
                margin = pr.bottom + 4 - top - col.getBoundingClientRect().height;
            col.style.marginTop = `${margin}px`;
            cols.appendChild(col);
            trailDom.push({ path: trail[i].path, row: trail[i].row, el: col, items });
        }
        mark();
        placeTrail();
        mark();
        place();
    };
    const place = () => {
        const r = anchor.getBoundingClientRect();
        const w = host.getBoundingClientRect().width;
        if (!w)
            return;
        host.style.left = `${Math.max(4, Math.min(r.left, window.innerWidth - w - 4))}px`;
        const ih = window.innerHeight;
        if (r.bottom + 340 <= ih)
            host.style.top = `${r.bottom + 2}px`;
        else
            host.style.bottom = `${Math.max(4, ih - r.top + 4)}px`;
    };
    renderBase();
    const onDoc = (e) => {
        if (!host.contains(e.target) && e.target !== anchor)
            close();
    };
    const onKey = (e) => {
        if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            close();
        }
    };
    setTimeout(() => {
        if (closed)
            return;
        document.addEventListener("mousedown", onDoc, true);
        document.addEventListener("keydown", onKey, true);
    }, 0);
    const keep = () => { if (closeT) {
        clearTimeout(closeT);
        closeT = 0;
    } };
    const leave = () => { keep(); closeT = window.setTimeout(close, 180); };
    const close = () => {
        if (closed)
            return;
        closed = true;
        keep();
        document.removeEventListener("mousedown", onDoc, true);
        document.removeEventListener("keydown", onKey, true);
        host.remove();
        opts.onClose?.();
    };
    host.addEventListener("mouseenter", keep);
    host.addEventListener("mouseleave", leave);
    return {
        el: host,
        close,
        keep,
        leave,
        setChosen(c) { chosen = new Set(c); mark(); },
    };
}
