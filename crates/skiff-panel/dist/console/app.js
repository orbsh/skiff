// Console shell: the one `.panel`, the surface switch (published to the rail as
// `__skiff_sections` / `window.__skiff_set_view`), and the initial config read.
import { el } from "./dom.js";
import { makeScope, installPush, loadInitialConfig, configNow, request } from "./api.js";
import { setUiLanguage } from "./i18n.js";
import * as index from "./index.js";
import * as tag from "./tag.js";
import * as event from "./event.js";
import * as extractor from "./extractor.js";
import * as adblock from "./adblock.js";
import * as modifier from "./modifier.js";
import * as profile from "./profile.js";
import * as proxy from "./proxy.js";
import * as hook from "./hook.js";
import * as setting from "./setting.js";
import * as about from "./about.js";
const BANDS = ["index", "tag", "event", "extractor", "adblock", "modifier", "profile", "proxy", "hook", "setting", "about"];
// The console chip alternates the console's page background and card/popover background per
// surface instead of giving each surface its own colour. The theme owns both colours; the shipped
// defaults stand in only when the config read failed.
const DEFAULT_ZEBRA = ["oklch(0.956 0.055 96.2)", "oklch(0.922 0.055 92.5)"];
const sectionList = () => {
    const cfg = configNow();
    const bg = typeof cfg.consoleBg === "string" && cfg.consoleBg ? cfg.consoleBg : DEFAULT_ZEBRA[0];
    const panel = typeof cfg.consolePanel === "string" && cfg.consolePanel ? cfg.consolePanel : DEFAULT_ZEBRA[1];
    const tones = [bg, panel];
    return BANDS.map((name, i) => ({ name, colour: tones[i % 2] }));
};
const MODULES = {
    index, tag, event, extractor, adblock, modifier, profile, proxy, hook, setting, about,
};
async function main() {
    installPush();
    await loadInitialConfig();
    let currentLang = setUiLanguage(configNow().uiLanguage);
    const panel = el("div", { class: "panel", style: `--indent: ${Number(configNow().indent) || 1.4}em` });
    document.body.appendChild(panel);
    const rootScope = makeScope();
    let currentName = "index";
    let currentView = null;
    let currentScope = null;
    const publish = (name) => {
        window.__skiff_view = name;
        const sections = sectionList();
        window.__skiff_sections = sections;
        const poke = window.__skiff_rail_poke;
        if (typeof poke === "function") {
            try {
                poke();
            }
            catch { /* rail not installed yet */ }
        }
        void request("/sections", { sections, view: name }).catch(() => { });
    };
    rootScope.onConfig((patch) => {
        if (patch.indent != null)
            panel.style.setProperty("--indent", `${Number(patch.indent) || 1.4}em`);
        if (patch.consoleBg !== undefined || patch.consolePanel !== undefined)
            publish(currentName);
        const nextLang = configNow().uiLanguage;
        if (nextLang && nextLang !== currentLang) {
            currentLang = setUiLanguage(nextLang);
            // Labels are built into the DOM; remounting the current surface rebuilds it in the new
            // language instead of leaving a half-translated screen.
            show(currentName);
        }
    });
    const show = (name) => {
        const mod = MODULES[name];
        if (!mod)
            return;
        if (currentView?.destroy) {
            try {
                currentView.destroy();
            }
            catch (e) {
                console.warn(e);
            }
        }
        currentScope?.close();
        currentView = null;
        currentScope = null;
        for (const child of [...panel.children]) {
            if (!child.dataset?.chrome)
                child.remove();
        }
        currentName = name;
        publish(name);
        const scope = makeScope();
        currentScope = scope;
        let view;
        try {
            view = mod.mount(scope);
        }
        catch (e) {
            view = { el: el("div", { class: "err" }, `failed to mount ${name}: ${e?.message || e}`) };
            console.warn(e);
        }
        currentView = view;
        if (view.full) {
            panel.appendChild(view.el);
        }
        else {
            const col = el("div", { class: "col" }, el("main", { class: "tree" }, view.el));
            panel.appendChild(col);
        }
        panel.dataset.view = name;
    };
    window.__skiff_set_view = (name) => {
        if (typeof name !== "string" || !MODULES[name])
            return;
        if (name !== currentName)
            show(name);
        // The browser calls this on every return to the console tab (`a`), including when the page
        // surface is already current; let the view restore its scroll position and active row.
        try {
            window.dispatchEvent(new Event("skiff-console-shown"));
        }
        catch { /* no window */ }
    };
    window.__skiff_sections = sectionList();
    window.__skiff_view = currentName;
    publish("index");
    show("index");
}
main().catch((e) => {
    console.error(e);
    const out = document.createElement("pre");
    out.style.cssText = "color:#b00;padding:16px;white-space:pre-wrap";
    out.textContent = `console failed to start: ${e?.stack || e}`;
    document.body.appendChild(out);
});
