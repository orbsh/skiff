// Settings — the console's view of the keys a running extension can change.
//
// One section per config.kdl group, one row per key. The control is the type:
// colour panel, slider, number, two-sided capsule switch, or text. There is no
// Save button — every edit goes to `/setting_set` as it happens. `/setting_ls`
// seeds the rows; a refused write (or a successful section reset) pulls once so
// the screen stops showing a value the store does not hold.

import type { Scope } from "./api.js";
import type { View } from "./view.js";
import {
  el,
  show,
  txt,
  into,
  createSignal,
  createEffect,
  createMemo,
} from "./dom.js";

interface SettingRow {
  group: string;
  groupLabel?: string;
  groupHelp?: string;
  name: string;
  label?: string;
  key: string;
  control: string;
  min?: number;
  max?: number;
  step?: number;
  options?: string[] | null;
  help?: string;
  value?: any;
  override?: string;
}

// ================= colour =================

type Terms = [number, number, number, number];

function clamp(v: number, lo: number, hi: number): number {
  if (v < lo) return lo;
  if (v > hi) return hi;
  return v;
}

function mod360(v: number): number {
  const r = v % 360;
  const out = r < 0 ? r + 360 : r;
  return out === 0 ? 0 : out;
}

function parseF64(text: string): number | null {
  const t = text.trim();
  if (!t) return null;
  const n = Number(t);
  return Number.isFinite(n) ? n : null;
}

function srgbToLinear(c: number): number {
  if (c <= 0.04045) return c / 12.92;
  return Math.pow((c + 0.055) / 1.055, 2.4);
}

function rgbToOklch(r: number, g: number, b: number): [number, number, number] {
  const lr = srgbToLinear(r);
  const lg = srgbToLinear(g);
  const lb = srgbToLinear(b);
  const l = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
  const m = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
  const s = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb;
  const l_ = Math.cbrt(l);
  const m_ = Math.cbrt(m);
  const s_ = Math.cbrt(s);
  const okL = 0.2104542553 * l_ + 0.793617785 * m_ - 0.0040720468 * s_;
  const okA = 1.9779984951 * l_ - 2.428592205 * m_ + 0.4505937099 * s_;
  const okB = 0.0259040371 * l_ + 0.7827717662 * m_ - 0.808675766 * s_;
  const c = Math.sqrt(okA * okA + okB * okB);
  const h = c < 1e-6 ? 0 : mod360((Math.atan2(okB, okA) * 180) / Math.PI);
  return [clamp(okL, 0, 1), c, h];
}

function hslToRgb(h: number, s: number, l: number): [number, number, number] {
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const hp = h / 60;
  const x = c * (1 - Math.abs((hp % 2) - 1));
  let r = 0;
  let g = 0;
  let b = 0;
  switch (Math.trunc(hp)) {
    case 0:
      r = c; g = x; b = 0;
      break;
    case 1:
      r = x; g = c; b = 0;
      break;
    case 2:
      r = 0; g = c; b = x;
      break;
    case 3:
      r = 0; g = x; b = c;
      break;
    case 4:
      r = x; g = 0; b = c;
      break;
    default:
      r = c; g = 0; b = x;
      break;
  }
  const m = l - c / 2;
  return [r + m, g + m, b + m];
}

function hexDigit(ch: string): number | null {
  if (!/^[0-9a-fA-F]$/.test(ch)) return null;
  return parseInt(ch, 16);
}

