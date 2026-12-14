# mudra's design record, kept here

skiff is mudra's successor: same store, same tag forest, same console, a renderer of its own. The
thinking that produced mudra is still the thinking skiff runs on — the reading surface, the paging, the
tags-instead-of-favorites argument, the extension bus. Those documents live here, copied on 2026-12-14,
with their Chinese twins where mudra had one.

They are **lineage, not instruction**. Each file carries that note at the top, and it matters most for
the transport decisions: mudra reached its console over a static port and a WebSocket because chromium was
someone else's process. skiff owns the renderer (ADR-0001) and replaced both (ADR-0002, ADR-0004), so
where a copied document describes ports, routes or CEF-less IPC, skiff's own ADRs win.

| Document | What it is | Languages |
|---|---|---|
| `README.md` / `README.zh-CN.md` | the project's argument: why a browser that is also a reading tool | en, zh |
| `ADR-ingestion-first.md` (+zh) | reading as the primary act; the console holds thousands, a window holds one | en, zh |
| `ADR-no-favorites.md` (+zh) | favorites are a second taxonomy; tags already are one | en, zh |
| `ADR-page-break-marker.md` (+zh) | paging keeps a share of the previous screen | en, zh |
| `ADR-extension-protocol.md` (+zh) | the extension bus: frames, verdicts, budgets | en, zh |
| `ADR-self-maintained-extension.md` | the extension is ours, not a store install | en |
| `ADR-rust-fullstack.md` | one language across store, console and daemon | en |
| `PANEL.md` | the console: seven surfaces, the rail, the two configuration faces | zh |
| `KEYS.md` | the keymap and the reasoning per cluster | zh |
| `EXTENSIONS.md` | how an extension is written and what it may answer | en |

**Waiting for a twin:** `PANEL.md` and `KEYS.md` are Chinese-only in mudra; `ADR-self-maintained-extension.md`,
`ADR-rust-fullstack.md` and `EXTENSIONS.md` are English-only. They are copied as they are rather than
half-translated; the missing twins are owed.
