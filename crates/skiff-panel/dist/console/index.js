// The index surface: the page tree with its header, rows, rank fuses, tag capsules and pickers.
// This is the console's main view (a solid-port of lib.rs's page tree on the same DOM helper
// contract as the other surfaces).
import { el, svg, clear, timeAgo, createEffect, createRoot } from "./dom.js";
import { activePage } from "./api.js";
import { rankFuse, capsule, plusSvg, pickerRows, openTagPicker } from "./components.js";
import { markGlyph, pinGlyph, commentGlyph } from "./widgets.js";
const PAGE_BATCH = 30;
const STORE_KEY = "skiff.console.ui";
const SCROLL_KEY = "skiff.console.page.scroll";
// Survives the index surface unmounting and remounting (app switches surfaces) and page reloads via
// sessionStorage; a hidden CEF tab that resets its scroller to 0 must not erase the reader's place.
let rememberedScroll = null;
function stamp(ms) {
    const d = new Date(ms);
    const p = (n) => String(n).padStart(2, "0");
    return `${p(d.getHours())}:${p(d.getMinutes())}`;
}
function isBrief(url) {
    return typeof url === "string" && url.startsWith("skiff://") && url.includes("brief");
}
/// Does a keydown event carry the `spec` shortcut? Mirrors skiff-keys::parse_key: optional
/// Alt+/Shift+ prefixes, one ASCII char (or Space); a Shift on a letter becomes the uppercase glyph.
function matchesKeySpec(ev, spec) {
    if (ev.ctrlKey || ev.metaKey)
        return false;
    let rest = String(spec || "").trim();
    if (!rest)
        return false;
    let alt = false;
    let shift = false;
    for (;;) {
        if (rest.startsWith("Alt+")) {
            alt = true;
            rest = rest.slice(4);
        }
        else if (rest.startsWith("Shift+")) {
            shift = true;
            rest = rest.slice(6);
        }
        else
            break;
    }
    let ch = rest === "Space" || rest === "space" || rest === "SPC" || rest === " " ? " " : rest;
    if (Array.from(ch).length !== 1)
        return false;
    if (shift && /^[a-z]$/.test(ch))
        ch = ch.toUpperCase();
    if (ev.altKey !== alt)
        return false;
    const key = ev.key === " " ? " " : ev.key;
    return key === ch;
}
export function mount(scope) {
    const saved = (() => {
        try {
            return JSON.parse(localStorage.getItem(STORE_KEY) || "{}");
        }
        catch {
            return {};
        }
    })();
    let pages = [];
    let roots = [];
    let hidden = null;
    let byId = new Map();
    let filters = new Set(Array.isArray(saved.filters) ? saved.filters : []);
    let collapsed = new Set(Array.isArray(saved.collapsed) ? saved.collapsed : []);
    let sortBy = saved.sortBy || "recent";
    let sortDesc = saved.sortDesc !== false;
    let thrImp = Number(saved.thrImp) || 0;
    let thrUrg = Number(saved.thrUrg) || 0;
    let pageFilter = saved.pageFilter === "pin" ? "pin"
        : saved.pageFilter === "unread" || saved.unreadOnly ? "unread" : "all";
    let typeFilter = saved.typeFilter === "web" || saved.typeFilter === "rss" || saved.typeFilter === "ebook"
        ? saved.typeFilter : "all";
    let rowPad = Number(saved.rowPad) || 2;
    let qtext = "";
    let qrun = "";
    let searchNav = false;
    let searchSel = 0;
    let searchHits = [];
    let selectedHitId = 0;
    let searchTimer = 0;
    let loadSeq = 0;
    let pendingSearchNav = false;
    let renderedQuery = "";
    let searchNextSpec = "n";
    let searchPrevSpec = "p";
    let limit = PAGE_BATCH;
    let activeId = activePage[0]();
    let prevActiveId = activeId;
    // Every window's current page (one per window). The console's own active id arrives through the
    // signal above; the others ride `/windows` and `/windows_changed`, so the index can mark all of them.
    let activeIds = new Set();
    // Which window instance each live page is showing in: 0 = main, N = sidecar N. Pushed by the
    // daemon on every window report; a page without an entry is not in any window.
    let pageInstances = new Map();
    let thumbnails = false;
    let chipLeaf = true;
    let rowLeaf = true;
    let indent = 1.4;
    let lastListShape = "";
    let filterPicker = null;
    let pagePicker = null;
    let hoverTimer = 0;
    let shotEl = null;
    let logEl = null;
    let commentEl = null;
    let ctxMenu = null;
    let disposals = [];
    let userScrollAt = 0;
    let activeEnsureTimer = 0;
    let returnTimer = 0;
    let initialScrollDone = false;
    if (rememberedScroll == null) {
        try {
            rememberedScroll = Number(sessionStorage.getItem(SCROLL_KEY)) || 0;
        }
        catch {
            rememberedScroll = 0;
        }
    }
    const saveUi = () => {
        try {
            localStorage.setItem(STORE_KEY, JSON.stringify({
                filters: [...filters], collapsed: [...collapsed], sortBy, sortDesc, thrImp, thrUrg, pageFilter, typeFilter, rowPad,
            }));
        }
        catch { /* cache */ }
    };
    // ---- header / index search ----
    // `/` opens this compact filter over the index. Typing asks the daemon (`/ctx_pages { q }`,
    // debounced) for rows whose *title* contains every query token, and the list shows only those
    // hits. Enter opens/focuses the selected hit like `s` on an index row: `/tab_open { url, page_id }`
    // raises a live row or opens a closed one in the foreground. Tab/↓ leaves the input for the
    // results walk: n/p (config `search.next` / `search.prev`) move the selection, Enter opens it,
    // `/` or Esc returns to the input; Esc from typing clears and closes. While the input is being
    // edited n and p are ordinary characters.
    const searchBar = el("div", { class: "index-search", hidden: true });
    const searchCount = el("span", { class: "search-count" });
    const qInput = el("input", {
        class: "q", type: "text", placeholder: "filter titles — Tab/↓ selects, Enter opens",
        onInput: (e) => {
            qtext = e.target.value;
            pendingSearchNav = false;
            if (searchNav) {
                searchNav = false;
                searchBar.classList.remove("nav");
            }
            scheduleSearch();
        },
        onKeydown: (e) => {
            if (e.isComposing)
                return;
            if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                if (searchNav)
                    leaveSearchNav(true);
                else
                    cancelSearch();
                return;
            }
            if (searchNav) {
                if (matchesKeySpec(e, searchNextSpec)) {
                    e.preventDefault();
                    e.stopPropagation();
                    moveSearch(1);
                    return;
                }
                if (matchesKeySpec(e, searchPrevSpec)) {
                    e.preventDefault();
                    e.stopPropagation();
                    moveSearch(-1);
                    return;
                }
                if (e.key === "Tab") {
                    e.preventDefault();
                    e.stopPropagation();
                    moveSearch(e.shiftKey ? -1 : 1);
                    return;
                }
                if (e.key === "ArrowDown") {
                    e.preventDefault();
                    e.stopPropagation();
                    moveSearch(1);
                    return;
                }
                if (e.key === "ArrowUp") {
                    e.preventDefault();
                    e.stopPropagation();
                    moveSearch(-1);
                    return;
                }
                if (e.key === "Enter") {
                    e.preventDefault();
                    e.stopPropagation();
                    openSearchHit();
                    return;
                }
                if (e.key === "/") {
                    e.preventDefault();
                    e.stopPropagation();
                    leaveSearchNav(true);
                    return;
                }
                if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
                    // A printable key that is not a walk key goes back to editing the query.
                    leaveSearchNav(false);
                    return;
                }
                return;
            }
            if (e.key === "Enter") {
                e.preventDefault();
                e.stopPropagation();
                openSearchHit();
                return;
            }
            if (e.key === "Tab" || e.key === "ArrowDown") {
                e.preventDefault();
                e.stopPropagation();
                // The query may still be waiting for its debounce or for the daemon: commit it now and
                // enter the walk as soon as the hits for it are rendered, so the first Tab is never lost.
                if (searchTimer) {
                    window.clearTimeout(searchTimer);
                    searchTimer = 0;
                }
                const next = qtext.trim();
                if (!next)
                    return;
                if (next !== qrun) {
                    qrun = next;
                    searchSel = 0;
                    void loadPages();
                }
                if (renderedQuery === qrun && searchHits.length)
                    enterSearchNav();
                else
                    pendingSearchNav = true;
                return;
            }
        },
    });
    const applyCommittedSearch = () => {
        const next = qtext.trim();
        if (next === qrun)
            return;
        qrun = next;
        searchSel = 0;
        void loadPages();
    };
    const scheduleSearch = () => {
        if (searchTimer) {
            window.clearTimeout(searchTimer);
            searchTimer = 0;
        }
        if (!qtext.trim()) {
            applyCommittedSearch();
            return;
        }
        searchTimer = window.setTimeout(() => { searchTimer = 0; applyCommittedSearch(); }, 120);
    };
    const enterSearchNav = () => {
        if (!qrun || !searchHits.length)
            return;
        searchNav = true;
        searchBar.classList.add("nav");
        renderTree();
        scrollSelectedHit();
    };
    const leaveSearchNav = (selectInput) => {
        if (!searchNav)
            return;
        searchNav = false;
        searchBar.classList.remove("nav");
        renderTree();
        const input = qInput;
        input.focus();
        if (selectInput)
            input.select();
    };
    const moveSearch = (delta) => {
        if (!searchHits.length)
            return;
        searchNav = true;
        searchBar.classList.add("nav");
        searchSel = (searchSel + delta + searchHits.length) % searchHits.length;
        if (searchSel >= limit)
            limit = Math.min(flattenCount(), searchSel + PAGE_BATCH);
        renderTree();
        scrollSelectedHit();
    };
    const openSearchHit = () => {
        const p = searchHits[searchSel];
        if (!p)
            return;
        // The same row activation `s` uses: `/open_in` focuses a live row (raising its window) or opens
        // a closed row foreground in the current window instance (`instance` omitted = this window).
        void scope.request("/open_in", { url: p.url || "", page_id: p.id, explicit: false }).catch(console.warn);
        cancelSearch();
    };
    const scrollSelectedHit = () => {
        const row = tree.querySelector(".node.sel");
        if (!row)
            return;
        const tr = tree.getBoundingClientRect();
        const rr = row.getBoundingClientRect();
        const pad = 8;
        if (rr.top < tr.top + pad || rr.bottom > tr.bottom - pad) {
            const delta = rr.top < tr.top + pad ? rr.top - (tr.top + pad) : rr.bottom - (tr.bottom - pad);
            tree.scrollTop = Math.max(0, tree.scrollTop + delta);
            rememberedScroll = tree.scrollTop;
        }
    };
    const searchClose = el("button", {
        class: "b", type: "button", title: "close search (Esc)", "aria-label": "close search",
        onClick: () => cancelSearch(),
    }, "×");
    searchBar.append(qInput, searchCount, searchClose);
    const openSearch = () => {
        searchBar.hidden = false;
        searchNav = false;
        pendingSearchNav = false;
        searchBar.classList.remove("nav");
        qInput.focus();
        qInput.select();
        return true;
    };
    function cancelSearch() {
        if (searchTimer) {
            window.clearTimeout(searchTimer);
            searchTimer = 0;
        }
        qtext = "";
        qrun = "";
        searchNav = false;
        pendingSearchNav = false;
        searchSel = 0;
        searchHits = [];
        selectedHitId = 0;
        searchBar.classList.remove("nav");
        qInput.value = "";
        searchBar.hidden = true;
        qInput.blur();
        void loadPages();
    }
    const filterIcon = (kind) => {
        if (kind === "all") {
            // The logical every symbol (∀), drawn as strokes: no font glyph, no glyph fallback.
            return svg("svg", { width: "11", height: "11", viewBox: "0 0 11 11", "aria-hidden": "true", fill: "none", stroke: "currentColor", "stroke-width": "1.1", "stroke-linecap": "round", "stroke-linejoin": "round" }, svg("path", { d: "M2 2.2 5.5 8.8 9 2.2" }), svg("path", { d: "M3.1 5.2h4.8" }));
        }
        if (kind === "unread") {
            return svg("svg", { width: "11", height: "11", viewBox: "0 0 11 11", "aria-hidden": "true" }, svg("circle", { cx: "5.5", cy: "5.5", r: "2.1", fill: "currentColor" }));
        }
        return pinGlyph(false, 11);
    };
    const pageFilters = [
        { key: "all", title: "show every page" },
        { key: "unread", title: "show only unread pages" },
        { key: "pin", title: "show only pinned pages" },
    ];
    const filterKnob = el("span", { class: "hdr-seg-knob" });
    const pageFilterEls = new Map();
    const pickFilter = (next) => {
        if (pageFilter === next)
            return;
        pageFilter = next;
        saveUi();
        updateHeader();
        renderTree();
    };
    const pageFilterCtl = el("div", { class: "hdr-seg", role: "group", title: "page filter: All / unread / pin" }, filterKnob, ...pageFilters.map((f) => {
        const b = el("button", { type: "button", class: "hdr-seg-opt", title: f.title, "aria-label": f.title, "aria-pressed": "false",
            onClick: () => pickFilter(f.key) }, filterIcon(f.key));
        pageFilterEls.set(f.key, b);
        return b;
    }));
    const typeSelect = el("select", {
        class: "hdr-type", title: "filter by page type",
        style: "font:inherit;font-size:11px;height:18px;margin:0;padding:0 4px;border:1px solid var(--line);border-radius:4px;background:var(--panel);color:var(--fg)",
        onChange: (e) => {
            const value = e.target.value;
            typeFilter = value === "web" || value === "rss" || value === "ebook" ? value : "all";
            saveUi();
            updateHeader();
            renderTree();
        },
    }, ...[["all", "all"], ["web", "web"], ["rss", "rss"], ["ebook", "ebook"]].map(([value, label]) => el("option", { value }, label)));
    typeSelect.value = typeFilter;
    const filts = el("div", { class: "filts only" });
    const filtAdd = el("button", { class: "b add", title: "filter by tags — every tag you pick has to match" }, plusSvg());
    filts.appendChild(filtAdd);
    const rankCtl = el("span", { class: "rankctl" });
    const thrImpW = rankFuse({
        kind: "imp", label: "importance", chipClass: "thr", axisClass: "", tint: "var(--on)",
        horizontal: false, place: "down", quick: true, value: () => thrImp,
        onSet: (v) => { thrImp = v ?? 0; saveUi(); updateHeader(); renderTree(); },
    });
    const thrUrgW = rankFuse({
        kind: "urg", label: "urgency", chipClass: "thr", axisClass: "", tint: "oklch(0.546 0.203 28.7)",
        horizontal: false, place: "down", quick: true, value: () => thrUrg,
        onSet: (v) => { thrUrg = v ?? 0; saveUi(); updateHeader(); renderTree(); },
    });
    const rowpadBtn = el("button", { class: "rowpad", title: "row spacing: normal — click to change", onClick: () => {
            rowPad = rowPad === 1 ? 2 : rowPad === 2 ? 5 : 1;
            saveUi();
            updateHeader();
            renderTree();
        } }, "≡");
    const sortBtns = ([
        { key: "recent", label: "time", tint: "var(--sel)" },
        { key: "importance", label: "importance", tint: "var(--on)" },
        { key: "urgency", label: "urgency", tint: "oklch(0.546 0.203 28.7)" },
        { key: "aversion", label: "aversion", tint: "oklch(0.55 0.18 305)" },
    ]).map((s) => ({ ...s, glyph: sortSvg(s.key) }));
    const sortGroup = el("span", { class: "sortgrp", title: "what the tree is ordered by; the arrow is the direction" });
    const sortEls = sortBtns.map((s) => {
        const b = el("button", {
            class: "sortb", title: `sort: ${s.label}`, style: `--tint: ${s.tint}`,
            onClick: () => { sortBy = s.key; saveUi(); updateHeader(); renderTree(); },
        }, s.glyph);
        sortGroup.appendChild(b);
        return b;
    });
    const dirBtn = el("button", {
        class: "sortb dir", title: "descending — click for ascending",
        onClick: () => { sortDesc = !sortDesc; saveUi(); updateHeader(); renderTree(); },
    }, "↓");
    sortGroup.appendChild(dirBtn);
    const countEl = el("span", { class: "count", title: "live pages the daemon listed" });
    rankCtl.append(thrImpW, thrUrgW, rowpadBtn, sortGroup, countEl);
    const hdrRow = el("div", { class: "hdr-row filters" }, typeSelect, pageFilterCtl, filts, rankCtl);
    const header = el("header", { class: "hdr" }, hdrRow);
    const rememberScroll = () => {
        const top = tree.scrollTop;
        // While a CEF tab is hidden its renderer can be resized/re-laid out and report 0; that is not
        // the reader coming back to the top.
        if (top === 0 && (rememberedScroll || 0) > 0 &&
            (document.hidden || Date.now() - userScrollAt > 2000) && top === tree.scrollTop) {
            if (document.hidden || !document.hasFocus())
                return;
        }
        rememberedScroll = top;
        try {
            sessionStorage.setItem(SCROLL_KEY, String(top));
        }
        catch { /* cache */ }
    };
    const tree = el("main", {
        class: "tree page-tree",
        onScroll: () => {
            rememberScroll();
        },
    });
    // Bottom sentinel: when it enters the tree's viewport (with 240 px of lead) the next batch is
    // rendered. An observer instead of a scroll-event check — it fires when the console was mounted
    // hidden (zero height) and is shown later, when the window grows, and when a short first batch
    // cannot scroll at all.
    const treeMore = el("div", { class: "tree-more", "aria-hidden": "true" });
    treeMore.style.height = "1px";
    const moreObserver = typeof IntersectionObserver === "function"
        ? new IntersectionObserver((entries) => {
            for (const entry of entries) {
                if (!entry.isIntersecting)
                    continue;
                if (limit >= flattenCount())
                    return;
                limit += PAGE_BATCH;
                renderTree();
            }
        }, { root: tree, rootMargin: "0px 0px 240px 0px" })
        : null;
    for (const ev of ["wheel", "pointerdown", "touchstart", "keydown"]) {
        tree.addEventListener(ev, () => { userScrollAt = Date.now(); }, { passive: true });
    }
    const col = el("div", { class: "col" }, header, tree, searchBar);
    col.style.setProperty("--indent", `${indent}em`);
    col.style.setProperty("--rowpad", `${rowPad}px`);
    tree.style.setProperty("--rowpad", `${rowPad}px`);
    // ---- pickers ----
    const openFilterPicker = (anchor) => {
        if (filterPicker) {
            filterPicker.keep();
            return;
        }
        filterPicker = openTagPicker(anchor, {
            rows: pickerRows(roots), chosen: filters,
            onToggle: (id) => {
                if (filters.has(id))
                    filters.delete(id);
                else
                    filters.add(id);
                filterPicker?.setChosen(new Set(filters));
                saveUi();
                updateHeader();
                renderTree();
            },
            onClose: () => { filterPicker = null; },
        });
    };
    const openPagePicker = (anchor, page) => {
        if (pagePicker) {
            pagePicker.keep();
            return;
        }
        const chosen = new Set((page.tag_ids || []).filter((id) => {
            const t = byId.get(id);
            return t && !t.root && t.rank == null && t.rank_axis == null;
        }));
        const pick = (id) => {
            const next = new Set(chosen);
            if (next.has(id))
                next.delete(id);
            else
                next.add(id);
            chosen.clear();
            for (const x of next)
                chosen.add(x);
            pagePicker?.setChosen(new Set(chosen));
            void setTags(page.id, [...next]).catch(console.warn);
        };
        pagePicker = openTagPicker(anchor, {
            rows: pickerRows(roots), chosen, onToggle: pick,
            onClose: () => { pagePicker = null; },
        });
    };
    filtAdd.addEventListener("mouseenter", () => openFilterPicker(filtAdd));
    filtAdd.addEventListener("mouseleave", () => filterPicker?.leave());
    filtAdd.addEventListener("click", (e) => { e.stopPropagation(); openFilterPicker(filtAdd); });
    // ---- state fetches ----
    const indexForest = (rs) => {
        byId = new Map();
        const walk = (nodes) => {
            for (const n of nodes || []) {
                byId.set(n.id, n);
                walk(n.children || []);
            }
        };
        walk(rs);
    };
    const loadForest = async () => {
        try {
            const r = await scope.request("/forest", {});
            roots = Array.isArray(r?.forest) ? r.forest : [];
            indexForest(roots);
            updateHeader();
            renderTree();
        }
        catch (e) {
            console.warn(e);
        }
    };
    const loadPages = async () => {
        const seq = ++loadSeq;
        const q = qrun;
        try {
            const r = await scope.request("/ctx_pages", { q });
            if (seq !== loadSeq || q !== qrun)
                return;
            pages = Array.isArray(r?.pages) ? r.pages : [];
            hidden = r?.hidden ?? null;
            updateHeader();
            renderTree();
            if (pendingSearchNav) {
                pendingSearchNav = false;
                if (renderedQuery === qrun && searchHits.length)
                    enterSearchNav();
            }
            if (!initialScrollDone) {
                initialScrollDone = true;
                window.setTimeout(() => { restoreScroll(rememberedScroll || 0); ensureActiveVisible(); }, 0);
            }
        }
        catch (e) {
            console.warn(e);
        }
    };
    const applyWindows = (rows) => {
        const next = new Map();
        const nextActive = new Set();
        for (const w of rows || []) {
            const instance = Number(w?.instance) || 0;
            const activePageId = Number(w?.active_page) || 0;
            if (activePageId)
                nextActive.add(activePageId);
            for (const held of w?.pages || []) {
                if (held?.page_id)
                    next.set(Number(held.page_id), instance);
            }
        }
        const changed = next.size !== pageInstances.size ||
            [...next].some(([id, instance]) => pageInstances.get(id) !== instance);
        const activeChanged = nextActive.size !== activeIds.size ||
            [...nextActive].some((id) => !activeIds.has(id));
        if (changed)
            pageInstances = next;
        if (changed || activeChanged) {
            activeIds = nextActive;
            renderTree();
        }
    };
    const loadWindows = async () => {
        try {
            const r = await scope.request("/windows", {});
            applyWindows(r?.windows || []);
        }
        catch { /* no window layer: the index still draws the main square */ }
    };
    window.__skiff_windows = (payload) => applyWindows(payload?.windows || []);
    const patchPages = (rows, gone) => {
        const filtered = !!qrun;
        for (const row of rows || []) {
            const i = pages.findIndex((p) => p.id === row.id);
            if (i >= 0)
                pages[i] = row;
            else if (!filtered)
                pages.push(row);
        }
        if (gone?.length)
            pages = pages.filter((p) => !gone.includes(p.id));
    };
    const patchRoots = (delta, gone) => {
        if (gone?.length)
            roots = roots.filter((r) => !gone.includes(r.id));
        for (const root of delta || []) {
            const i = roots.findIndex((r) => r.id === root.id);
            if (i >= 0)
                roots[i] = root;
            else
                roots.push(root);
        }
        roots.sort((a, b) => a.id - b.id);
        indexForest(roots);
    };
    // ---- page tree ----
    // The instant the row shows (ported from mudra's `shown_at`): pin time for a kept page, finish
    // time for a read page, otherwise the first open. Never the last open — that moves under the
    // reader's hand and would reshuffle the index while they are still reading.
    const shownAt = (p) => {
        if (p.pinned && p.pin_at)
            return p.pin_at;
        if (p.read && p.done_at)
            return p.done_at;
        if (p.opened_at)
            return p.opened_at;
        return p.last_open || 0;
    };
    const isActive = (id) => id === activeId || activeIds.has(id);
    // A page's type for the header filter: documents are `.pdf`/`.epub`/`.md` by url suffix (the same
    // rule the reader route uses); a future feed row carries `kind: "rss"`; everything else is a web page.
    const pageType = (p) => {
        const path = String(p.url || "").split(/[?#]/)[0].toLowerCase();
        if (path.endsWith(".pdf") || path.endsWith(".epub") || path.endsWith(".md"))
            return "ebook";
        if (p.kind === "rss")
            return "rss";
        return "web";
    };
    // The subtree the pin filter keeps: a pinned row brings its children with it (a book's chapters
    // and window views, an opened child page) — they are what the pin is of, not separate pins.
    const pinnedSubtree = () => {
        const keep = new Set();
        for (const p of pages)
            if (p.pinned)
                keep.add(p.id);
        let grew = true;
        while (grew) {
            grew = false;
            for (const p of pages) {
                if (!keep.has(p.id) && p.parent_id && keep.has(p.parent_id)) {
                    keep.add(p.id);
                    grew = true;
                }
            }
        }
        return keep;
    };
    const hit = (p, pinKeep) => {
        // Every window's current page is never filtered out of the index: it is the row the reader may
        // need to scroll back to, and the rule outranks a transient filter.
        if (isActive(p.id))
            return true;
        if (pageFilter === "unread" && p.read)
            return false;
        if (pageFilter === "pin" && !p.pinned && !pinKeep.has(p.id))
            return false;
        if (typeFilter !== "all" && pageType(p) !== typeFilter)
            return false;
        if (filters.size && ![...filters].every((id) => (p.tag_ids || []).includes(id)))
            return false;
        if ((p.importance || 0) < thrImp || (p.urgency || 0) < thrUrg)
            return false;
        return true;
    };
    const orderValue = (p) => sortBy === "importance" ? (p.importance || 0)
        : sortBy === "urgency" ? (p.urgency || 0)
            : sortBy === "aversion" ? (p.aversion || 0)
                : shownAt(p);
    const buildTree = () => {
        const pinKeep = pageFilter === "pin" ? pinnedSubtree() : new Set();
        const visible = new Set(pages.filter((p) => hit(p, pinKeep)).map((p) => p.id));
        const byParent = new Map();
        for (const p of pages) {
            if (!visible.has(p.id))
                continue;
            let parent = p.parent_id || 0;
            if (!visible.has(parent))
                parent = 0;
            if (!byParent.has(parent))
                byParent.set(parent, []);
            byParent.get(parent).push(p);
        }
        const sortRows = (arr) => {
            arr.sort((a, b) => {
                let c = orderValue(a) - orderValue(b);
                if (!c)
                    c = shownAt(a) - shownAt(b);
                return sortDesc ? -c : c;
            });
        };
        const build = (pid, depth) => {
            const rows = byParent.get(pid) || [];
            sortRows(rows);
            return rows.map((p) => {
                let kids = [];
                // A title filter is a flat result list: every hit stays visible even if its parent was
                // collapsed before the search began.
                const open = !!qrun || !collapsed.has(p.id);
                const hasKids = (byParent.get(p.id) || []).length > 0;
                if (open)
                    kids = build(p.id, depth + 1);
                if (isBrief(p.url))
                    kids.sort((a, b) => (a.p.position || 0) - (b.p.position || 0));
                return { p, kids, open, depth, hasKids };
            });
        };
        return build(0, 0);
    };
    const flatten = (nodes, lim = Infinity) => {
        const out = [];
        const walk = (arr) => {
            for (const n of arr) {
                if (out.length >= lim)
                    return;
                out.push(n);
                if (n.open && n.kids.length)
                    walk(n.kids);
            }
        };
        walk(nodes);
        return out;
    };
    let lastTree = [];
    const flattenCount = () => flatten(lastTree, Infinity).length;
    const readableTitle = (p) => p.title || p.url || `page ${p.id}`;
    const svgIcon = (tag, attrs, children = []) => svg(tag, attrs, ...children);
    const showLog = (elMeta, p) => {
        hideLog();
        const events = [];
        for (const ts of p.opens_at || [])
            events.push({ ts, fin: false });
        if (p.read && p.done_at)
            events.push({ ts: p.done_at, fin: true });
        events.sort((a, b) => b.ts - a.ts);
        const lines = events.slice(0, 12).map(({ ts, fin }) => {
            if (fin)
                return el("li", { class: "fin" }, svg("svg", { class: "mm", viewBox: "0 0 16 16", "aria-hidden": "true" }, svg("circle", { cx: "8", cy: "8", r: "3.6", fill: "currentColor" })), stamp(ts));
            return el("li", {}, stamp(ts));
        });
        if (events.length > 12)
            lines.push(el("li", { class: "more" }, `+${events.length - 12} earlier`));
        if (!events.length)
            lines.push(el("li", { class: "more" }, "no opens recorded"));
        const r = elMeta.getBoundingClientRect();
        const tall = 18 * Math.min(events.length, 12) + 30;
        const top = r.bottom + 4 + tall > innerHeight ? Math.max(4, r.top - tall - 4) : r.bottom + 4;
        const box = el("span", { class: "times", style: `display:block;left:${r.left}px;top:${top}px` }, el("ol", {}, lines));
        document.documentElement.appendChild(box);
        logEl = box;
    };
    const hideLog = () => { logEl?.remove(); logEl = null; };
    // Hover card for the comment mark beside a page title: the same note the page's status bar
    // shows, fixed so the tree's scroll cannot clip it.
    const hideComment = () => { commentEl?.remove(); commentEl = null; };
    const showComment = (anchor, text) => {
        hideComment();
        if (!text)
            return;
        const r = anchor.getBoundingClientRect();
        const box = el("div", { class: "comment-pop" }, text);
        document.documentElement.appendChild(box);
        const br = box.getBoundingClientRect();
        box.style.left = Math.max(4, Math.min(r.left, innerWidth - br.width - 4)) + "px";
        box.style.top = (r.top - br.height - 6 >= 4 ? r.top - br.height - 6 : Math.min(innerHeight - br.height - 4, r.bottom + 6)) + "px";
        commentEl = box;
    };
    const hideShot = () => {
        hideShotTimer();
        shotEl?.remove();
        shotEl = null;
    };
    const hideShotTimer = () => { if (hoverTimer) {
        clearTimeout(hoverTimer);
        hoverTimer = 0;
    } };
    const hoverShot = (p, e) => {
        if (!thumbnails)
            return;
        hideShotTimer();
        const x = e.clientX, y = e.clientY;
        hoverTimer = window.setTimeout(async () => {
            hoverTimer = 0;
            try {
                const r = await scope.request("/shot", { page_id: p.id });
                const data = r?.data;
                if (!data)
                    return;
                shotEl?.remove();
                shotEl = el("div", { class: "shot", style: `left:${Math.min(x + 16, innerWidth - 340)}px;top:${Math.min(y + 16, innerHeight - 220)}px` }, el("img", { src: data, alt: "" }));
                document.documentElement.appendChild(shotEl);
            }
            catch { /* no shot */ }
        }, 250);
    };
    // Right-click on an index title: a one-item menu that copies the link. The console is a page (not
    // a native menu), so the menu is page chrome; the click is a real user gesture, which is why
    // `execCommand('copy')` on a throwaway textarea works here without a permission prompt.
    const copyLink = (url) => {
        const ta = document.createElement("textarea");
        ta.value = url;
        ta.style.cssText = "position:fixed;top:0;left:0;opacity:0";
        document.body.appendChild(ta);
        ta.select();
        let ok = false;
        try {
            ok = document.execCommand("copy");
        }
        catch { /* denied */ }
        ta.remove();
        const flash = window.__skiff_message;
        if (typeof flash === "function")
            flash((ok ? "copied link: " : "copy failed: ") + url);
    };
    const hideCtxMenu = () => { ctxMenu?.remove(); ctxMenu = null; };
    const showCtxMenu = (x, y, url) => {
        hideCtxMenu();
        const item = el("button", {
            class: "menu-item",
            onClick: (e) => { e.stopPropagation(); copyLink(url); hideCtxMenu(); },
        }, "复制链接");
        ctxMenu = el("div", { class: "menu ctx-menu", style: `left:${x}px;top:${y}px` }, item);
        document.documentElement.appendChild(ctxMenu);
        const r = ctxMenu.getBoundingClientRect();
        if (r.right > innerWidth - 4)
            ctxMenu.style.left = `${Math.max(4, innerWidth - r.width - 4)}px`;
        if (r.bottom > innerHeight - 4)
            ctxMenu.style.top = `${Math.max(4, innerHeight - r.height - 4)}px`;
    };
    const onContextMenu = (e) => {
        const a = e.target?.closest?.("a.link[href]");
        if (!a)
            return;
        const url = a.getAttribute("href") || "";
        if (!url || url === "#")
            return;
        e.preventDefault();
        e.stopPropagation();
        showCtxMenu(e.clientX, e.clientY, url);
    };
    const onDismissCtx = (e) => {
        if (!ctxMenu)
            return;
        if (e.type === "mousedown" && ctxMenu.contains(e.target))
            return;
        hideCtxMenu();
    };
    const onCtxKey = (e) => { if (e.key === "Escape")
        hideCtxMenu(); };
    document.addEventListener("contextmenu", onContextMenu);
    document.addEventListener("mousedown", onDismissCtx, true);
    document.addEventListener("keydown", onCtxKey);
    window.addEventListener("blur", hideCtxMenu);
    const setTags = async (pageId, ids) => { await scope.verb("/set_tags", { page_id: pageId, tag_ids: ids }); };
    const setRank = async (pageId, axis, value) => { await scope.verb("/set_rank", { page_id: pageId, axis, value }); };
    const setState = async (pageId, state) => { await scope.verb("/set_state", { page_id: pageId, state }); };
    const briefDone = async (pageId) => { await scope.verb("/brief_done", { page_id: pageId }); };
    const openPage = async (p) => {
        try {
            await scope.verb(p.closed ? "/reopen" : "/focus_page", { page_id: p.id });
        }
        catch (e) {
            console.warn(e);
        }
    };
    const plainTagsOf = (p) => (p.tag_ids || []).map((id) => byId.get(id))
        .filter((t) => t && !t.root && t.rank == null && t.rank_axis == null);
    const readGlyph = (p) => p.pinned ? pinGlyph(true) : markGlyph(p.read);
    // Tree node toggle: DevTools DOM-tree style — a small filled triangle in the same 13×13 box as
    // the pin/read mark, 8×4 pointing down when open and 4×8 pointing right when closed, centred at
    // (6.5, 6.5). Its box is 13px wide (not 16) so the left-hand icons match and the toggle sits
    // closer to the mark; the open apex sits on x=6.5, the row's first control centre.
    const twGlyph = (open) => svg("svg", {
        width: "13", height: "13", viewBox: "0 0 13 13", "aria-hidden": "true", fill: "currentColor",
    }, [
        svg("path", { d: open ? "M2.5 4.5h8L6.5 8.5z" : "M4.5 2.5v8l4-4z" }),
    ]);
    const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const titleWithHits = (p) => {
        const title = readableTitle(p);
        const tokens = qrun.trim().split(/\s+/).filter(Boolean).sort((a, b) => b.length - a.length);
        if (!tokens.length)
            return [title];
        const re = new RegExp(tokens.map(escapeRe).join("|"), "gi");
        const out = [];
        let last = 0;
        let m;
        while ((m = re.exec(title))) {
            if (!m[0].length) {
                re.lastIndex++;
                continue;
            }
            if (m.index > last)
                out.push(title.slice(last, m.index));
            out.push(el("mark", { class: "hit" }, m[0]));
            last = m.index + m[0].length;
        }
        if (!out.length)
            return [title];
        if (last < title.length)
            out.push(title.slice(last));
        return out;
    };
    const renderRow = (nd) => {
        const p = nd.p;
        const node = el("div", {
            class: "node" + (p.closed ? " closed" : "") + (isActive(p.id) && !p.closed ? " on" : "")
                + (p.id === selectedHitId ? " sel" : ""),
            style: `--depth: ${nd.depth}`,
            "data-page-id": String(p.id),
        });
        const ncard = el("div", { class: "ncard" });
        const row1 = el("div", { class: "row1" });
        // twisty
        if (nd.hasKids) {
            const tw = el("button", { class: "tw", title: nd.open ? "collapse" : "expand", onClick: (e) => {
                    e.stopPropagation();
                    if (collapsed.has(p.id))
                        collapsed.delete(p.id);
                    else
                        collapsed.add(p.id);
                    saveUi();
                    renderTree();
                } }, twGlyph(nd.open));
            row1.appendChild(tw);
        }
        else {
            row1.appendChild(el("button", { class: "tw", style: "visibility:hidden", tabIndex: -1, "aria-hidden": "true" }, ""));
        }
        // read mark
        const rd = el("button", {
            class: "rd" + (p.read && !p.pinned ? " done" : "") + (p.pinned ? " pin" : ""),
            title: p.pinned ? `pinned — click to mark ${p.read ? "unread" : "read"}; unpin in the page status bar`
                : p.read ? "read — click to mark unread" : "unread — click to mark read",
            onClick: (e) => {
                e.stopPropagation();
                if (isBrief(p.url))
                    void briefDone(p.id).catch(console.warn);
                else
                    void setState(p.id, p.read ? "unread" : "read").catch(console.warn);
            },
        }, readGlyph(p));
        row1.appendChild(rd);
        // state slot: every live row wears the main square, or four corners with the sidecar number when
        // the page lives in a sidecar window; pressing it closes the page and the now-closed row wears X
        // to delete it.
        const statePath = p.closed ? "/delete" : "/close";
        const instance = !p.closed ? pageInstances.get(p.id) : undefined;
        const sidecar = instance != null && instance > 0;
        const docPath = String(p.url || "").split(/[?#]/)[0].toLowerCase();
        const docKind = p.kind === "rss" ? "rss" : docPath.endsWith(".pdf") ? "pdf" : docPath.endsWith(".epub") ? "epub" : docPath.endsWith(".md") ? "md" : "";
        const stateHint = p.pinned ? "pinned — unpin to delete"
            : p.closed ? "Delete from the list"
                : sidecar ? `Close sidecar ${instance} window` : "Close window";
        const stateBtn = el("button", {
            class: "act" + (p.closed ? "" : " live") + (sidecar ? " sidecar" : "") + (docKind ? " " + docKind : ""),
            title: stateHint, disabled: !!p.pinned,
            onClick: (e) => { e.stopPropagation(); void scope.verb(statePath, { page_id: p.id }).catch(console.warn); },
        });
        if (p.closed && !p.pinned) {
            stateBtn.appendChild(svgIcon("svg", { width: "16", height: "16", viewBox: "0 0 16 16", "aria-hidden": "true", fill: "none", stroke: "currentColor", "stroke-width": "1.1", "stroke-linecap": "round" }, [
                svg("path", { d: "M4.5 4.5l7 7M11.5 4.5l-7 7" }),
            ]));
        }
        else if (sidecar) {
            // Role container is the four corners with the sidecar digit; the format is the stroke weight:
            // web stroke 1, ebook (EPUB/MD) thicker hollow, PDF solid-looking thicker, RSS rounded corners.
            const cornerStroke = docKind === "pdf" ? "2.2" : docKind === "epub" || docKind === "md" ? "1.8" : "1";
            const cornerPath = docKind === "rss"
                ? "M3.7 6.8V4.5Q3.7 3.7 4.5 3.7h2.3M9.2 3.7h2.3q.8 0 .8.8v2.3M12.3 9.2v2.3q0 .8-.8.8H9.2M6.8 12.3H4.5q-.8 0-.8-.8V9.2"
                : "M3.7 6.3V3.7h2.6M9.7 3.7h2.6v2.6M12.3 9.7v2.6h-2.6M6.3 12.3H3.7V9.7";
            stateBtn.appendChild(svgIcon("svg", { width: "16", height: "16", viewBox: "0 0 16 16", "aria-hidden": "true", fill: "none", stroke: "currentColor", "stroke-width": cornerStroke, "stroke-linecap": docKind === "rss" ? "round" : "square" }, [
                svg("path", { d: cornerPath }),
                svg("text", { x: "8", y: "10.2", "text-anchor": "middle", "font-size": "6", fill: "currentColor", stroke: "none", "font-family": "ui-monospace,monospace" }, String(instance)),
            ]));
        }
        else {
            // Main window square: web thin hollow; ebook (EPUB/MD) thick hollow; PDF filled (pinned shows a
            // hole dot); RSS hollow with rounded corners.
            if (docKind === "pdf") {
                stateBtn.appendChild(svgIcon("svg", { width: "16", height: "16", viewBox: "0 0 16 16", "aria-hidden": "true" }, [
                    svg("rect", { x: "3", y: "3", width: "10", height: "10", fill: "currentColor", stroke: "none" }),
                    ...(p.pinned ? [svg("rect", { x: "6.5", y: "6.5", width: "3", height: "3", class: "hole", fill: "var(--bg)", stroke: "none" })] : []),
                ]));
            }
            else if (docKind === "rss") {
                stateBtn.appendChild(svgIcon("svg", { width: "16", height: "16", viewBox: "0 0 16 16", "aria-hidden": "true", fill: "none", stroke: "currentColor", "stroke-width": "1.1" }, [
                    svg("rect", { x: "3", y: "3", width: "10", height: "10", rx: "2.2" }),
                    ...(p.pinned ? [svg("rect", { x: "6.5", y: "6.5", width: "3", height: "3", fill: "currentColor", stroke: "none" })] : []),
                ]));
            }
            else {
                const stroke = docKind === "epub" || docKind === "md" ? "2" : "1";
                stateBtn.appendChild(svgIcon("svg", { width: "16", height: "16", viewBox: "0 0 16 16", "aria-hidden": "true", fill: "none", stroke: "currentColor", "stroke-width": stroke, "stroke-linejoin": "round" }, [
                    svg("path", { d: "M3 3h10v10H3z" }),
                    ...(p.pinned ? [svg("rect", { x: "6.5", y: "6.5", width: "3", height: "3", fill: "currentColor", stroke: "none" })] : []),
                ]));
            }
        }
        row1.appendChild(stateBtn);
        // title link
        const link = el("a", {
            class: "link", href: p.url || "#",
            "data-skiff-page-id": String(p.id),
            onClick: (e) => { e.preventDefault(); e.stopPropagation(); void openPage(p); },
            onMousemove: (e) => hoverShot(p, e),
            onMouseleave: () => hideShot(),
        }, titleWithHits(p));
        row1.appendChild(link);
        // meta time + hover log
        const when = shownAt(p);
        const meta = el("span", { class: "meta", onMouseenter: () => showLog(meta, p), onMouseleave: hideLog }, el("i", {}, timeAgo(when)));
        row1.appendChild(meta);
        // rank fuses
        for (const [axis, cls, label, val, tint] of [
            ["importance", "imp", "importance", p.importance || 0, "var(--on)"],
            ["urgency", "urg", "urgency", p.urgency || 0, "oklch(0.546 0.203 28.7)"],
            ["aversion", "avr", "aversion", p.aversion || 0, "oklch(0.55 0.18 305)"],
        ]) {
            row1.appendChild(rankFuse({
                kind: cls, label, chipClass: "rk", axisClass: cls, tint, horizontal: true, quick: false,
                value: () => val, onSet: (v) => { void setRank(p.id, axis, v ?? 0).catch(console.warn); },
            }));
        }
        // The comment mark follows the aversion thumb, matching the status bar's control order.
        if (p.comment) {
            const cmt = el("span", { class: "cmt", "aria-label": "has a comment" }, commentGlyph(true, 12));
            cmt.addEventListener("mouseenter", () => showComment(cmt, String(p.comment)));
            cmt.addEventListener("mouseleave", hideComment);
            row1.appendChild(cmt);
        }
        // tags pill
        const plain = plainTagsOf(p);
        const tags = el("div", { class: "tags" + (plain.length ? "" : " only") });
        for (const t of plain) {
            const path = t.path || t.name;
            tags.appendChild(capsule(path, rowLeaf, () => {
                const next = (p.tag_ids || []).filter((id) => id !== t.id);
                void setTags(p.id, next).catch(console.warn);
            }));
        }
        const add = el("button", { class: "b add", title: "tags — hover to open the list, click to keep it" }, plusSvg());
        add.addEventListener("mouseenter", () => openPagePicker(add, p));
        add.addEventListener("mouseleave", () => pagePicker?.leave());
        add.addEventListener("click", (e) => { e.stopPropagation(); openPagePicker(add, p); });
        tags.appendChild(add);
        row1.appendChild(tags);
        ncard.appendChild(row1);
        ncard.addEventListener("click", (e) => {
            const target = e.target;
            if (target?.closest("button, .tags, .axis, .menu, .rk, .fuse, .link"))
                return;
            void openPage(p);
        });
        node.appendChild(ncard);
        return node;
    };
    const renderTree = () => {
        const keepScroll = tree.scrollTop || rememberedScroll || 0;
        lastTree = buildTree();
        renderedQuery = qrun;
        if (qrun) {
            const all = flatten(lastTree, Infinity);
            searchHits = all.map((n) => n.p);
            if (searchSel < 0)
                searchSel = 0;
            if (searchSel >= searchHits.length)
                searchSel = Math.max(0, searchHits.length - 1);
            selectedHitId = searchHits[searchSel]?.id || 0;
        }
        else {
            searchHits = [];
            searchSel = 0;
            selectedHitId = 0;
        }
        // Reset the batch before rendering rows, so a filter/sort change renders with the fresh limit.
        const shape = `${sortBy}|${sortDesc}|${thrImp}|${thrUrg}|${pageFilter}|${typeFilter}|${[...filters].join(",")}|${qrun}`;
        if (shape !== lastListShape) {
            lastListShape = shape;
            limit = PAGE_BATCH;
        }
        const rows = flatten(lastTree, limit);
        for (const d of disposals)
            d();
        disposals = [];
        clear(tree);
        for (const nd of rows) {
            const dispose = createRoot((d) => { tree.appendChild(renderRow(nd)); return d; });
            disposals.push(dispose);
        }
        tree.scrollTop = keepScroll;
        searchCount.textContent = qrun ? `${searchHits.length ? searchSel + 1 : 0}/${searchHits.length}` : "";
        updateHeader();
        // Re-arm the bottom sentinel when more rows remain. The observer fires right away if it is
        // already inside the viewport, so a short first batch (or a hidden-then-shown console) keeps
        // filling until the viewport has content; when it is below the fold it fires near the bottom.
        moreObserver?.disconnect();
        if (limit < flattenCount()) {
            tree.appendChild(treeMore);
            moreObserver?.observe(treeMore);
        }
    };
    const restoreScroll = (target) => {
        if (!(target > 0) || tree.clientHeight === 0)
            return;
        let guard = 0;
        while (guard++ < 80 && limit < flattenCount() && tree.scrollHeight < target + tree.clientHeight) {
            limit = Math.min(flattenCount(), limit + PAGE_BATCH);
            renderTree();
        }
        tree.scrollTop = target;
    };
    // The index has to keep the current page in the list, and if its title is outside the tree's
    // viewport, bring it in. The active row also survives filters and collapse: expand its ancestors,
    // load the batch that contains it, and scroll the title just inside the edge.
    const ensureActiveVisible = () => {
        const id = activeId;
        if (id == null || tree.clientHeight === 0)
            return;
        let p = pages.find((x) => x.id === id);
        if (!p) {
            // A title filter lists only its hits; the active row staying out is the filter working.
            return;
        }
        let expanded = false;
        let cur = p;
        for (let guard = 0; guard < 100 && cur?.parent_id; guard++) {
            if (collapsed.has(cur.parent_id)) {
                collapsed.delete(cur.parent_id);
                expanded = true;
            }
            cur = pages.find((x) => x.id === cur.parent_id);
        }
        if (expanded) {
            saveUi();
            renderTree();
        }
        let link = tree.querySelector(`.node[data-page-id="${id}"] .link`);
        if (!link) {
            const full = flatten(buildTree(), Infinity);
            const idx = full.findIndex((n) => n.p.id === id);
            if (idx < 0)
                return;
            if (idx >= limit) {
                limit = idx + 1;
                renderTree();
            }
            link = tree.querySelector(`.node[data-page-id="${id}"] .link`);
        }
        if (!link)
            return;
        const tr = tree.getBoundingClientRect();
        const rr = link.getBoundingClientRect();
        const pad = 8;
        if (rr.top < tr.top + pad || rr.bottom > tr.bottom - pad) {
            const delta = rr.top < tr.top + pad
                ? rr.top - (tr.top + pad)
                : rr.bottom - (tr.bottom - pad);
            tree.scrollTop = Math.max(0, tree.scrollTop + delta);
            rememberedScroll = tree.scrollTop;
            try {
                sessionStorage.setItem(SCROLL_KEY, String(rememberedScroll));
            }
            catch { /* cache */ }
        }
    };
    const scheduleActiveVisible = () => {
        if (activeEnsureTimer)
            clearTimeout(activeEnsureTimer);
        activeEnsureTimer = window.setTimeout(() => {
            activeEnsureTimer = 0;
            if (document.visibilityState === "hidden")
                return;
            ensureActiveVisible();
        }, 0);
    };
    const onReturn = () => {
        if (returnTimer)
            clearTimeout(returnTimer);
        returnTimer = window.setTimeout(() => {
            returnTimer = 0;
            if (document.visibilityState === "hidden")
                return;
            if (Date.now() - userScrollAt > 200)
                restoreScroll(rememberedScroll || 0);
            ensureActiveVisible();
            void scope.request("/active_page", {}).then((r) => {
                const id = Number(r?.page_id) || 0;
                // A closed row cannot be the active page; a stale browser mark must not relight it.
                const row = id ? pages.find((p) => p.id === id) : undefined;
                const allowed = id && (!pages.length || (row && !row.closed));
                activePage[1](allowed ? id : null);
            }).catch(() => { });
        }, 0);
    };
    const onVisibility = () => {
        if (document.visibilityState === "visible")
            onReturn();
    };
    window.addEventListener("focus", onReturn);
    window.addEventListener("pageshow", onReturn);
    window.addEventListener("skiff-console-shown", onReturn);
    document.addEventListener("visibilitychange", onVisibility);
    const updateHeader = () => {
        for (const [key, elSort] of sortBtns.map((s, i) => [s.key, sortEls[i]])) {
            elSort.className = "sortb" + (sortBy === key ? " on" : "");
        }
        dirBtn.textContent = sortDesc ? "↓" : "↑";
        dirBtn.title = sortDesc ? "descending — click for ascending" : "ascending — click for descending";
        rowpadBtn.title = `row spacing: ${rowPad === 1 ? "tight" : rowPad === 5 ? "loose" : "normal"} — click to change`;
        const filterAt = Math.max(0, pageFilters.findIndex((f) => f.key === pageFilter));
        filterKnob.style.transform = `translateX(${filterAt * 100}%)`;
        typeSelect.value = typeFilter;
        for (const f of pageFilters) {
            const b = pageFilterEls.get(f.key);
            if (!b)
                continue;
            b.className = "hdr-seg-opt" + (pageFilter === f.key ? " on" : "");
            b.setAttribute("aria-pressed", String(pageFilter === f.key));
        }
        col.style.setProperty("--indent", `${indent}em`);
        col.style.setProperty("--rowpad", `${rowPad}px`);
        tree.style.setProperty("--rowpad", `${rowPad}px`);
        countEl.textContent = hidden != null && hidden > 0 ? `${pages.length}+${hidden}` : `${pages.length}`;
        countEl.title = hidden == null ? "live pages the daemon listed" : hidden === 0 ? "every live page in the store is in the tree"
            : `${hidden} live pages are excluded from the tree: built-ins (chrome://, about:, extension pages) and pages.exclude`;
        // filter chips
        clear(filts);
        const chosen = [...filters].map((id) => byId.get(id)).filter((t) => t && !t.root && t.rank == null && t.rank_axis == null);
        for (const t of chosen) {
            const path = t.path || t.name;
            filts.appendChild(el("span", { class: "fcap", title: path }, capsule(path, chipLeaf, () => {
                filters.delete(t.id);
                saveUi();
                updateHeader();
                renderTree();
            })));
        }
        filts.appendChild(filtAdd);
        filts.className = "filts" + (filters.size ? "" : " only");
    };
    // ---- subscriptions ----
    scope.onConfig((patch) => applyCfg(patch));
    // Page rows travel in `/delta` frames (patched by id). A resync tick only wakes the non-tree
    // views; re-pulling `/forest` and `/ctx_pages` here would turn every write into a full scan.
    scope.onDelta((d) => {
        if (d.pages?.length || d.gone?.length) {
            patchPages(d.pages || [], d.gone || []);
        }
        if (d.roots?.length || d.roots_gone?.length) {
            patchRoots(d.roots || [], d.roots_gone || []);
        }
        for (const id of d.gone || [])
            activeIds.delete(id);
        for (const row of d.pages || [])
            if (row.closed)
                activeIds.delete(row.id);
        // A closed page cannot stay the active row: closing it marks the row read/closed in the same
        // delta, and the browser's clear push can be missed while the console tab is hidden.
        if (activeId != null) {
            const row = pages.find((p) => p.id === activeId);
            if (!row || row.closed) {
                activeId = null;
                prevActiveId = null;
                activePage[1](null);
            }
        }
        updateHeader();
        renderTree();
    });
    scope.onResync(() => { void loadWindows(); });
    void loadWindows();
    const applyCfg = (cfg) => {
        if (cfg.thumbnails != null)
            thumbnails = !!cfg.thumbnails;
        if (cfg.indent != null)
            indent = Number(cfg.indent) || 1.4;
        if ("consoleTagPath" in cfg)
            chipLeaf = !fullPath(cfg.consoleTagPath);
        if ("consoleRowTagPath" in cfg)
            rowLeaf = !fullPath(cfg.consoleRowTagPath);
        if (typeof cfg.searchNext === "string" && cfg.searchNext.trim())
            searchNextSpec = cfg.searchNext.trim();
        if (typeof cfg.searchPrev === "string" && cfg.searchPrev.trim())
            searchPrevSpec = cfg.searchPrev.trim();
        updateHeader();
        renderTree();
    };
    const fullPath = (v) => v === true || (typeof v === "string" && v.toLowerCase() === "full");
    createEffect(() => {
        const id = activePage[0]();
        let next = id || null;
        if (next != null) {
            const row = pages.find((p) => p.id === next);
            if (row && row.closed)
                next = null;
        }
        const changed = next !== prevActiveId;
        if (prevActiveId != null && prevActiveId !== next)
            activeIds.delete(prevActiveId);
        prevActiveId = next;
        activeId = next;
        // A changed active row may need to appear despite a filter or a collapsed parent; the row
        // classes follow the signal, while membership follows a re-render that keeps the scroll place.
        if (changed && pages.length) {
            renderTree();
            scheduleActiveVisible();
        }
        else {
            for (const node of tree.querySelectorAll(".node")) {
                const rowId = Number(node.dataset.pageId || 0);
                node.classList.toggle("on", isActive(rowId));
            }
        }
    });
    applyCfg(scope.config());
    void loadForest();
    void loadPages();
    void loadWindows();
    updateHeader();
    window.__skiff_console_search = openSearch;
    return {
        el: col,
        full: true,
        destroy() {
            if (window.__skiff_console_search === openSearch) {
                delete window.__skiff_console_search;
            }
            hideLog();
            hideShot();
            hideComment();
            hideCtxMenu();
            moreObserver?.disconnect();
            if (activeEnsureTimer)
                clearTimeout(activeEnsureTimer);
            if (returnTimer)
                clearTimeout(returnTimer);
            document.removeEventListener("contextmenu", onContextMenu);
            document.removeEventListener("mousedown", onDismissCtx, true);
            document.removeEventListener("keydown", onCtxKey);
            window.removeEventListener("blur", hideCtxMenu);
            window.removeEventListener("focus", onReturn);
            window.removeEventListener("pageshow", onReturn);
            window.removeEventListener("skiff-console-shown", onReturn);
            document.removeEventListener("visibilitychange", onVisibility);
            for (const d of disposals)
                d();
            disposals = [];
            filterPicker?.close();
            pagePicker?.close();
        },
    };
}
function sortSvg(kind) {
    if (kind === "recent") {
        return svg("svg", { viewBox: "0 0 24 24", "aria-hidden": "true", fill: "none", stroke: "currentColor", "stroke-width": "1.7", "stroke-linecap": "round" }, [
            svg("circle", { cx: "12", cy: "13", r: "8" }),
            svg("path", { d: "M12 9v4l2.5 2.5M9 2h6" }),
        ]);
    }
    if (kind === "importance") {
        return svg("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" }, svg("path", { d: "M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.12 2.12 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.12 2.12 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.12 2.12 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.12 2.12 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.12 2.12 0 0 0 1.597-1.16z", fill: "currentColor" }));
    }
    if (kind === "aversion") {
        return svg("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" }, svg("path", { d: "M15 3H6c-.83 0-1.54.5-1.84 1.22l-3.02 7.05c-.09.23-.14.47-.14.73v2c0 1.1.9 2 2 2h6.31l-.95 4.57-.03.32c0 .41.17.79.44 1.06L9.83 23l6.59-6.59c.36-.36.58-.86.58-1.41V5c0-1.1-.9-2-2-2zm4 0v12h4V3h-4z", fill: "currentColor" }));
    }
    return svg("svg", { viewBox: "-6.5 -19 288 288", "aria-hidden": "true" }, svg("path", { d: "M128 239C76 239 39 205 39 158c0-38 23-64 48-91 17-19 27-39 29-56 27 22 42 48 44 76 16-11 27-25 34-43 25 29 42 64 42 106 0 53-40 89-108 89Z", fill: "currentColor" }));
}