function parseChannels(body: string): Terms | null {
  const t = body.trim();
  if (t.startsWith("#")) {
    const digits = Array.from(t.slice(1));
    const one = (ch: string): number | null => {
      const d = hexDigit(ch);
      return d === null ? null : d / 15;
    };
    const two = (a: string, b: string): number | null => {
      const da = hexDigit(a);
      const db = hexDigit(b);
      if (da === null || db === null) return null;
      return (da * 16 + db) / 255;
    };
    if (digits.length === 3) {
      const r = one(digits[0]);
      const g = one(digits[1]);
      const b = one(digits[2]);
      if (r === null || g === null || b === null) return null;
      return [r, g, b, 1];
    }
    if (digits.length === 6) {
      const r = two(digits[0], digits[1]);
      const g = two(digits[2], digits[3]);
      const b = two(digits[4], digits[5]);
      if (r === null || g === null || b === null) return null;
      return [r, g, b, 1];
    }
    if (digits.length === 8) {
      const r = two(digits[0], digits[1]);
      const g = two(digits[2], digits[3]);
      const b = two(digits[4], digits[5]);
      const a = two(digits[6], digits[7]);
      if (r === null || g === null || b === null || a === null) return null;
      return [r, g, b, a];
    }
    return null;
  }
  let inner: string;
  if (t.startsWith("rgba(")) inner = t.slice(5);
  else if (t.startsWith("rgb(")) inner = t.slice(4);
  else return null;
  const nums = inner
    .replace(/\)+$/, "")
    .replace(/[,\/]/g, " ")
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .map((p) => p.replace(/%+$/, ""));
  if (nums.length < 3) return null;
  const r = parseF64(nums[0]);
  const g = parseF64(nums[1]);
  const b = parseF64(nums[2]);
  if (r === null || g === null || b === null) return null;
  let a = 1;
  if (nums.length >= 4) {
    const av = parseF64(nums[3]);
    if (av !== null) a = av > 1 ? av / 255 : av;
  }
  return [r / 255, g / 255, b / 255, clamp(a, 0, 1)];
}

function parseColor(input: string): Terms | null {
  const t = input.trim();
  let inner: string | null = null;
  if (t.startsWith("oklch(")) inner = t.slice(6);
  else if (t.startsWith("oklcha(")) inner = t.slice(7);
  if (inner !== null) {
    const parts: number[] = [];
    for (const tok of inner
      .replace(/\)+$/, "")
      .replace(/[,\/]/g, " ")
      .trim()
      .split(/\s+/)
      .filter(Boolean)) {
      const n = parseF64(tok.replace(/%+$/, ""));
      if (n !== null) parts.push(n);
    }
    if (parts.length < 3) return null;
    let l = parts[0];
    if (l > 1.5) l /= 100;
    let a = parts.length >= 4 ? parts[3] : 1;
    if (a > 1) a /= 100;
    return [clamp(l, 0, 1), Math.max(0, parts[1]), mod360(parts[2]), clamp(a, 0, 1)];
  }
  inner = null;
  if (t.startsWith("hsl(")) inner = t.slice(4);
  else if (t.startsWith("hsla(")) inner = t.slice(5);
  if (inner !== null) {
    const parts = inner
      .replace(/\)+$/, "")
      .replace(/[,\/]/g, " ")
      .trim()
      .split(/\s+/)
      .filter(Boolean)
      .map((p) => p.replace(/%+$/, ""));
    if (parts.length < 3) return null;
    const h = parseF64(parts[0]);
    const sat = parseF64(parts[1]);
    const lig = parseF64(parts[2]);
    if (h === null || sat === null || lig === null) return null;
    let a = 1;
    if (parts.length >= 4) {
      const av = parseF64(parts[3]);
      if (av !== null) a = av;
    }
    const [r, g, b] = hslToRgb(
      mod360(h),
      clamp(sat / 100, 0, 1),
      clamp(lig / 100, 0, 1),
    );
    const [l, c, hh] = rgbToOklch(r, g, b);
    return [l, c, hh, clamp(a, 0, 1)];
  }
  const ch = parseChannels(t);
  if (!ch) return null;
  const [r, g, b, a] = ch;
  const [l, c, h] = rgbToOklch(r, g, b);
  return [l, c, h, a];
}

function num(v: number, decimals: number): string {
  if (decimals === 0) return v.toFixed(0);
  const s = v.toFixed(decimals);
  const dot = s.indexOf(".");
  if (dot < 0) return s;
  const int = s.slice(0, dot);
  const frac = s.slice(dot + 1).replace(/0+$/, "");
  return frac ? `${int}.${frac}` : int;
}

function literal([l, c, h, a]: Terms): string {
  const body = `${num(l, 3)} ${num(c, 3)} ${num(h, 0)}`;
  if (a >= 0.999) return `oklch(${body})`;
  return `oklch(${body} / ${num(a, 2)})`;
}

