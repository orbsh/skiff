// About — the build the console is running.
//
// Version and git metadata come from `about.generated.ts`, written by
// crates/skiff-panel/ui/build.sh. A build without .git has empty git metadata
// and the surface shows only its version.

import type { Scope } from "./api.js";
import type { View } from "./view.js";
import { el } from "./dom.js";
import { VERSION, SHA, SUBJECT, DIRTY } from "./about.generated.js";
export { VERSION, SHA, SUBJECT, DIRTY };

export const VIEW = "about";
export const NAME = "skiff";
export const SUB = "console";

const THEME_VARS = ["--bg", "--fg", "--panel", "--chip", "--line", "--muted"];

function themeValue(scope: Scope): string {
  const cfg = scope.config() || {};
  if (typeof cfg.theme === "string" && cfg.theme) return cfg.theme;
  const parts: string[] = [];
  for (const key of ["consoleBg", "consoleFg", "consolePanel", "consoleChip", "consoleLine", "consoleMuted"]) {
    const v = cfg[key];
    if (typeof v === "string" && v.length) parts.push(`${key}=${v}`);
  }
  if (parts.length) return parts.join(" ");
  try {
    const css = getComputedStyle(document.documentElement);
    const vars = THEME_VARS.map((name) => css.getPropertyValue(name).trim()).filter((v) => !!v);
    if (vars.length) return vars.join(" ");
  } catch {
    // no computed style outside a document
  }
  return "default";
}

function row(key: string, value: string, extraClass = ""): HTMLElement {
  const cls = extraClass ? `about-v ${extraClass}` : "about-v";
  return el(
    "div",
    { class: "about-row" },
    el("span", { class: "about-k" }, key),
    el("span", { class: cls }, value),
  );
}

export function mount(scope: Scope): View {
  const hasGit = !!SHA;
  const sha = DIRTY === "true" ? `${SHA}-dirty` : SHA;

  const body = el(
    "div",
    { class: "about-body" },
    row("version", VERSION),
    hasGit
      ? [
          row("commit", sha),
          row("subject", SUBJECT, "about-subject"),
        ]
      : el("div", { class: "about-note" }, "no git metadata in this build"),
    row("theme", themeValue(scope)),
  );

  const root = el(
    "div",
    { class: "about col" },
    el(
      "header",
      { class: "hdr" },
      el("span", { class: "about-name" }, NAME),
      el("span", { class: "about-sub" }, SUB),
    ),
    el("main", { class: "tree" }, body),
  );

  return { el: root, full: true };
}
