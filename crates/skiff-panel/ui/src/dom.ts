// Solid runtime (bundled in dist/solid.js as `window.__skiff_solid`) plus the DOM helpers.
// Components build real DOM nodes with `el` and let Solid signals/effects drive the changing
// attributes; this is the same template-free style statusui.js uses, so a component can later be
// shared with the page-injected chrome without innerHTML.

export const S: any = (window as any).__skiff_solid;
import { trText, isZh } from "./i18n.js";
export const createSignal = S.createSignal as <T>(v: T) => [() => T, (v: any) => T];
export const createEffect = S.createEffect as (fn: () => void) => void;
export const createMemo = S.createMemo as <T>(fn: () => T) => () => T;
export const createRoot = S.createRoot as <T>(fn: (dispose: () => void) => T) => T;
export const onCleanup = S.onCleanup as (fn: () => void) => void;
export const batch = S.batch as (fn: () => void) => void;
export const render = S.render as (fn: () => any, node: Element) => any;
export const Show = S.Show;
export const For = S.For;

export type Child = Node | string | number | null | undefined | false | Child[];
export type Fn<T> = () => T;

export function txt(value: any): Text {
  const node = document.createTextNode("");
  if (typeof value === "function") {
    createEffect(() => { node.data = trText(String(value() ?? "")); });
  } else {
    node.data = trText(String(value ?? ""));
  }
  return node;
}

function append(parent: Node, child: Child): void {
  if (child == null || child === false) return;
  if (Array.isArray(child)) {
    for (const c of child) append(parent, c);
    return;
  }
  if (typeof child === "function") {
    parent.appendChild(txt(child));
    return;
  }
  parent.appendChild((child as any).nodeType ? (child as Node) : document.createTextNode(trText(String(child))));
}

function setProp(node: Element, key: string, value: any): void {
  if (value == null || value === false) {
    if (key === "value" || key === "checked" || key === "disabled") {
      (node as any)[key] = value ?? (key === "value" ? "" : false);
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
        if (k.startsWith("--")) (node as HTMLElement).style.setProperty(k, String(v));
        else (node as HTMLElement).style[k as any] = String(v);
      }
    }
  } else if (key === "value" || key === "checked" || key === "disabled" || key === "selected") {
    (node as any)[key] = value;
  } else if (key === "html") {
    (node as HTMLElement).innerHTML = String(value);
  } else if (key === "dataset" && typeof value === "object") {
    for (const [k, v] of Object.entries(value)) (node as HTMLElement).dataset[k] = String(v);
  } else if (key === "text") {
    node.textContent = trText(String(value));
  } else if (key === "title" || key === "placeholder" || key === "aria-label" || key === "data-hint" || key === "alt") {
    node.setAttribute(key, trText(String(value)));
  } else {
    node.setAttribute(key, value === true ? "" : String(value));
  }
}

const EVENT_RE = /^on[A-Z]/;

function bindProps(node: Element, props: Record<string, any> | null | undefined): void {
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
            if (k.startsWith("--")) (node as HTMLElement).style.setProperty(k, String(val ?? ""));
            else (node as HTMLElement).style[k as any] = String(val ?? "");
          });
        }
      }
      const statics: Record<string, any> = {};
      for (const [k, v] of Object.entries(value)) if (typeof v !== "function") statics[k] = v;
      setProp(node, "style", statics);
    } else {
      setProp(node, key, value);
    }
  }
}

export function el(tag: string, props?: Record<string, any> | null, ...children: Child[]): HTMLElement {
  const node = document.createElement(tag);
  bindProps(node, props);
  for (const c of children) append(node, c);
  return node;
}

export function svg(tag: string, attrs?: Record<string, any> | null, ...children: Child[]): SVGElement {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  bindProps(node, attrs);
  for (const c of children) append(node, c);
  return node;
}

export function frag(...children: Child[]): DocumentFragment {
  const f = document.createDocumentFragment();
  for (const c of children) append(f, c);
  return f;
}

export function clear(node: Node): void {
  while (node.firstChild) node.removeChild(node.firstChild);
}

export function into<T extends Node>(node: T, ...children: Child[]): T {
  clear(node);
  for (const c of children) append(node, c);
  return node;
}

export function show(cond: Fn<any>, render: () => Node): Node {
  const holder = el("span", { style: "display:contents" });
  let current: Node | null = null;
  createEffect(() => {
    const on = !!cond();
    if (on && !current) {
      current = render();
      holder.appendChild(current);
    } else if (!on && current) {
      (current as ChildNode).remove();
      current = null;
    }
  });
  return holder;
}

export function list<T>(items: Fn<T[]>, key: (item: T, index: number) => string, render: (item: T, index: number) => Node): HTMLElement {
  const holder = el("span", { style: "display:contents" });
  let lastKey = "";
  createEffect(() => {
    const arr = items();
    const k = arr.map((x, i) => key(x, i)).join("\u0001");
    if (k === lastKey) return;
    lastKey = k;
    clear(holder);
    arr.forEach((item, i) => holder.appendChild(render(item, i)));
  });
  return holder;
}

export function nowMs(): number { return Date.now(); }

export function timeAgo(sec: number): string {
  if (!sec) return "";
  // Store timestamps are milliseconds; accept seconds from older callers too.
  const ms = sec > 1e12 ? sec : sec > 1e10 ? sec : sec * 1000;
  const s = (Date.now() - ms) / 1000;
  if (isZh()) {
    if (s < 60) return "刚刚";
    if (s < 3600) return `${Math.floor(s / 60)} 分钟前`;
    if (s < 86400) return `${Math.floor(s / 3600)} 小时前`;
    return `${Math.floor(s / 86400)} 天前`;
  }
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}
