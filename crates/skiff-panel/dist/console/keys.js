// Keyboard shortcuts — the effective keymap, kept apart from the general settings page.
//
// The table is served by the daemon (`/keymap`): `skiff-keys` defaults with the store's
// `keybindings` overrides folded in. Clicking a key and pressing the new combination writes one
// `keybindings` row (key -> action); one click on restore drops that override row and restores
// the defaults.
import { createRoot, createSignal, el, txt, show, list } from "./dom.js";
const VIEW = "keys";
function keySpec(ev) {
    if (ev.ctrlKey || ev.metaKey)
        return null;
    let key = ev.key;
    if (key === "Shift" || key === "Alt" || key === "Control" || key === "Meta")
        return null;
    if (key === " ")
        key = "Space";
    if (key !== "Space" && Array.from(key).length !== 1)
        return null;
    if (ev.altKey)
        return `Alt+${key.toLowerCase()}`;
    return key;
}
function sameKeys(a, b) {
    if (a.length !== b.length)
        return false;
    for (let i = 0; i < a.length; i++)
        if (a[i] !== b[i])
            return false;
    return true;
}
export function mount(scope) {
    const [rows, setRows] = createSignal([]);
    const [overrides, setOverrides] = createSignal({});
    const [err, setErr] = createSignal("");
    let live = true;
    let timer = 0;
    let loadSeq = 0;
    async function pull() {
        const my = ++loadSeq;
        try {
            const k = await scope.request("/keymap", {});
            if (!live || my !== loadSeq)
                return;
            setRows(Array.isArray(k?.bindings) ? k.bindings : []);
            const ov = k?.overrides;
            setOverrides(ov && typeof ov === "object" && !Array.isArray(ov) ? { ...ov } : {});
            setErr("");
        }
        catch (e) {
            if (!live || my !== loadSeq)
                return;
            setErr(e?.message ? String(e.message) : String(e));
        }
    }
    // A burst of events is one reason to re-read, not N of them.
    function schedulePull(ms) {
        if (timer)
            clearTimeout(timer);
        timer = setTimeout(() => {
            timer = 0;
            if (live)
                void pull();
        }, ms);
    }
    async function post(path, body) {
        try {
            await scope.verb(path, body);
            if (live)
                setErr("");
        }
        catch (e) {
            if (live)
                setErr(e?.message ? String(e.message) : String(e));
        }
        // A write changes either the effective keys or the overrides; one re-read shows both.
        if (live)
            schedulePull(100);
    }
    function keyRow(row) {
        const [arming, setArming] = createSignal(false);
        const action = String(row?.action ?? "");
        const keysNow = Array.isArray(row?.keys) ? row.keys.map(String) : [];
        const defaults = Array.isArray(row?.default) ? row.default.map(String) : [];
        const changed = !sameKeys(keysNow, defaults);
        const defaultsText = defaults.join(" / ");
        const label = String(row?.label ?? "");
        const help = String(row?.help ?? "");
        const keysText = keysNow.join(" / ");
        const button = el("button", {
            class: () => (arming() ? "keys-key arming" : "keys-key"),
            title: `default: ${defaultsText} — click and press a new key (Esc cancels)`,
            onClick: () => setArming(!arming()),
            onKeydown: (ev) => {
                if (!arming())
                    return;
                ev.preventDefault();
                ev.stopPropagation();
                if (ev.key === "Escape") {
                    setArming(false);
                    return;
                }
                const spec = keySpec(ev);
                if (!spec)
                    return;
                const map = { ...overrides() };
                for (const k of Object.keys(map)) {
                    if (map[k] === action)
                        delete map[k];
                }
                map[spec] = action;
                // serde_json's map is sorted; keep the written override deterministic too.
                const sorted = {};
                for (const k of Object.keys(map).sort())
                    sorted[k] = map[k];
                void post("/setting_set", { key: "keybindings", value: JSON.stringify(sorted) });
                setArming(false);
            },
        }, txt(() => (arming() ? "press a key…" : keysText)));
        return el("div", { class: changed ? "keys-row changed" : "keys-row" }, button, el("span", { class: "keys-label" }, label), el("span", { class: "keys-help" }, help));
    }
    function sections() {
        const out = [];
        for (const r of rows()) {
            const group = String(r?.group ?? "");
            const found = out.find(([g]) => g === group);
            if (found)
                found[1].push(r);
            else
                out.push([group, [r]]);
        }
        return out;
    }
    let destroy = () => { };
    let root;
    createRoot((dispose) => {
        root = el("div", { class: "keys-wrap" }, el("div", { class: "keys-head" }, el("span", { class: "keys-title" }, "keyboard shortcuts"), el("button", {
            class: "keys-reset",
            title: "restore every binding to the default keymap",
            onClick: () => {
                void post("/setting_reset", { key: "keybindings" });
            },
        }, "restore defaults")), show(() => !!err(), () => el("div", { class: "hk-err" }, txt(err))), list(() => sections(), ([g, rs]) => JSON.stringify([g, rs[0]?.action ?? ""]), ([group, rs]) => el("section", { class: "keys-sec" }, el("h3", null, group), rs.map((r) => keyRow(r)))), el("div", { class: "keys-foot" }, "Click a key and press the new combination. Changes are saved immediately; restore defaults drops the keybindings override."));
        destroy = () => {
            live = false;
            if (timer) {
                clearTimeout(timer);
                timer = 0;
            }
            dispose();
        };
    });
    scope.onResync(() => {
        if (live)
            schedulePull(100);
    });
    void pull();
    return { el: root, destroy };
}
