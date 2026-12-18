// Page-side entry: bundle the shared widgets (widgets.ts) into one classic script that the browser
// process injects before statusui.js. statusui.js adds the page-only stylesheet, Controls/TagPill
// wrappers and the mount/skin entry, then publishes window.SkiffUI as before.

import {
  Mark, Pin, RankFuse, Capsule, Plus, TagPicker, openPicker, pickerRows,
  rankMark, plusSvg, svgOf, commentGlyph,
} from "./src/widgets.js";

(window as any).SkiffWidgets = {
  Mark, Pin, RankFuse, Capsule, Plus, TagPicker, openPicker, pickerRows,
  rankMark, plusSvg, svgOf, commentGlyph,
};
