# ADR: skiff owns its renderer (CEF inside skiffd)

Date: 2026-12-14  Status: **Accepted** — design only; no code yet.

## Context

mudra drives `chromium --app` from outside: it spawns the process, cleans `SingletonLock` when the
process was killed, speaks CDP over a socket, polls `/json` every three seconds for titles, and relays
every verb from a page through an MV3 service worker. Each of those exists because the renderer belongs
to someone else, and each has produced a whole class of bug: a page whose title never updates, a bar
whose keys are dead on an error page, a status bubble in the corner that no injected script can switch
off, a window whose geometry depends on the window manager being cooperative.

The reader's judgement is that this cannot be patched any further ("现在这个破破烂烂的就补不好了"). The
browser is only ever used as a renderer; owning the renderer deletes the list at once instead of
trading one bug for another.

## Decision

`skiffd` embeds CEF (`cef-rs`) and is the browser process: it creates windows, receives keys before the
page does, decides what an error page is, blocks requests, catches `_blank`, and owns the console's
scheme. Nothing outside the process is asked to do any of that.

Mechanisms, each replacing a piece of the old stack:

| need | CEF interface | replaces |
| --- | --- | --- |
| a chrome-free canvas | `CefWindowInfo` frameless | a window the WM decorates |
| no status bubble | `CefDisplayHandler::OnStatusMessage` (empty) | nothing could turn it off |
| keys nothing can eat | `CefKeyboardHandler::OnPreKeyEvent` | content-script listeners, dead on 404 |
| our own error page | `CefLoadHandler::OnLoadError` | chromium's page, where keys are dead |
| per-tag isolation | `CefRequestContext::CreateContext` | N browser instances, N profiles |
| capture `_blank` | `CefLifeSpanHandler::OnBeforePopup` | a popup the extension may miss |
| requests filtered in memory | `CefRequestHandler::OnBeforeResourceLoad` | the adblock extension |
| title / url as events | `OnTitleChange` / `OnAddressChange` | the three-second `/json` poll |
| console without a server | `CefSchemeHandlerFactory` + `rust-embed` | static server on 9299 + WS on 9300 |

## Consequences

Gone: `spawn`, liveness probing, lock cleanup, the CDP client and its router, the title poll, the MV3
extension and its service worker.

Kept, unchanged: the store's namespaces, the tag forest, `PageState`, the recall index, the `wm.rs`
abstraction (its binding target becomes a CEF window handle), the console's business code (Solid + TypeScript
app, since 2026-12-16; was Rust/wasm before).

New costs, stated plainly:

- libcef is a large dependency with a per-platform distribution (`libcef.so`, `locales/`,
  `icudtl.dat`); packaging is a flake rule, not a download in a build script.
- The extension ecosystem is no longer available as an extension point. Hooks and ad rules become
  our own surfaces (`OnBeforeBrowse`, `OnBeforeResourceLoad`), fed by the store.
- We now own the crash surface of a browser's UI thread. Renderer crashes stay isolated by CEF's
  process model; the UI thread has to stay thin (see ADR-0002).
- One process means one display requirement for anything that renders; headless use is a mode, not
  the default shape.
