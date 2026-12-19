// The hooks view — ns 9's rule set, governed through the same three verbs the CLI uses
// (no second channel: a hook write is a `/hook_set` or `/hook_delete` POST, exactly like
// `mudra hook set|rm`).
//
// Refresh is the view's own: a hook write moves nothing in the page tree, so every
// mutation here bumps a local generation counter that re-reads the list. The shared
// resync is read as well — that is what surfaces a hook edited from the CLI in an
// already-open panel.
//
// Boundary, stated where the buttons are: disable and delete stop FUTURE documents. Code
// already running in a live page cannot be recalled — the page re-arms from the current
// set on reload.
import { el, show, list, txt, createSignal, createEffect, timeAgo } from "./dom.js";
export function mount(scope) {
    const [rows, setRows] = createSignal([]);
    const [err, setErr] = createSignal("");
    const [open, setOpen] = createSignal(false);
    const [seq, setSeq] = createSignal(0);
    let draft = { name: "", fresh: false, matches: "", code: "" };
    // One pull per burst, not one per hint: the slot is this view's own, so a hint
    // arriving 150ms after the last one moves the pull instead of stacking a second
    // round trip behind it.
    let pullAt = 0;
    const pull = () => {
        if (pullAt)
            clearTimeout(pullAt);
        pullAt = setTimeout(() => {
            pullAt = 0;
            scope.request("/hook_list", {}).then((r) => {
                setRows(Array.isArray(r?.hooks) ? r.hooks : []);
                setErr("");
            }, (e) => setErr(String(e?.message ?? e)));
        }, 150);
    };
    // the mount is the entry read, `seq` re-reads after our own writes, and the shared
    // resync catches writes made outside the panel
    createEffect(() => {
        seq();
        pull();
    });
    scope.onResync(() => pull());
    // one write path for every mutation: post the verb, then re-read. A failed write
    // re-reads too — the list shows the truth, the error line shows the reason (error
    // passthrough, no swallowed messages).
    const post = (path, body) => {
        scope.verb(path, body).then(() => setErr(""), (e) => setErr(String(e?.message ?? e))).finally(() => setSeq((g) => g + 1));
    };
    const toggle = (h) => {
        post("/hook_set", { name: h.name, enabled: h.enabled === 1 ? 0 : 1 });
    };
    const remove = (h) => {
        if (window.confirm(`delete hook ${JSON.stringify(h.name)}?`)) {
            post("/hook_delete", { name: h.name });
        }
    };
    const edit = (h) => {
        draft = { name: h.name, fresh: false, matches: h.matches, code: h.code };
        setOpen(true);
    };
    const newHook = () => {
        draft = { name: "", fresh: true, matches: "", code: "" };
        setOpen(true);
    };
    const save = () => {
        const d = { ...draft };
        const name = d.name.trim();
        if (!name || !d.code.trim()) {
            setErr("a hook needs a name and code");
            return;
        }
        // `matches` and `code` are always sent (an emptied field must mean "every page" /
        // "empty body", not "keep the old one"); `enabled` is left out so a save never
        // flips the switch
        post("/hook_set", { name, matches: d.matches, code: d.code });
        setOpen(false);
    };
    // the editor is rebuilt every time it opens, so the plain field values below are
    // read from the draft exactly then — an uncontrolled form by construction
    const editor = () => {
        const d = draft;
        const nameField = d.fresh
            ? el("input", {
                class: "hk-in",
                type: "text",
                placeholder: "name",
                value: d.name,
                onInput: (ev) => {
                    draft.name = ev.target.value;
                },
            })
            : el("span", { class: "hk-name", title: "the upsert identity" }, d.name);
        return el("div", { class: "hk-edit" }, el("div", { class: "hk-f" }, nameField), el("div", { class: "hk-f" }, el("input", {
            class: "hk-in",
            type: "text",
            placeholder: "matches: comma-separated URL substrings — the fallback when the script has no @match block",
            value: d.matches,
            onInput: (ev) => {
                draft.matches = ev.target.value;
            },
        })), el("div", { class: "hk-f" }, el("textarea", {
            class: "hk-code-in",
            spellcheck: "false",
            placeholder: "code — a Greasemonkey-style script (==UserScript== block wins over `matches`)",
            onInput: (ev) => {
                draft.code = ev.target.value;
            },
        }, d.code)), el("div", { class: "hk-f" }, el("button", { class: "b", onClick: save }, "save"), el("button", { class: "b", onClick: () => setOpen(false) }, "cancel")));
    };
    const hookRow = (h) => {
        const on = h.enabled === 1;
        const code = h.code || "";
        const preview = (code.split("\n")[0] || "").trim();
        // effective, not the column: a userscript's `@match` block is what it listens to
        const matches = (h.scope || "").trim() === "" ? h.matches : h.scope;
        return el("div", { class: "ncard hk" }, el("div", { class: "row1" }, el("button", {
            class: on ? "b hk-on" : "b",
            title: "enabled: injected into matching pages (disable stops future documents only)",
            onClick: () => toggle(h),
        }, on ? "on" : "off"), el("span", { class: "hk-name" }, h.name), el("span", { class: "hk-match" }, matches), el("span", { class: "meta" }, timeAgo(h.updated_at || 0)), el("span", { class: "spacer" }), el("button", { class: "b", onClick: () => edit(h) }, "edit"), el("button", { class: "act del", title: "Delete", onClick: () => remove(h) }, "🗑")), el("div", { class: "hk-code", title: code }, preview));
    };
    const root = el("div", { class: "hks col" }, el("header", { class: "hdr" }, el("span", { class: "count" }, txt(() => `${rows().length} hooks`)), el("button", { class: "b", onClick: newHook }, "＋ new hook")), el("main", { class: "tree" }, show(() => err() !== "", () => el("div", { class: "err" }, txt(err))), show(() => open(), () => editor()), show(() => rows().length > 0, () => list(() => rows(), (h) => [h.id, h.enabled, h.updated_at, h.matches, h.code].join("\u0002"), (h) => hookRow(h)))));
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
