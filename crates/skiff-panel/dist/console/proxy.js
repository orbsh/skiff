// The proxy view — ns 20's per-domain proxy rules. Governed through `/proxy_list` /
// `/proxy_set` / `/proxy_delete`. A rule matches a host (`*`/empty = all, suffix like
// `example.com`, or `/regex/`) and sends it to a proxy (`host:port` or
// `http://`/`socks5://host:port`). The browser compiles enabled rules into one PAC
// script, so changes apply without restarting. `browserProxy` in settings is the
// fallback only while no rules exist.
import { el, show, list, txt, createSignal, createEffect, timeAgo } from "./dom.js";
export function mount(scope) {
    const [rows, setRows] = createSignal([]);
    const [err, setErr] = createSignal("");
    const [open, setOpen] = createSignal(false);
    const [seq, setSeq] = createSignal(0);
    let draft = { name: "", fresh: false, domain: "*", proxy: "" };
    let pullAt = 0;
    const pull = () => {
        if (pullAt)
            clearTimeout(pullAt);
        pullAt = setTimeout(() => {
            pullAt = 0;
            scope.request("/proxy_list", {}).then((r) => {
                setRows(Array.isArray(r?.proxies) ? r.proxies : []);
                setErr("");
            }, (e) => setErr(String(e?.message ?? e)));
        }, 150);
    };
    createEffect(() => {
        seq();
        pull();
    });
    scope.onResync(() => pull());
    const post = (path, body) => {
        scope.verb(path, body).then(() => setErr(""), (e) => setErr(String(e?.message ?? e))).finally(() => setSeq((g) => g + 1));
    };
    const toggle = (p) => {
        post("/proxy_set", { name: p.name, enabled: p.enabled === 1 ? 0 : 1 });
    };
    const remove = (p) => {
        if (window.confirm(`delete proxy rule ${JSON.stringify(p.name)}?`)) {
            post("/proxy_delete", { name: p.name });
        }
    };
    const edit = (p) => {
        draft = {
            name: p.name,
            fresh: false,
            domain: p.domain || "*",
            proxy: p.proxy || "",
        };
        setOpen(true);
    };
    const newProxy = () => {
        draft = { name: "", fresh: true, domain: "*", proxy: "" };
        setOpen(true);
    };
    const save = () => {
        const d = { ...draft };
        const name = d.name.trim();
        const proxy = d.proxy.trim();
        if (!name || !proxy) {
            setErr("a proxy rule needs a name and a proxy address");
            return;
        }
        post("/proxy_set", {
            name,
            domain: d.domain,
            proxy,
        });
        setOpen(false);
    };
    const input = (placeholder, value, set) => el("input", {
        class: "hk-in",
        type: "text",
        placeholder,
        value,
        onInput: (ev) => set(ev.target.value),
    });
    const editor = () => {
        const d = draft;
        const nameField = d.fresh
            ? input("name", d.name, (v) => { draft.name = v; })
            : el("span", { class: "hk-name", title: "the upsert identity" }, d.name);
        return el("div", { class: "hk-edit" }, el("div", { class: "hk-f" }, nameField), el("div", { class: "hk-f" }, input("domain: * or empty = all, suffix example.com, or /regex/", d.domain, (v) => { draft.domain = v; })), el("div", { class: "hk-f" }, input("proxy: host:port, or http:// / socks5:// host:port", d.proxy, (v) => { draft.proxy = v; })), el("div", { class: "hk-f" }, el("button", { class: "b", onClick: save }, "save"), el("button", { class: "b", onClick: () => setOpen(false) }, "cancel")));
    };
    const row = (p) => {
        const on = p.enabled === 1;
        return el("div", { class: "ncard hk" }, el("div", { class: "row1" }, el("button", {
            class: on ? "b hk-on" : "b",
            title: "enabled: compiled into the browser proxy rules",
            onClick: () => toggle(p),
        }, on ? "on" : "off"), el("span", { class: "hk-name" }, p.name), el("span", { class: "hk-match", title: p.domain || "*" }, (p.domain || "*").trim() || "*"), el("span", { class: "hk-match", title: p.proxy }, p.proxy), el("span", { class: "meta" }, timeAgo(p.updated_at || 0)), el("span", { class: "spacer" }), el("button", { class: "b", onClick: () => edit(p) }, "edit"), el("button", { class: "act del", title: "Delete", onClick: () => remove(p) }, "🗑")));
    };
    const root = el("div", { class: "hks col" }, el("header", { class: "hdr" }, el("span", { class: "count" }, txt(() => `proxy rules (${rows().length}) · * = all traffic`)), el("button", { class: "b", onClick: newProxy }, "＋ new proxy")), el("main", { class: "tree" }, show(() => err() !== "", () => el("div", { class: "err" }, txt(err))), show(() => open(), () => editor()), show(() => rows().length > 0, () => list(() => rows(), (p) => [p.id, p.enabled, p.updated_at, p.domain, p.proxy].join("\u0002"), (p) => row(p)))));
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