function swatchStyle(terms: Terms): string {
  return (
    "width:18px;height:18px;border-radius:4px;flex:0 0 auto;" +
    "border:1px solid var(--border,oklch(0.387 0 0));" +
    `background:${literal(terms)};cursor:pointer;`
  );
}

// ================= paint on the track =================

function hueRamp([l, c, _h, a]: Terms): string {
  const stops: string[] = [];
  for (let i = 0; i <= 12; i++) {
    stops.push(
      `oklch(${num(l, 3)} ${num(Math.max(c, 0.01), 3)} ${i * 30}deg / ${num(a, 2)})`,
    );
  }
  return `linear-gradient(to right, ${stops.join(", ")})`;
}

function chromaRamp([l, _c, h, a]: Terms): string {
  return (
    `linear-gradient(to right, oklch(${num(l, 3)} 0 ${num(h, 0)} / ${num(a, 2)}), ` +
    `oklch(${num(l, 3)} 0.4 ${num(h, 0)} / ${num(a, 2)}))`
  );
}

function lightnessRamp([_l, c, h, a]: Terms): string {
  return (
    `linear-gradient(to right, oklch(0 ${num(c, 3)} ${num(h, 0)} / ${num(a, 2)}), ` +
    `oklch(1 ${num(c, 3)} ${num(h, 0)} / ${num(a, 2)}))`
  );
}

function alphaRamp([l, c, h]: Terms): string {
  return (
    "repeating-conic-gradient(oklch(0.786 0 0) 0% 25%, oklch(0.961 0 0) 0% 50%) 0 0 / 8px 8px, " +
    `linear-gradient(to right, oklch(${num(l, 3)} ${num(c, 3)} ${num(h, 0)} / 0), ` +
    `oklch(${num(l, 3)} ${num(c, 3)} ${num(h, 0)} / 1))`
  );
}

// ================= rows =================

function rawValue(v: any): string {
  if (v == null) return "";
  if (typeof v === "string") return v;
  try {
    return JSON.stringify(v);
  } catch {
    return String(v);
  }
}

function errorText(e: any): string {
  return e instanceof Error ? e.message : String(e);
}

// A capsule switch: every label sits in one pill and the filled knob slides behind the chosen
// segment. With two labels the whole pill flips to the other end; with three or more the clicked
// segment is picked, so the middle option (for example "both") can sit between its two sides.
function segmented(labels: string[], initial: number, onPick: (index: number) => void): HTMLElement {
  const [at, setAt] = createSignal(Math.max(0, Math.min(labels.length - 1, initial)));
  const many = labels.length > 2;
  const knob = el("span", { class: "set-seg-knob" });
  const pick = (next: number) => {
    if (next === at()) return;
    setAt(next);
    onPick(next);
  };
  const props: any = {
    type: "button",
    class: "set-seg",
    onClick: (ev: MouseEvent) => {
      if (!many) return pick(at() === 0 ? 1 : 0);
      const rect = track.getBoundingClientRect();
      const step = Math.max(1, (rect.width - 6) / labels.length);
      const next = Math.max(0, Math.min(labels.length - 1, Math.floor((ev.clientX - rect.left - 3) / step)));
      pick(next);
    },
  };
  if (many) props.role = "radiogroup";
  else {
    props.role = "switch";
    props["aria-checked"] = () => (at() === 1 ? "true" : "false");
  }
  const track = el(
    "button",
    props,
    knob,
    labels.map((label, i) =>
      el("span", { class: () => "set-seg-opt" + (at() === i ? " on" : ""), "data-seg": i }, label),
    ),
  );
  track.style.setProperty("--seg-n", String(labels.length));
  track.style.setProperty("--seg-ch", String(Math.max(1, ...labels.map((label) => label.length))));
  createEffect(() => {
    knob.style.transform = `translateX(${at() * 100}%)`;
  });
  return track;
}

