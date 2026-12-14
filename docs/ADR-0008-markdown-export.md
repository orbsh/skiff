# ADR-0008 — A page becomes a file

Status: accepted (2026-12-14).

## The split

The DOM exists only in the tab, so the page does the conversion (`crates/skiff-window/src/markdown.js`,
ported from mudra's extension — it was written against real pages and there is no reason to write it twice).
skiffd owns what the page must not decide: the directory, the file name, the frontmatter. Neither side
parses the other's half: the page never learns a path, the daemon never parses HTML.

This is the second half of ADR-0007's argument. Thumbnails need a renderer because a native window exposes
no pixels; text needs nothing, because the document is already in the tab. One key (`m`) exports, and it
costs a walk of the DOM.

## What the file is

`<data>/md/<slug>.md` — next to `store/` and `thumbs/`, because an exported page is skiff's record of what
it holds, not a file dropped in the reader's home.

```markdown
---
title: "On the shape of a strip"
url: file:///…/article.html
author: "Nobody In Particular"
exported: 1797239721
---
```

Only what the page *declares* goes in: a guessed author is worse than no author. `exported` is a unix
timestamp rather than an ISO string, because formatting a date needs either a dependency or twenty lines of
civil-calendar arithmetic, and the number is unambiguous.

The file name is the title with everything that is not a letter, digit or CJK character collapsed to one
dash, cut at 80 characters — long enough for a headline, short enough that a file manager still shows the
end of the name. **One page, one file**: exporting the same page again overwrites its own copy, because a
file numbered `-2` reads as a second page.

## What it converts, and what it drops

Headings, paragraphs, bold/italic/strikethrough, inline code, links, nested ordered and unordered lists,
blockquotes, fenced code with its language, tables with a header row, images — and it drops what a document
does not want: `script`, `style`, `iframe`, form controls, media, anything `aria-hidden`, and anything the
drop list names (`nav, aside, footer, header, form, .ad`). Images that are icons or tracking pixels are
dropped by size; `data:` and `blob:` sources never enter the file.

Verified on a test article: the file contains the heading, both lists (the nested one indented), the
blockquote, the `rust` fence, the table; the `nav` text, the `footer` text and the `hidden` div are absent,
and the 1×1 `data:` image never appears.

## The rules come from the store, the conversion from the page

`/extract_for {url}` answers the layered rule for one url — built-in defaults, then the config file's
`extract { }` group and its per-host entries (broadest suffix first), then the store's managed rows:
a `site:<host>` row wins over the `tpl:<name>` template it names, and a field a row leaves empty keeps
whatever the layer below said. That is mudrad's layering, ported unchanged, because it is the part that
was already right: a file ships defaults, and the hand that can click (the console's extractor view) wins.

The page asks before it converts — it cannot read the store — and the daemon never parses HTML. The same
split as the file itself, one level up.

What a rule can change: the content chain, the drop list, `images` (`keep | drop | link` — `link` keeps the
document readable without carrying a hundred inline pictures), `links` (`keep | strip`), the size floors,
whether the title becomes the document's first `# ` line, which meta fields travel, and the file name
pattern (`{title}`, `{host}`, `{date}`).

Verified on a served page with two rows set: `tpl:article` (`content: div.body`, `h1: 1`,
`filename: {date}-{title}`) and `site:127.0.0.1` (`images: drop`, `links: strip`). The file lands as
`2026-12-14-Rule-check.md`, its body is the `div.body` text only — the header, the outer `article` and the
footer are gone — the link is reduced to its text, and the document opens with `# Rule check`. A pattern
that names no token falls back to the title; a `file:` url matches no site row, which is the right answer:
a local file has no host to have rules about.

## Not this path

AI processing. The export writes a file; whatever reads that file (a summariser, an agent, an external
service) is a separate process with no browser in it. Keeping that boundary is why this ADR stops at a file
and a path in the answer.
