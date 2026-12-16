// Console adapters over the shared widgets in widgets.ts. The page-side status bar binds the same
// RankFuse/Capsule/Plus/TagPicker/openPicker; this file only supplies the console's own options
// (chip class, downward/row card placement, title tooltips).

import {
  RankFuse, Capsule, plusSvg, pickerRows, openPicker,
  type PickerRow, type PickerHandle,
} from "./widgets.js";

export { pickerRows, plusSvg };
export type { PickerRow, PickerHandle };

export function rankFuse(o: any): HTMLElement {
  return RankFuse({
    kind: o.kind,
    label: o.label,
    chipClass: o.chipClass,
    axisClass: o.axisClass,
    tint: o.tint,
    horizontal: o.horizontal,
    place: "down",
    title: o.label,
    hint: false,
    quick: o.quick,
    value: o.value,
    onSet: o.onSet,
  });
}

export function capsule(path: string, leafOnly: boolean, onRemove?: () => void): HTMLElement {
  return Capsule({ path, leafOnly, onRemove, title: path, hint: false });
}

export function openTagPicker(anchor: HTMLElement, opts: {
  rows: PickerRow[];
  chosen: Set<number>;
  onToggle: (id: number) => void;
  dir?: "down" | "up";
  onClose?: () => void;
}): PickerHandle {
  return openPicker(anchor, {
    rows: opts.rows,
    chosen: opts.chosen,
    onToggle: opts.onToggle,
    dir: opts.dir || "down",
    placement: "auto",
    onClose: opts.onClose,
  });
}
