// Solid runtime (bundled in dist/solid.js as `window.__skiff_solid`) plus the DOM helpers.
// Components build real DOM nodes with `el` and let Solid signals/effects drive the changing
// attributes; this is the same template-free style statusui.js uses, so a component can later be
// shared with the page-injected chrome without innerHTML.
export const S = window.__skiff_solid;
import { trText, isZh } from "./i18n.js";
export const createSignal = S.createSignal;
export const createEffect = S.createEffect;
export const createMemo = S.createMemo;
export const createRoot = S.createRoot;
export const onCleanup = S.onCleanup;
export const batch = S.batch;
export const render = S.render;
export const Show = S.Show;
export const For = S.For;
export function txt(value) {
    const node = document.createTextNode("");
    if (typeof value === "function") {
        createEffect(() => { node.data = trText(String(value() ?? "")); });
    }
    else {
        node.data = trText(String(value ?? ""));
    }
    return node;
}
function append(parent, child) {
    if (child == null || child === false)
        return;
    if (Array.isArray(child)) {
        for (const c of child)
            append(parent, c);
        return;
    }
    if (typeof child === "function") {
        parent.appendChild(txt(child));
        return;
    }
    parent.appendChild(child.nodeType ? child : document.createTextNode(trText(String(child))));
}
function setProp(node, key, value) {
    if (value == null || value === false) {
        if (key === "value" || key === "checked" || key === "disabled") {
            node[key] = value ?? (key === "value" ? "" : false);
        }
        else {
            node.removeAttribute(key);
        }
        return;
    }
    if (key === "class" || key === "className") {
        node.setAttribute("class", String(value));
    }
    else if (key === "style") {
        if (typeof value === "string")
            node.setAttribute("style", value);
        else {
            for (const [k, v] of Object.entries(value)) {
                if (v == null)
                    continue;
                if (k.startsWith("--"))
                    node.style.setProperty(k, String(v));
                else
                    node.style[k] = String(v);
            }
        }
    }
    else if (key === "value" || key === "checked" || key === "disabled" || key === "selected") {
        node[key] = value;
    }
    else if (key === "html") {
        node.innerHTML = String(value);
    }
    else if (key === "dataset" && typeof value === "object") {
        for (const [k, v] of Object.entries(value))
            node.dataset[k] = String(v);
    }
    else if (key === "text") {
        node.textContent = trText(String(value));
    }
    else if (key === "title" || key === "placeholder" || key === "aria-label" || key === "data-hint" || key === "alt") {
        node.setAttribute(key, trText(String(value)));
    }
    else {
        node.setAttribute(key, value === true ? "" : String(value));
    }
}
const EVENT_RE = /^on[A-Z]/;
function bindProps(node, props) {
    if (!props)
        return;
    for (const [key, value] of Object.entries(props)) {
        if (EVENT_RE.test(key)) {
            const type = key.slice(2).toLowerCase();
            node.addEventListener(type, value);
        }
        else if (typeof value === "function") {
            createEffect(() => setProp(node, key, value()));
        }
        else if (key === "style" && value && typeof value === "object") {
            for (const [k, v] of Object.entries(value)) {
                if (typeof v === "function") {
                    createEffect(() => {
                        const val = v();
                        if (k.startsWith("--"))
                            node.style.setProperty(k, String(val ?? ""));
                        else
                            node.style[k] = String(val ?? "");
                    });
                }
            }
            const statics = {};
            for (const [k, v] of Object.entries(value))
                if (typeof v !== "function")
                    statics[k] = v;
            setProp(node, "style", statics);
        }
        else {
            setProp(node, key, value);
        }
    }
}
export function el(tag, props, ...children) {
    const node = document.createElement(tag);
    bindProps(node, props);
    for (const c of children)
        append(node, c);
    return node;
}
export function svg(tag, attrs, ...children) {
    const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    bindProps(node, attrs);
    for (const c of children)
        append(node, c);
    return node;
}
export function frag(...children) {
    const f = document.createDocumentFragment();
    for (const c of children)
        append(f, c);
    return f;
}
export function clear(node) {
    while (node.firstChild)
        node.removeChild(node.firstChild);
}
export function into(node, ...children) {
    clear(node);
    for (const c of children)
        append(node, c);
    return node;
}
export function show(cond, render) {
    const holder = el("span", { style: "display:contents" });
    let current = null;
    createEffect(() => {
        const on = !!cond();
        if (on && !current) {
            current = render();
            holder.appendChild(current);
        }
        else if (!on && current) {
            current.remove();
            current = null;
        }
    });
    return holder;
}
export function list(items, key, render) {
    const holder = el("span", { style: "display:contents" });
    let lastKey = "";
    createEffect(() => {
        const arr = items();
        const k = arr.map((x, i) => key(x, i)).join("\u0001");
        if (k === lastKey)
            return;
        lastKey = k;
        clear(holder);
        arr.forEach((item, i) => holder.appendChild(render(item, i)));
    });
    return holder;
}
export function nowMs() { return Date.now(); }
export function timeAgo(sec) {
    if (!sec)
        return "";
    // Store timestamps are milliseconds; accept seconds from older callers too.
    const ms = sec > 1e12 ? sec : sec > 1e10 ? sec : sec * 1000;
    const s = (Date.now() - ms) / 1000;
    if (isZh()) {
        if (s < 60)
            return "刚刚";
        if (s < 3600)
            return `${Math.floor(s / 60)} 分钟前`;
        if (s < 86400)
            return `${Math.floor(s / 3600)} 小时前`;
        return `${Math.floor(s / 86400)} 天前`;
    }
    if (s < 60)
        return "just now";
    if (s < 3600)
        return `${Math.floor(s / 60)}m ago`;
    if (s < 86400)
        return `${Math.floor(s / 3600)}h ago`;
    return `${Math.floor(s / 86400)}d ago`;
}
