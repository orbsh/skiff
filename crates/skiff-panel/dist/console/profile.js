// The page profiles view — per-page format rules (ns 19): theme, style and text size
// for matching markdown documents. Governed through `/profile_list` / `/profile_set` /
// `/profile_delete`. A rule uses the shared condition shape: `domain` (`*`/empty = all;
// suffix like `example.com`; or `/regex/`), optional `selector` and optional `text`.
import { el, show, list, txt, createSignal, createEffect, timeAgo } from "./dom.js";
const PROFILE_THEMES = [
    ["anthropic", "Anthropic beige"],
    ["gruvbox-light", "Gruvbox Light"],
    ["gruvbox-dark", "Gruvbox Dark"],
    ["flexoki-light", "Flexoki Light"],
    ["github-light", "GitHub Light"],
    ["solarized-light", "Solarized Light"],
    ["tokyo-night", "Tokyo Night"],
    ["dracula", "Dracula"],
];
const PROFILE_STYLES = [
    ["web", "Web"],
    ["serif", "Serif"],
    ["compact", "Compact"],
    ["mono", "Mono"],
];
function profileSummary(p) {
    const parts = [
        `${p.theme || "anthropic"} · ${p.style || "web"} · ${p.font_size ? `${p.font_size}px` : "default size"}`,
    ];
    if (p.margin)
        parts.push(`margin ${p.margin}px`);
    if (p.generate_md)
        parts.push("generate md");
    return parts.join(" · ");
}
function ruleSummary(p) {
    const parts = [];
    parts.push((p.domain || "*").trim() || "*");
    if (p.selector)
        parts.push(`sel ${p.selector}`);
    if (p.text)
        parts.push(`txt ${p.text}`);
    return parts.join(" · ");
}
export function mount(scope) {
    const [rows, setRows] = createSignal([]);
    const [err, setErr] = createSignal("");
    const [open, setOpen] = createSignal(false);
    const [seq, setSeq] = createSignal(0);
    let draft = {
        name: "",
        fresh: false,
        domain: "",
        selector: "",
        text: "",
        theme: "anthropic",
        style: "web",
        font_size: "",
        margin: "",
        generate_md: false,
    };
    let pullAt = 0;
    const pull = () => {
        if (pullAt)
            clearTimeout(pullAt);
        pullAt = setTimeout(() => {
            pullAt = 0;
            scope.request("/profile_list", {}).then((r) => {
                setRows(Array.isArray(r?.profiles) ? r.profiles : []);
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
        post("/profile_set", { name: p.name, enabled: p.enabled === 1 ? 0 : 1 });
    };
    const remove = (p) => {
        if (window.confirm(`delete profile ${JSON.stringify(p.name)}?`)) {
            post("/profile_delete", { name: p.name });
        }
    };
    const edit = (p) => {
        draft = {
            name: p.name,
            fresh: false,
            domain: p.domain || "",
            selector: p.selector || "",
            text: p.text || "",
            theme: p.theme || "anthropic",
            style: p.style || "web",
            font_size: p.font_size ? String(p.font_size) : "",
            margin: p.margin ? String(p.margin) : "",
            generate_md: p.generate_md === 1,
        };
        setOpen(true);
    };
    const newProfile = () => {
        draft = {
            name: "",
            fresh: true,
            domain: "",
            selector: "",
            text: "",
            theme: "anthropic",
            style: "web",
            font_size: "",
            margin: "",
            generate_md: false,
        };
        setOpen(true);
    };
    const save = () => {
        const d = { ...draft };
        const name = d.name.trim();
        if (!name) {
            setErr("a profile needs a name");
            return;
        }
        const size = d.font_size.trim() === "" ? 0 : Number(d.font_size);
        if (!Number.isFinite(size) || size < 0 || size > 48 || !Number.isInteger(size)) {
            setErr("font size must be 0 (inherit) or 1..48");
            return;
        }
        const margin = d.margin.trim() === "" ? 0 : Number(d.margin);
        if (!Number.isFinite(margin) || margin < 0 || margin > 480 || !Number.isInteger(margin)) {
            setErr("left/right margin must be 0 (built-in gutter) or 1..480 px");
            return;
        }
        post("/profile_set", {
            name,
            domain: d.domain,
            selector: d.selector,
            text: d.text,
            theme: d.theme,
            style: d.style,
            font_size: size,
            margin,
            generate_md: d.generate_md ? 1 : 0,
        });
        setOpen(false);
    };
    const select = (options, value, set) => el("select", {
        class: "hk-in",
        onChange: (ev) => set(ev.target.value),
    }, ...options.map(([id, label]) => el("option", { value: id, selected: id === value ? "selected" : undefined }, label)));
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
        return el("div", { class: "hk-edit pf-edit" }, el("div", { class: "hk-f" }, nameField), el("div", { class: "hk-f" }, input("domain: * or empty = all, suffix example.com, or /regex/", d.domain, (v) => { draft.domain = v; })), el("div", { class: "hk-f" }, input("selector: optional CSS selector (existence; with text, matches its node text)", d.selector, (v) => { draft.selector = v; })), el("div", { class: "hk-f" }, el("span", { class: "pf-lbl" }, "text: optional literal or /regex/ (page text, or the selector's node text)"), input("text: optional literal or /regex/", d.text, (v) => { draft.text = v; })), el("div", { class: "pf-group" }, "Markdown"), el("div", { class: "hk-f" }, el("span", { class: "pf-lbl" }, "theme"), select(PROFILE_THEMES, d.theme, (v) => { draft.theme = v; }), el("span", { class: "pf-lbl" }, "style"), select(PROFILE_STYLES, d.style, (v) => { draft.style = v; })), el("div", { class: "hk-f" }, el("span", { class: "pf-lbl" }, "text size px (empty = inherit)"), input("16", d.font_size, (v) => { draft.font_size = v; }), el("span", { class: "pf-lbl" }, "left/right margin px (empty = built-in gutter)"), input("0", d.margin, (v) => { draft.margin = v; })), el("div", { class: "hk-f" }, el("label", { class: "pf-check", title: "when a matching page is opened/captured, write pages/<id>/index.md" }, el("input", {
            type: "checkbox",
            checked: d.generate_md ? "checked" : undefined,
            onChange: (ev) => { draft.generate_md = ev.target.checked; },
        }), el("span", { class: "pf-lbl" }, "generate markdown when a matching page is captured"))), el("div", { class: "hk-f" }, el("button", { class: "b", onClick: save }, "save"), el("button", { class: "b", onClick: () => setOpen(false) }, "cancel")));
    };
    const row = (p) => {
        const on = p.enabled === 1;
        return el("div", { class: "ncard hk" }, el("div", { class: "row1" }, el("button", {
            class: on ? "b hk-on" : "b",
            title: "enabled: applied to matching markdown documents",
            onClick: () => toggle(p),
        }, on ? "on" : "off"), el("span", { class: "hk-name" }, p.name), el("span", { class: "hk-match", title: ruleSummary(p) }, ruleSummary(p)), el("span", { class: "hk-match" }, profileSummary(p)), el("span", { class: "meta" }, timeAgo(p.updated_at || 0)), el("span", { class: "spacer" }), el("button", { class: "b", onClick: () => edit(p) }, "edit"), el("button", { class: "act del", title: "Delete", onClick: () => remove(p) }, "🗑")));
    };
    const root = el("div", { class: "hks col" }, el("header", { class: "hdr" }, el("span", { class: "count" }, txt(() => `页面级配置 · page profiles (${rows().length})`)), el("button", { class: "b", onClick: newProfile }, "＋ new profile")), el("main", { class: "tree" }, show(() => err() !== "", () => el("div", { class: "err" }, txt(err))), show(() => open(), () => editor()), show(() => rows().length > 0, () => list(() => rows(), (p) => [
        p.id,
        p.enabled,
        p.updated_at,
        p.domain,
        p.selector,
        p.text,
        p.theme,
        p.style,
        p.font_size,
    ].join("\u0002"), (p) => row(p)))));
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
