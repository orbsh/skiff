// Console adapters over the shared widgets in widgets.ts. The page-side status bar binds the same
// RankFuse/Capsule/Plus/TagPicker/openPicker; this file only supplies the console's own options
// (chip class, downward/row card placement, title tooltips).
import { RankFuse, Capsule, plusSvg, pickerRows, openPicker, } from "./widgets.js";
export { pickerRows, plusSvg };
export function rankFuse(o) {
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
export function capsule(path, leafOnly, onRemove) {
    return Capsule({ path, leafOnly, onRemove, title: path, hint: false });
}
export function openTagPicker(anchor, opts) {
    return openPicker(anchor, {
        rows: opts.rows,
        chosen: opts.chosen,
        onToggle: opts.onToggle,
        dir: opts.dir || "down",
        placement: "auto",
        onClose: opts.onClose,
    });
}