function crowRow(
  label: string,
  max: number,
  step: number,
  value: () => number,
  set: (n: number) => void,
  paint: () => string,
  onPut: () => void,
): HTMLElement {
  const range = el("input", {
    class: "crange",
    type: "range",
    min: "0",
    max: String(max),
    step: String(step),
    value: () => num(value(), 3),
    style: () => `background:${paint()};`,
    onInput: (ev: Event) => {
      const n = parseF64((ev.currentTarget as HTMLInputElement).value);
      if (n !== null) {
        set(n);
        onPut();
      }
    },
  });
  return el(
    "div",
    { class: "crow" },
    el("span", { class: "clabel" }, label),
    range,
    el("span", { class: "cnum" }, txt(() => num(value(), 2))),
  );
}

/** One colour well: the swatch and literal stay put; hovering the field (or pinning it by clicking
 *  the swatch) opens the channel panel. Reused by single-colour settings and by colour lists such
 *  as the progress bar's two stops, where each stop gets its own well side by side. */
function colorField(raw: string, save: (value: string) => void): { el: HTMLElement; toggle: () => void } {
  const start: Terms = parseColor(raw) ?? [0.6, 0, 0, 1];
  const [l, setL] = createSignal(start[0]);
  const [c, setC] = createSignal(start[1]);
  const [h, setH] = createSignal(start[2]);
  const [a, setA] = createSignal(start[3]);
  const [text, setText] = createSignal(raw);
  const [pinned, setPinned] = createSignal(false);
  const toggle = () => setPinned(!pinned());

  const put = () => {
    const v = literal([l(), c(), h(), a()]);
    setText(v);
    save(v);
  };

  const panel = el(
    "div",
    { class: "cpanel" },
    el(
      "div",
      { class: "chead" },
      el("button", {
        class: "cswatch",
        type: "button",
        title: "click to keep the panel open",
        style: () => swatchStyle([l(), c(), h(), a()]),
        onClick: toggle,
      }),
      el("span", { class: "clit" }, txt(() => text())),
    ),
    el(
      "div",
      { class: "cbody" },
      crowRow(
        "L",
        1.0,
        0.005,
        () => l(),
        setL,
        () => lightnessRamp([l(), c(), h(), a()]),
        put,
      ),
      crowRow(
        "C",
        0.4,
        0.005,
        () => c(),
        setC,
        () => chromaRamp([l(), c(), h(), a()]),
        put,
      ),
      crowRow(
        "H",
        360.0,
        1.0,
        () => h(),
        setH,
        () => hueRamp([l(), c(), h(), a()]),
        put,
      ),
      crowRow(
        "A",
        1.0,
        0.01,
        () => a(),
        setA,
        () => alphaRamp([l(), c(), h(), a()]),
        put,
      ),
    ),
  );

  return {
    el: el("div", { class: () => "cfield" + (pinned() ? " pin" : "") }, panel),
    toggle,
  };
}

function normalizeRows(answer: any): SettingRow[] {
  const raw = Array.isArray(answer?.settings) ? answer.settings : [];
  return raw.map((r: any) => ({
    group: typeof r?.group === "string" ? r.group : "",
    groupLabel: typeof r?.groupLabel === "string" ? r.groupLabel : undefined,
    groupHelp: typeof r?.groupHelp === "string" ? r.groupHelp : undefined,
    name: typeof r?.name === "string" ? r.name : "",
    label: typeof r?.label === "string" ? r.label : undefined,
    key: typeof r?.key === "string" ? r.key : "",
    control: typeof r?.control === "string" ? r.control : "",
    min: typeof r?.min === "number" ? r.min : undefined,
    max: typeof r?.max === "number" ? r.max : undefined,
    step: typeof r?.step === "number" ? r.step : undefined,
    options: Array.isArray(r?.options) ? r.options.filter((x: any) => typeof x === "string") : null,
    help: typeof r?.help === "string" ? r.help : undefined,
    value: r?.value,
    override: typeof r?.override === "string" ? r.override : undefined,
  }));
}

function groupRows(rows: SettingRow[]): [string, SettingRow[]][] {
  const out: [string, SettingRow[]][] = [];
  const byGroup = new Map<string, SettingRow[]>();
  for (const r of rows) {
    let list = byGroup.get(r.group);
    if (!list) {
      list = [];
      byGroup.set(r.group, list);
      out.push([r.group, list]);
    }
    list.push(r);
  }
  return out;
}

