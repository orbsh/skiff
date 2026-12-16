// The tags view — the forest as a left-to-right tree you edit where it is
// drawn. Add a child, rename in place, delete a subtree, drag a node onto
// another to re-parent it. Ported from the Leptos surface in src/tag.rs.
import { clear, createEffect, createMemo, createSignal, el, svg } from "./dom.js";
// Node box and the gaps between columns/rows: one place, so the SVG edges and
// the boxes cannot disagree about where a node ends.
const NODE_H = 24;
const COL_GAP = 52;
const ROW_H = 30;
// One node's horizontal chrome: 6px of padding each side and the two borders.
const NODE_PAD = 14;
// No node is narrower than this, so a one-character tag is still a box.
const NODE_MIN = 40;
const BLANK = "new tag";
let measureCtx;
function nameWidth(name) {
    if (measureCtx === undefined) {
        try {
            const canvas = document.createElement("canvas");
            measureCtx = canvas.getContext("2d");
            if (measureCtx)
                measureCtx.font = '12px "Noto Sans CJK SC", sans-serif';
        }
        catch {
            measureCtx = null;
        }
    }
    if (!measureCtx)
        return NODE_MIN;
    const w = measureCtx.measureText(name).width || 0;
    return Math.max(w + NODE_PAD, NODE_MIN);
}
function freeName(taken) {
    let name = BLANK;
    let n = 1;
    while (taken.indexOf(name) >= 0) {
        n += 1;
        name = `${BLANK} ${n}`;
    }
    return name;
}
function nodeY(p) {
    return p.row * ROW_H;
}
function layout(roots) {
    const out = [];
    let rows = 0;
    function walk(nodes, depth, parent, base) {
        for (const n of nodes) {
            const path = base ? `${base}::${n.name}` : n.name;
            const at = out.length;
            out.push({
                id: n.id,
                name: n.name,
                path,
                depth,
                row: 0,
                parent,
                rank: n.rank != null || n.rank_axis != null,
                x: 0,
                w: 0,
            });
            const kids = n.children || [];
            if (kids.length === 0) {
                out[at].row = rows;
                rows += 1;
            }
            else {
                const first = rows;
                walk(kids, depth + 1, n.id, path);
                const last = Math.max(rows - 1, 0);
                out[at].row = Math.floor((first + last) / 2);
            }
        }
    }
    walk(roots, 0, null, "");
    // A column is as wide as its widest node and the columns accumulate left to
    // right: per-node widths alone would leave a ragged left edge.
    const cols = [];
    for (const p of out) {
        p.w = nameWidth(p.name);
        while (cols.length <= p.depth)
            cols.push(NODE_MIN);
        cols[p.depth] = Math.max(cols[p.depth], p.w);
    }
    const lefts = [];
    let at = 0;
    for (const w of cols) {
        lefts.push(at);
        at += w + COL_GAP;
    }
    for (const p of out)
        p.x = lefts[p.depth];
    return { placed: out, rows };
}
function edge(parent, child) {
    const x1 = parent.x + parent.w;
    const y1 = nodeY(parent) + NODE_H / 2;
    const x2 = child.x;
    const y2 = nodeY(child) + NODE_H / 2;
    const mx = (x1 + x2) / 2;
    return `M ${x1} ${y1} C ${mx} ${y1}, ${mx} ${y2}, ${x2} ${y2}`;
}
function plusIcon() {
    return svg("svg", { class: "plus", viewBox: "0 0 12 12", "aria-hidden": "true", focusable: "false" }, svg("path", {
        d: "M6 2.6v6.8M2.6 6h6.8",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.3",
        "stroke-linecap": "round",
    }));
}
export function mount(scope) {
    const [roots, setRoots] = createSignal([]);
    const [err, setErr] = createSignal("");
    const [editing, setEditing] = createSignal(null);
    const [dragging, setDragging] = createSignal(null);
    const [over, setOver] = createSignal(null);
    const [selected, setSelected] = createSignal(null);
    // A creation in flight: the (parent, name) the editor must open on once the
    // pushed row carrying it exists. `null` as the parent means a root.
    const [wanted, setWanted] = createSignal(null);
    let destroyed = false;
    let pullTimer = null;
    async function pull() {
        if (destroyed)
            return;
        try {
            const answer = await scope.request("/forest", {});
            if (destroyed)
                return;
            const forest = answer?.forest;
            setRoots(Array.isArray(forest) ? forest : Array.isArray(answer) ? answer : []);
        }
        catch (e) {
            console.warn(`forest: ${e?.message || e}`);
        }
    }
    function schedulePull() {
        if (destroyed)
            return;
        if (pullTimer != null)
            clearTimeout(pullTimer);
        // Resyncs arrive in bursts (one write emits one); coalesce them.
        pullTimer = window.setTimeout(() => {
            pullTimer = null;
            void pull();
        }, 150);
    }
    async function post(verb, body) {
        try {
            await scope.verb(verb, body);
            if (destroyed)
                return;
            setErr("");
        }
        catch (e) {
            if (!destroyed)
                setErr(String(e?.message || e));
        }
    }
    function create(parent, taken) {
        const name = freeName(taken);
        // the store says "root" with an id of its own: -1 is the parent of
        // everything that has none
        const parentId = parent == null ? -1 : parent;
        void (async () => {
            try {
                await scope.verb("/create_tag", { parent_id: parentId, name });
                if (destroyed)
                    return;
                setErr("");
                setWanted({ parent, name });
            }
            catch (e) {
                if (!destroyed)
                    setErr(String(e?.message || e));
            }
        })();
    }
    const model = createMemo(() => {
        const { placed, rows } = layout(roots());
        let width = 0;
        for (const p of placed)
            width = Math.max(width, p.x + p.w);
        return { placed, rows, width };
    });
    // A "+" lands here: the row it created is only in the tree after the push,
    // and its id is read from the tree — never from the verb's answer.
    createEffect(() => {
        const want = wanted();
        if (!want)
            return;
        const { placed } = model();
        const hit = placed.find((p) => p.parent === want.parent && p.name === want.name);
        if (hit) {
            setEditing(hit.id);
            setWanted(null);
        }
    });
    // A string key so an unchanged node does not re-mount the field while a
    // resync lands; the editor only remounts when the box itself moves or changes.
    const targetKey = createMemo(() => {
        const id = editing();
        if (id == null)
            return "";
        const { placed } = model();
        const p = placed.find((n) => n.id === id);
        if (!p)
            return "";
        return JSON.stringify([p.id, p.x, nodeY(p), p.w, p.name]);
    });
    const rootEl = el("section", { class: "tagmap" });
    const errEl = el("div", { class: "tagmap-err" });
    const emptyEl = el("p", { class: "tagmap-empty" }, "no tags yet — tag a page first");
    const canvasEl = el("div", { class: "tagmap-canvas" });
    const treeLayer = el("div", { style: "display:contents" });
    const editHost = el("div", { style: "display:contents" });
    const rootBtn = el("button", {
        class: "tn-root",
        title: "new root tag",
        onClick: () => {
            const { placed } = model();
            const taken = placed.filter((p) => p.parent == null).map((p) => p.name);
            create(null, taken);
        },
    }, plusIcon());
    createEffect(() => {
        const message = err();
        errEl.textContent = message;
        errEl.style.display = message ? "" : "none";
    });
    createEffect(() => {
        const { placed, rows, width } = model();
        emptyEl.style.display = placed.length ? "none" : "";
        canvasEl.style.width = `${width + 32}px`;
        canvasEl.style.height = `${Math.max(rows, 1) * ROW_H + NODE_H + 32}px`;
        rootBtn.style.left = "0px";
        rootBtn.style.top = `${Math.max(rows, 1) * ROW_H + NODE_H + 8}px`;
    });
    const nodeEls = new Map();
    // Rebuild the tree block whenever the forest changes.
    createEffect(() => {
        const { placed, rows, width } = model();
        clear(treeLayer);
        nodeEls.clear();
        if (placed.length === 0)
            return;
        const byId = new Map();
        const kids = new Map();
        for (const p of placed) {
            byId.set(p.id, p);
            if (p.parent != null) {
                const arr = kids.get(p.parent) || [];
                arr.push(p.name);
                kids.set(p.parent, arr);
            }
        }
        const height = Math.max(rows, 1) * ROW_H + NODE_H;
        const edges = [];
        for (const child of placed) {
            if (child.parent == null)
                continue;
            const parent = byId.get(child.parent);
            if (!parent)
                continue;
            edges.push(svg("path", { class: "tedge", d: edge(parent, child) }));
        }
        treeLayer.appendChild(svg("svg", { class: "tagmap-edges", width: width + 32, height: height + 32 }, ...edges));
        for (const n of placed) {
            const id = n.id;
            const taken = kids.get(id) || [];
            const node = el("div", {
                class: n.rank ? "tnode rank" : "tnode",
                style: `left:${n.x}px;top:${nodeY(n)}px;width:${n.w}px`,
                title: n.path,
                draggable: "true",
                onDragstart: (e) => {
                    setDragging(id);
                    try {
                        e.dataTransfer?.setData("text/plain", String(id));
                        if (e.dataTransfer)
                            e.dataTransfer.effectAllowed = "move";
                    }
                    catch {
                        // dataTransfer is optional; the signal carries the drag source
                    }
                },
                onDragend: () => {
                    setDragging(null);
                    setOver(null);
                },
                onDragover: (e) => {
                    const from = dragging();
                    if (from != null && from !== id) {
                        e.preventDefault();
                        if (e.dataTransfer)
                            e.dataTransfer.dropEffect = "move";
                        setOver(id);
                    }
                },
                onDrop: (e) => {
                    e.preventDefault();
                    const from = dragging();
                    setOver(null);
                    setDragging(null);
                    if (from != null && from !== id) {
                        void post("/tag_move", { tag_id: from, parent_id: id });
                    }
                },
                onClick: () => setSelected(id),
            });
            const nameEl = el("span", { class: "nm", onDblclick: () => setEditing(id) }, n.name);
            const addBtn = el("button", {
                class: "top",
                title: "add a child tag",
                onClick: () => create(id, taken),
            }, "+");
            const renameBtn = el("button", {
                class: "top",
                title: "rename",
                onClick: () => setEditing(id),
            }, "✎");
            const delBtn = el("button", {
                class: "top del",
                title: "delete this tag and its subtree",
                onClick: () => {
                    const ok = window.confirm("Delete this tag and everything under it?");
                    if (ok)
                        void post("/tag_delete", { tag_id: id });
                },
            }, "✕");
            const ops = el("span", { class: "ops" }, addBtn, renameBtn, delBtn);
            node.appendChild(nameEl);
            node.appendChild(ops);
            nodeEls.set(id, node);
            treeLayer.appendChild(node);
        }
    });
    // Drop-target and selection marks live outside the rebuild so dragging does
    // not clear/recreate the tree.
    createEffect(() => {
        model();
        const o = over();
        const s = selected();
        for (const [id, node] of nodeEls) {
            node.classList.toggle("drop", o === id);
            node.classList.toggle("sel", s === id);
        }
    });
    // The in-place name editor, laid over the node it renames. Kept outside the
    // rebuilt tree block so a resync cannot destroy it mid-keystroke.
    createEffect(() => {
        const key = targetKey();
        clear(editHost);
        if (!key)
            return;
        const [id, atX, atY, atW, was] = JSON.parse(key);
        const input = el("input", {
            class: "tn-edit",
            style: `left:${atX}px;top:${atY}px;width:${atW}px;height:${NODE_H}px`,
        });
        let finished = false;
        function finish(commit) {
            if (finished)
                return;
            finished = true;
            const raw = input.value;
            setEditing(null);
            if (!commit)
                return;
            const next = raw.trim();
            if (!next || next === was)
                return;
            void post("/tag_rename", { tag_id: id, name: next });
        }
        input.addEventListener("blur", () => finish(true));
        input.addEventListener("keydown", (e) => {
            if (e.key === "Enter") {
                e.preventDefault();
                finish(true);
            }
            else if (e.key === "Escape") {
                finish(false);
            }
        });
        // Clicking the edit box must not clear selection or rebuild anything.
        input.addEventListener("click", (e) => e.stopPropagation());
        editHost.appendChild(input);
        input.value = was;
        input.focus();
        input.select();
    });
    canvasEl.addEventListener("click", (e) => {
        const targetEl = e.target;
        if (!targetEl || !targetEl.closest)
            return;
        if (!targetEl.closest(".tnode") && !targetEl.closest(".tn-edit"))
            setSelected(null);
    });
    rootEl.appendChild(errEl);
    rootEl.appendChild(emptyEl);
    canvasEl.appendChild(treeLayer);
    canvasEl.appendChild(rootBtn);
    canvasEl.appendChild(editHost);
    rootEl.appendChild(canvasEl);
    scope.onResync(schedulePull);
    void pull();
    return {
        el: rootEl,
        destroy() {
            destroyed = true;
            if (pullTimer != null) {
                clearTimeout(pullTimer);
                pullTimer = null;
            }
        },
    };
}
