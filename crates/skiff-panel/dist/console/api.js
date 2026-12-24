// The console's one link to skiffd: `__skiff_request` in index.html, promise-per-call over the
// renderer's CEF message channel. Push frames (`__skiff_delta`, `__skiff_config`,
// `__skiff_set_active`) land as plain globals the browser process calls on this page.
import { createSignal } from "./dom.js";
const READ_VERBS = new Set([
    "/config", "/forest", "/ctx_pages", "/keymap", "/events", "/modifier_list", "/profile_list",
    "/proxy_list", "/hook_list",
    "/adblock_list", "/extract_rule_ls", "/setting_ls", "/sections", "/chrome_changed",
    "/active_page", "/page_get", "/page_self", "/windows", "/session", "/status",
    "/host_tabs", "/host_status", "/rail_state", "/ctx_sections",
]);
const resyncListeners = new Set();
const configListeners = new Set();
const deltaListeners = new Set();
let storedConfig = {};
export const activePage = createSignal(null);
export function configNow() {
    return storedConfig;
}
const THEME_VARS = {
    consoleBg: "--bg",
    consoleFg: "--fg",
    consolePanel: "--panel",
    consoleChip: "--chip",
    consoleLine: "--line",
    consoleMuted: "--muted",
};
export function applyTheme(patch) {
    const root = document.documentElement;
    for (const [key, v] of Object.entries(patch)) {
        const variable = THEME_VARS[key];
        if (!variable)
            continue;
        if (typeof v === "string" && v.length)
            root.style.setProperty(variable, v);
        else if (v === null)
            root.style.removeProperty(variable);
    }
}
function rememberConfig(answer) {
    const cfg = answer?.config;
    if (cfg && typeof cfg === "object") {
        storedConfig = { ...cfg };
        applyTheme(storedConfig);
    }
}
function emitResync() {
    for (const fn of [...resyncListeners])
        fn();
}
function emitConfig(patch) {
    if (!patch || typeof patch !== "object")
        return;
    storedConfig = { ...storedConfig, ...patch };
    applyTheme(patch);
    for (const fn of [...configListeners])
        fn(patch);
}
function emitDelta(d) {
    for (const fn of [...deltaListeners])
        fn(d);
}
async function request(verb, args = {}) {
    const body = args && typeof args === "object" && !Array.isArray(args) ? { ...args } : { args };
    body.verb = verb;
    const invoke = window.__skiff_request;
    if (typeof invoke !== "function")
        throw new Error(`${verb}: skiff bridge missing`);
    let reply;
    try {
        reply = await invoke(JSON.stringify(body));
    }
    catch (e) {
        throw new Error(`${verb}: ${e?.message || e}`);
    }
    let value;
    try {
        value = JSON.parse(reply || "{}");
    }
    catch (e) {
        throw new Error(`${verb}: decode: ${e?.message || e}`);
    }
    if (value?.ok === false)
        throw new Error(`${verb}: ${value.err || "unknown"}`);
    return value;
}
async function refreshConfig() {
    try {
        const answer = await request("/config", {});
        const next = answer?.config;
        if (!next || typeof next !== "object")
            return;
        const patch = {};
        for (const [k, v] of Object.entries(next)) {
            if (storedConfig[k] !== v)
                patch[k] = v;
        }
        storedConfig = { ...next };
        applyTheme(next);
        if (Object.keys(patch).length) {
            for (const fn of [...configListeners])
                fn(patch);
        }
    }
    catch {
        // config is a convenience; a failed re-read must not break a write's answer
    }
}
async function verb(path, body = {}) {
    const answer = await request(path, body);
    if (path === "/config")
        rememberConfig(answer);
    if (!READ_VERBS.has(path)) {
        emitResync();
        await refreshConfig();
    }
}
export function makeScope() {
    const resync = new Set();
    const configs = new Set();
    const deltas = new Set();
    const onResync = (fn) => { resync.add(fn); resyncListeners.add(fn); };
    const onConfig = (fn) => { configs.add(fn); configListeners.add(fn); };
    const onDelta = (fn) => { deltas.add(fn); deltaListeners.add(fn); };
    return {
        request,
        verb,
        onResync,
        onConfig,
        onDelta,
        config: () => storedConfig,
        close() {
            for (const f of resync)
                resyncListeners.delete(f);
            for (const f of configs)
                configListeners.delete(f);
            for (const f of deltas)
                deltaListeners.delete(f);
        },
    };
}
export function installPush() {
    window.__skiff_delta = (d) => emitDelta(d || {});
    window.__skiff_config = (patch) => emitConfig(patch || {});
    window.__skiff_set_active = (id) => {
        const next = Number(id) || 0;
        activePage[1](next ? next : null);
    };
    void request("/active_page", {}).then((v) => {
        const id = Number(v?.page_id) || 0;
        if (id)
            activePage[1](id);
    }).catch(() => { });
}
export async function loadInitialConfig() {
    try {
        rememberConfig(await request("/config", {}));
    }
    catch {
        // defaults stay; the page still renders
    }
}
export { request };