// Related keys share a line: the settings page is a reading surface, not one control per paragraph.
// Each inner array is one visual row; keys the server sends that are not named here fall back to
// their own row in file order, so adding a config key never makes it disappear from the page.
const LINE_LAYOUT: Record<string, string[][]> = {
  strip: [
    ["stripWidth", "stripInset"],
    ["stripLength"],
    ["stripCorner", "stripGradient"],
    ["stripActive"],
  ],
  status: [
    ["statusFont", "statusHeight"],
    ["statusFg", "statusBg"],
    ["insertFg", "insertBg"],
    ["statusBlur", "statusActions"],
  ],
  hint: [
    ["hintPrefixBg", "hintPrefixTimeout"],
    ["hintFg", "hintBg"],
    ["hintBorderColor", "hintBorderWidth"],
    ["hintBlur", "hintFontSize"],
    ["hintChars", "hintHand"],
    ["hintOpacity", "hintTextUpper"],
  ],
  console: [
    ["consoleBg", "consoleFg"],
    ["consolePanel", "consoleChip"],
    ["consoleLine", "consoleMuted"],
  ],
  scroll: [
    ["scrollStepLines", "pageOverlapPercent"],
    ["pageBreakColor"],
    ["scrollbarWidth", "scrollbarInset"],
    ["scrollbarColor"],
  ],
  command: [["cmdBg", "cmdFg"], ["cmdOpacity", "cmdScrollbar"]],
  find: [["findBg", "findFg"], ["findOpacity"]],
  progress: [["progressHeight"], ["progressColors"]],
  sequence: [["seqTimeout"]],
  title: [["thumbnails"], ["thumbWidth", "thumbQuality"], ["indent", "consoleRowTagPath"]],
  actions: [["consoleTagPath"]],
  browser: [["browserSearch"]],
};

function layoutRows(group: string, rows: SettingRow[]): SettingRow[][] {
  const byKey = new Map(rows.map((r) => [r.key, r] as const));
  const out: SettingRow[][] = [];
  const used = new Set<string>();
  for (const line of LINE_LAYOUT[group] ?? []) {
    const cells = line
      .map((key) => byKey.get(key))
      .filter((r): r is SettingRow => r !== undefined);
    if (!cells.length) continue;
    out.push(cells);
    for (const cell of cells) used.add(cell.key);
  }
  for (const row of rows) if (!used.has(row.key)) out.push([row]);
  return out;
}

export function mount(scope: Scope): View {
  const [rows, setRows] = createSignal<SettingRow[]>([]);
  const [err, setErr] = createSignal("");
  const [configKdl, setConfigKdl] = createSignal("");
  const [importMode, setImportMode] = createSignal("merge");
  const [showIo, setShowIo] = createSignal(false);

  const exportConfig = () => {
    scope.request("/config_export", {}).then(
      (answer: any) => {
        setConfigKdl(String(answer?.kdl ?? ""));
        setErr("");
        setShowIo(true);
      },
      (e: any) => setErr(errorText(e)),
    );
  };

  const importConfig = () => {
    void scope.verb("/config_import", { kdl: configKdl(), mode: importMode() }).then(
      () => {
        setErr("");
        schedulePull();
      },
      (e: any) => setErr(errorText(e)),
    );
  };

  let alive = true;
  let timer: any = null;
  let requestSeq = 0;

  async function pullNow(): Promise<void> {
    const seq = ++requestSeq;
    try {
      const answer = await scope.request("/setting_ls", {});
      if (!alive || seq !== requestSeq) return;
      setRows(normalizeRows(answer));
      setErr("");
    } catch (e: any) {
      if (!alive || seq !== requestSeq) return;
      setErr(errorText(e));
    }
  }

  function schedulePull(delay = 150): void {
    if (!alive) return;
    if (timer != null) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      void pullNow();
    }, delay);
  }

  function post(path: string, body: any): void {
    void scope.verb(path, body).then(
      () => {
        if (!alive) return;
        setErr("");
        if (path === "/setting_reset") schedulePull();
      },
      (e: any) => {
        if (!alive) return;
        setErr(errorText(e));
        schedulePull();
      },
    );
  }

  function rowView(row: SettingRow): HTMLElement {
    const raw = rawValue(row.value);
    const control = row.control || "";
    const swap = control !== "color" && control !== "colors" && control !== "slider";
    const [pin, setPin] = createSignal(false);
    const [typing, setTyping] = createSignal(false);
    const togglePin = () => setPin(!pin());
    let toggleColor: (() => void) | null = null;
    const save = (value: string) => post("/setting_set", { key: row.key, value });

    let body: HTMLElement;

    if (control === "color") {
      const field = colorField(raw, save);
      toggleColor = field.toggle;
      body = field.el;
    } else if (control === "colors") {
      const parts = raw
        .split(",")
        .map((part) => part.trim())
        .filter(Boolean);
      const colors = parts.length ? parts : ["", ""];
      const fields = colors.map((part, i) =>
        colorField(part, (value) => {
          colors[i] = value;
          save(colors.join(", "));
        }),
      );
      body = el(
        "div",
        { class: "set-slot colors" },
        fields.map((field) => field.el),
      );
    } else if (control === "slider") {
      const min = row.min ?? 0;
      const max = row.max ?? 100;
      const step = row.step ?? 1;
      const initial = parseF64(raw) ?? min;
      const [v, setV] = createSignal(initial);
      let numInput: HTMLInputElement | null = null;

      const range = el("input", {
        type: "range",
        min: String(min),
        max: String(max),
        step: String(step),
        value: () => num(v(), 2),
        onInput: (ev: Event) => {
          const n = parseF64((ev.currentTarget as HTMLInputElement).value);
          if (n !== null) {
            setV(n);
            if (numInput && document.activeElement !== numInput) {
              numInput.value = num(n, 2);
            }
            save(num(n, 2));
          }
        },
      });

      numInput = el("input", {
        class: "inplace num",
        type: "number",
        min: String(min),
        max: String(max),
        step: String(step),
        value: num(initial, 2),
        onInput: (ev: Event) => {
          const n = parseF64((ev.currentTarget as HTMLInputElement).value);
          if (n !== null) {
            setV(n);
            save(num(n, 2));
          }
        },
        onBlur: (ev: FocusEvent) => {
          const input = ev.currentTarget as HTMLInputElement;
          input.value = num(v(), 2);
          setTyping(false);
        },
      }) as HTMLInputElement;

      body = el(
        "div",
        { class: "set-slot" },
        el(
          "span",
          {
            class: "set-val",
            title: "double-click to type a number",
            onDblClick: () => setTyping(true),
          },
          txt(() => num(v(), 2)),
        ),
        el("div", { class: "set-edit" }, range),
        numInput,
      );
    } else if (control === "int") {
      const [v, setV] = createSignal(raw);
      body = el(
        "div",
        { class: "set-slot" },
        el("span", { class: "set-val" }, txt(() => v())),
        el("input", {
          class: "inplace num",
          type: "number",
          value: raw,
          onInput: (ev: Event) => {
            const t = (ev.currentTarget as HTMLInputElement).value;
            setV(t);
            save(t);
          },
        }),
      );
    } else if (control === "bool") {
      const labels = Array.isArray(row.options) && row.options.length === 2 ? row.options : ["off", "on"];
      const initial = raw === "true" || raw === "1" ? 1 : 0;
      body = el(
        "div",
        { class: "set-slot" },
        segmented(labels, initial, (i) => save(String(i === 1))),
      );
    } else if (control === "choice") {
      const options = Array.isArray(row.options) && row.options.length ? row.options : [raw];
      const initial = Math.max(0, options.indexOf(raw));
      const shown = row.key === "uiLanguage"
        ? options.map((o) => (o === "zh" ? "中文" : o === "en" ? "English" : o))
        : options;
      if (options.length > 1) {
        body = el(
          "div",
          { class: "set-slot" },
          segmented(shown, initial, (i) => save(options[i])),
        );
      } else {
        const [v, setV] = createSignal(options[initial] ?? raw);
        body = el(
          "div",
          { class: "set-slot" },
          el("span", { class: "set-val" }, txt(() => v())),
          el(
            "select",
            {
              class: "inplace text",
              onChange: (ev: Event) => {
                const val = (ev.currentTarget as HTMLSelectElement).value;
                setV(val);
                save(val);
              },
            },
            ...options.map((o) =>
              el("option", { value: o, selected: o === (options[initial] ?? raw) }, o),
            ),
          ),
        );
      }
    } else {
      // text, colour lists, and anything the colour field could not read
      const [v, setV] = createSignal(raw);
      body = el(
        "div",
        { class: "set-slot" },
        el("span", { class: "set-val" }, txt(() => {
          const t = v();
          return t.length ? t : "—";
        })),
        el("input", {
          class: "inplace text",
          type: "text",
          spellcheck: "false",
          value: raw,
          onInput: (ev: Event) => {
            const t = (ev.currentTarget as HTMLInputElement).value;
            setV(t);
            save(t);
          },
        }),
      );
    }

    const help = row.help ?? "";
    return el(
      "div",
      {
        class: () => {
          let cls = "set-row";
          if (control === "colors") cls += " colors";
          if (swap) cls += " swap";
          if (pin()) cls += " pin";
          if (typing()) cls += " typing";
          return cls;
        },
        "data-key": row.key,
      },
      el(
        "div",
        { class: "set-main" },
        el(
          "span",
          {
            class: "set-name",
            title: control === "colors" ? "" : "click to keep the editor open",
            onClick: control === "colors" ? undefined : (toggleColor ?? togglePin),
          },
          row.label || row.name,
        ),
        body,
      ),
      help ? el("div", { class: "set-help" }, help) : null,
    );
  }

  function lineView(rows: SettingRow[]): HTMLElement {
    return el(
      "div",
      { class: "set-line" + (rows.length === 1 ? " one" : "") },
      rows.map(rowView),
    );
  }

  function sectionView(group: string, rs: SettingRow[]): HTMLElement {
    const title = rs[0]?.groupLabel || group;
    const intro = rs[0]?.groupHelp || "";
    return el(
      "section",
      { class: "set-sec", "data-group": group },
      el(
        "h3",
        null,
        title,
        el(
          "button",
          {
            class: "set-reset",
            title: "Reset every setting in this section to its file default",
            onClick: () => post("/setting_reset", { group }),
          },
          "\u21ba",
        ),
      ),
      intro ? el("div", { class: "set-help set-group-help" }, intro) : null,
      layoutRows(group, rs).map(lineView),
    );
  }

  const holder = el("span", { style: "display:contents" });
  const sections = createMemo(() => groupRows(rows()));
  createEffect(() => {
    into(
      holder,
      sections().map(([group, rs]) => sectionView(group, rs)),
    );
  });

  const wrap = el(
    "div",
    { class: "set-wrap" },
    show(
      () => err() !== "",
      () => el("div", { class: "hk-err" }, txt(() => err())),
    ),
    holder,
    el(
      "div",
      { class: "set-foot" },
      el("button", { class: "b", onClick: exportConfig }, "export KDL"),
      el(
        "button",
        { class: "b", onClick: () => setShowIo(!showIo()) },
        txt(() => showIo() ? "hide KDL" : "import KDL"),
      ),
      " Changes are saved as you make them. The proxy and search URL are store settings now; the config " +
        "surface (settings, keybindings, modifiers, hooks, adblock, extractors) exports and imports as sparse KDL.",
    ),
    show(
      () => showIo(),
      () => el(
        "div",
        { class: "hk-edit set-io" },
        el(
          "textarea",
          {
            class: "hk-code-in",
            spellcheck: "false",
            placeholder: "paste KDL here or export first",
            onInput: (ev: Event) => setConfigKdl((ev.target as HTMLTextAreaElement).value),
          },
          txt(() => configKdl()),
        ),
        el(
          "div",
          { class: "hk-f" },
          el(
            "button",
            {
              class: "b",
              title: "merge: replace only rows named in the KDL; overwrite: clear the config surface first",
              onClick: () => setImportMode(importMode() === "merge" ? "overwrite" : "merge"),
            },
            txt(() => `mode: ${importMode()}`),
          ),
          el("button", { class: "b", onClick: importConfig }, "import KDL"),
        ),
      ),
    ),
  );

  schedulePull();

  return {
    el: wrap,
    destroy() {
      alive = false;
      if (timer != null) {
        clearTimeout(timer);
        timer = null;
      }
    },
  };
}
