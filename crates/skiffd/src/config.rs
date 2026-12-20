//! KDL config loader — port of `skifflib/config.py` (behavioral spec).
//!
//! Two layers: the repo-shipped default `config.kdl` (ships beside the
//! `frontend/` dir — `SKIFF_FRONTEND_DIR`'s parent, see
//! `daemon::config_default_path`; the NixOS install symlinks the config
//! dir into the repo tree, so it is the same file Python resolves via
//! `__file__`'s parent) and the user layer `~/.config/skiff/config.kdl`.
//! User layer overrides per key; the
//! `keys` group merges PER-KEY (a flat dict.update would replace the
//! whole keymap — the bug the Python side caught in testing). Unknown
//! groups/keys are ignored (forward compatibility).
//!
//! The kdl-py quirks this replaces (per the migration note): kdl-rs
//! parses integers as `KdlValue::Integer` and accepts bare identifier
//! arguments, so no post-hoc float coercion table and no quoting
//! requirement. Bool spelling follows the shared file's kdl-py convention
//! (bare `true`/`false`) — the `v1-fallback` feature on the kdl
//! dependency makes that parse. The float→int convergence point becomes
//! a typed read: integer-valued settings accept `Integer` or a
//! whole-number `Float` (a user hand-writing `16.0`) and emit a JSON
//! integer.

use serde_json::{Value, json};

/// group -> (child name -> flat key name), aligned with
/// frontend/shared/lib.js MudraConfig.defaults. Keys outside the table
/// are ignored (forward compatibility, same as Python).
const GROUP_TABLES: &[(&str, &[(&str, &str)])] = &[
    (
        // The strip's rail: the thin indicator column at the left edge (ADR-0006). Its
        // numbers and switches are the whole of its design; ordinary page content is never
        // shifted for it (only the console's own panel leaves it room).
        "strip",
        &[
            ("width", "stripWidth"),
            ("inset", "stripInset"),
            ("length", "stripLength"),
            ("corner", "stripCorner"),
            ("gradient", "stripGradient"),
            ("active", "stripActive"),
        ],
    ),
    (
        // The strip's group is spelled the way its keys are: someone who knows
        // `statusFg` reads `status { fg … }` and never has to learn a second name.
        "status",
        &[
            ("font", "statusFont"),
            ("height", "statusHeight"),
            ("fg", "statusFg"),
            ("bg", "statusBg"),
            ("insertFg", "insertFg"),
            ("insertBg", "insertBg"),
            ("blur", "statusBlur"),
            ("actions", "statusActions"),
        ],
    ),
    (
        "hint",
        &[
            // the labels' own pair lives with the labels: `status` is the chip,
            // and a reader tuning hints should not have to look there
            ("fg", "hintFg"),
            ("bg", "hintBg"),
            ("prefixBg", "hintPrefixBg"),
            ("prefixTimeout", "hintPrefixTimeout"),
            ("borderColor", "hintBorderColor"),
            ("borderWidth", "hintBorderWidth"),
            ("blur", "hintBlur"),
            ("chars", "hintChars"),
            ("hand", "hintHand"),
            ("fontSize", "hintFontSize"),
            ("opacity", "hintOpacity"),
            // the label's case is the label's: a hint is a keycap, and a keycap
            // reads `A` or `a` by the reader's taste, not the rail's
            ("textUpper", "hintTextUpper"),
        ],
    ),
    (
        // The panel's rail: the strip of surface names down one edge. It is its own
        // group — two switches about the chrome, nothing a page ever sees.
        "rail",
        &[],
    ),
    (
        // The console's own theme: the page it draws itself on. Colours only —
        // geometry is the stylesheet's business, and a knob per padding is a
        // knob nobody turns.
        "console",
        &[
            ("bg", "consoleBg"),
            ("fg", "consoleFg"),
            ("panel", "consolePanel"),
            ("chip", "consoleChip"),
            ("line", "consoleLine"),
            ("muted", "consoleMuted"),
        ],
    ),
    (
        "scroll",
        &[
            ("stepLines", "scrollStepLines"),
            ("overlapPercent", "pageOverlapPercent"),
            // the page-break marker's colour: paper yellow unless the page needs
            // something else, in which case it is the one line you tune
            ("markColor", "pageBreakColor"),
            ("scrollbarWidth", "scrollbarWidth"),
            ("scrollbarInset", "scrollbarInset"),
            ("scrollbarColor", "scrollbarColor"),
        ],
    ),
    (
        // The reader's own presentation: PDF pages and EPUB chapters (ADR-0012).
        "reader",
        &[
            ("fontSize", "readerFontSize"),
            ("lineWidth", "readerLineWidth"),
            ("theme", "readerTheme"),
            ("zoom", "readerZoom"),
            ("remoteAssets", "readerRemoteAssets"),
        ],
    ),
    (
        "command",
        &[
            ("bg", "cmdBg"),
            ("fg", "cmdFg"),
            ("opacity", "cmdOpacity"),
            ("scrollbar", "cmdScrollbar"),
        ],
    ),
    (
        // The in-page find bar's own palette. Kept separate from `command` so a
        // reader can tint the search box without re-tinting the omnibar.
        "find",
        &[
            ("bg", "findBg"),
            ("fg", "findFg"),
            ("opacity", "findOpacity"),
        ],
    ),
    (
        // The index search's results-walk keys. The console's page reads them,
        // not the global pre-key table: they are live only while results are
        // being walked, so n and p do not steal keys from ordinary pages.
        "search",
        &[("next", "searchNext"), ("prev", "searchPrev")],
    ),
    (
        "progress",
        &[("height", "progressHeight"), ("colors", "progressColors")],
    ),
    ("sequence", &[("timeout", "seqTimeout")]),
    (
        // Everything about how a page presents itself: its thumbnail, its indent,
        // and how a tag names itself on its title line.
        "title",
        &[
            ("thumbnails", "thumbnails"),
            ("indent", "indent"),
            // hover preview geometry: the width the shot is scaled to and the
            // webp quality. Daemon-side numbers, not bar settings.
            ("thumbWidth", "thumbWidth"),
            ("thumbQuality", "thumbQuality"),
            // the capsules on a page's title line: the whole path
            // (`situation::work`) or just the last segment (`work`)
            ("rowTagPath", "consoleRowTagPath"),
        ],
    ),
    (
        // The console's action bar: the strip of filters over the list. One switch,
        // and it is the strip's own — a filter strip and a title line are read at
        // different sizes, so they are set one at a time.
        "actions",
        &[("tagPath", "consoleTagPath")],
    ),
    // Launch-only, never extension config: which proxy every window is started
    // with. It is a file setting because a store row is the wrong home for it —
    // a store rebuild (SCHEMA's prototype policy) used to erase it silently.
    // `search` is the same group's other half but NOT launch-only: the address
    // line needs it at the moment of Enter, so it goes out to the extension.
    (
        "browser",
        &[("proxy", "browserProxy"), ("search", "browserSearch")],
    ),
];

/// The flat keys a KDL group spells, as (child name, key). The console's
/// sections ARE these groups; `setting_reset` walks a section through this.
pub fn group_keys(group: &str) -> Option<&'static [(&'static str, &'static str)]> {
    GROUP_TABLES
        .iter()
        .find(|(g, _)| *g == group)
        .map(|(_, t)| *t)
}

/// Settings the extension must never see: they change a launch, not a bar.
/// `config_response` strips them, so `:set` cannot misread them as bar keys.
pub const LAUNCH_ONLY_KEYS: &[&str] = &["browserProxy"];

/// Flat keys that must land as JSON integers (the typed-read targets).
const INT_KEYS: &[&str] = &[
    "statusHeight",
    "statusBlur",
    "hintBlur",
    "hintFontSize",
    "hintPrefixTimeout",
    "scrollStepLines",
    "pageOverlapPercent",
    "cmdScrollbar",
    "progressHeight",
    "thumbWidth",
    "thumbQuality",
    "seqTimeout",
    "stripWidth",
    "stripInset",
    "stripLength",
    "scrollbarWidth",
    "scrollbarInset",
    "readerFontSize",
    "readerLineWidth",
];

/// Flat keys that are real numbers but not whole ones.
const FLOAT_KEYS: &[&str] = &[
    // a ring is 1px or 1.5px; a whole-number table would round the half away
    "hintBorderWidth",
    "hintOpacity",
    "cmdOpacity",
    "findOpacity",
    "indent",
    "readerZoom",
];

/// Flat keys that are switches.
const BOOL_KEYS: &[&str] = &[
    "thumbnails",
    "hintTextUpper",
    "stripCorner",
    "stripGradient",
    "statusActions",
    // "does a tag show its whole path" — one switch per surface
    "consoleTagPath",
    "consoleRowTagPath",
    "readerRemoteAssets",
];

/// Flat keys whose value is a CSS colour literal (`auto` allowed: it means "pick
/// black or white from the background's luminance").
const COLOR_KEYS: &[&str] = &[
    "statusFg",
    "statusBg",
    "insertFg",
    "insertBg",
    "hintFg",
    "hintBg",
    "hintPrefixBg",
    "hintBorderColor",
    "cmdBg",
    "cmdFg",
    "findBg",
    "findFg",
    "pageBreakColor",
    "consoleBg",
    "consoleFg",
    "consolePanel",
    "consoleChip",
    "consoleLine",
    "consoleMuted",
];

/// A colour LIST (space separated). Painted as several stops, so it gets its own
/// control rather than a single swatch.
const COLOR_LIST_KEYS: &[&str] = &["progressColors"];

/// Keys with a fixed list of string values: the console draws a select, and
/// `/setting_set` refuses anything outside the list.
const CHOICES: &[(&str, &[&str])] = &[
    ("stripActive", &["highlight", "expand"]),
    ("scrollbarColor", &["grey", "page"]),
    ("hintHand", &["left", "both", "right"]),
    ("readerTheme", &["auto", "dark", "light"]),
];

/// The allowed strings for a choice key, if it is one.
pub fn choices_of(key: &str) -> Option<&'static [&'static str]> {
    CHOICES.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Labels for a boolean whose two states read as named alternatives rather than
/// off/on: (key, false label, true label). The settings row draws these as a
/// two-sided capsule switch; the stored value stays the boolean spelling.
const BOOL_LABELS: &[(&str, &str, &str)] = &[
    ("thumbnails", "off", "on"),
    ("hintTextUpper", "lower", "upper"),
    ("stripCorner", "square", "round"),
    ("stripGradient", "solid", "gradient"),
    ("statusActions", "chip", "strip"),
    ("consoleTagPath", "name", "path"),
    ("consoleRowTagPath", "name", "path"),
    ("readerRemoteAssets", "blocked", "allowed"),
];

/// (false label, true label) for a boolean control with named sides.
pub fn bool_labels_of(key: &str) -> Option<(&'static str, &'static str)> {
    BOOL_LABELS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, off, on)| (*off, *on))
}

/// Sliders: (key, min, max, step). A number with a known useful range is dragged,
/// not typed — the panel is the place to feel an opacity, not to calculate one.
const RANGES: &[(&str, f64, f64, f64)] = &[
    ("statusHeight", 8.0, 48.0, 1.0),
    ("statusBlur", 0.0, 40.0, 1.0),
    ("hintFontSize", 8.0, 32.0, 1.0),
    ("hintOpacity", 0.0, 1.0, 0.01),
    ("hintBlur", 0.0, 40.0, 1.0),
    ("hintBorderWidth", 0.0, 8.0, 0.5),
    ("hintPrefixTimeout", 500.0, 10000.0, 100.0),
    ("cmdOpacity", 0.0, 1.0, 0.01),
    ("cmdScrollbar", 0.0, 16.0, 1.0),
    ("findOpacity", 0.0, 1.0, 0.01),
    ("progressHeight", 0.0, 16.0, 1.0),
    ("scrollStepLines", 1.0, 20.0, 1.0),
    ("pageOverlapPercent", 0.0, 90.0, 1.0),
    ("seqTimeout", 0.0, 5000.0, 50.0),
    ("thumbWidth", 120.0, 1200.0, 10.0),
    ("thumbQuality", 0.0, 100.0, 1.0),
    ("indent", 0.0, 4.0, 0.1),
    ("stripWidth", 1.0, 24.0, 1.0),
    ("stripInset", 0.0, 32.0, 1.0),
    ("stripLength", 24.0, 480.0, 4.0),
    ("scrollbarWidth", 1.0, 24.0, 1.0),
    ("scrollbarInset", 0.0, 32.0, 1.0),
    ("readerFontSize", 10.0, 32.0, 1.0),
    ("readerLineWidth", 320.0, 1600.0, 20.0),
    ("readerZoom", 0.25, 4.0, 0.05),
];

/// Section titles and one-line intros, keyed by the config group name. Displayed
/// instead of the raw group spelling so the settings page reads as a page about
/// the browser, not as a view of the config parser's table.
const GROUP_META: &[(&str, &str, &str)] = &[
    (
        "strip",
        "Page indicator",
        "The slim strip along the left edge of the window: one chip per page showing the open pages and their position.",
    ),
    (
        "status",
        "Status bar",
        "The bar along the bottom of each page: title, messages, tags, page controls and reading position.",
    ),
    (
        "hint",
        "Link hints",
        "Keyboard labels drawn over clickable links so they can be followed without the mouse.",
    ),
    (
        "console",
        "Console theme",
        "Colours used by the index and other console views.",
    ),
    (
        "scroll",
        "Scrolling",
        "Keyboard scroll distance, the page-break marker and the page scrollbar.",
    ),
    (
        "command",
        "Command panel",
        "Colours and scrollbar of the omnibar and command palette.",
    ),
    (
        "find",
        "Find bar",
        "Appearance of the in-page search bar opened with /.",
    ),
    (
        "search",
        "Index search",
        "Keys used while walking index search results (Tab or Down from the search box enters the walk).",
    ),
    (
        "progress",
        "Loading bar",
        "The thin progress bar shown while a page loads.",
    ),
    (
        "sequence",
        "Key sequences",
        "Timing for two-key shortcuts such as yy and yt.",
    ),
    (
        "title",
        "Page list & previews",
        "Page-tree layout and hover thumbnails in the console.",
    ),
    (
        "actions",
        "Console filters",
        "How tag names appear in the filter row.",
    ),
    (
        "browser",
        "Browser",
        "How text entered in the address line becomes a URL or a search.",
    ),
    (
        "rail",
        "Console rail",
        "Tabs along the edge of the console.",
    ),
    (
        "reader",
        "Reader",
        "PDF pages and EPUB chapters: text size, column width, theme, zoom and remote assets.",
    ),
];

pub fn group_label_of(group: &str) -> &str {
    GROUP_META
        .iter()
        .find(|(key, ..)| *key == group)
        .map(|(_, label, _)| *label)
        .unwrap_or(group)
}

pub fn group_help_of(group: &str) -> Option<&'static str> {
    GROUP_META
        .iter()
        .find(|(key, ..)| *key == group)
        .map(|(_, _, help)| *help)
}

/// Human-readable row names for the settings page: (flat key, label). The
/// config key names are terse for the file; a person reading the settings page
/// should not have to decode camelCase to know what a control changes.
const LABELS: &[(&str, &str)] = &[
    // Page indicator
    ("stripWidth", "Line width"),
    ("stripInset", "Distance from window edge"),
    ("stripLength", "Indicator height limit"),
    ("stripCorner", "Indicator chip ends"),
    ("stripGradient", "Indicator colours"),
    ("stripActive", "Active page marker"),
    // Status bar
    ("statusFont", "Font"),
    ("statusHeight", "Height"),
    ("statusFg", "Text colour"),
    ("statusBg", "Background colour"),
    ("insertFg", "Insert-mode text colour"),
    ("insertBg", "Insert-mode background"),
    ("statusBlur", "Background blur"),
    ("statusActions", "Layout"),
    // Link hints
    ("hintFg", "Label text colour"),
    ("hintBg", "Label background"),
    ("hintPrefixBg", "Typed digit background"),
    ("hintPrefixTimeout", "Digit prefix timeout"),
    ("hintBorderColor", "Border colour"),
    ("hintBorderWidth", "Border width"),
    ("hintBlur", "Label blur"),
    ("hintChars", "Hint characters"),
    ("hintHand", "Typing hand"),
    ("hintFontSize", "Font size"),
    ("hintOpacity", "Label opacity"),
    ("hintTextUpper", "Label letter case"),
    // Console theme
    ("consoleBg", "Page background"),
    ("consoleFg", "Primary text colour"),
    ("consolePanel", "Card and popover background"),
    ("consoleChip", "Button and input background"),
    ("consoleLine", "Borders and dividers"),
    ("consoleMuted", "Secondary text colour"),
    // Scrolling
    ("scrollStepLines", "Lines per scroll key"),
    ("pageOverlapPercent", "Page overlap"),
    ("pageBreakColor", "Page-break marker colour"),
    ("scrollbarWidth", "Scrollbar width"),
    ("scrollbarInset", "Scrollbar distance from edge"),
    ("scrollbarColor", "Scrollbar colour"),
    // Command panel
    ("cmdBg", "Panel background"),
    ("cmdFg", "Panel text colour"),
    ("cmdOpacity", "Panel opacity"),
    ("cmdScrollbar", "Candidate scrollbar width"),
    // Find bar
    ("findBg", "Bar background"),
    ("findFg", "Bar text colour"),
    ("findOpacity", "Bar opacity"),
    // Index search
    ("searchNext", "Next hit key"),
    ("searchPrev", "Previous hit key"),
    // Loading bar
    ("progressHeight", "Bar thickness"),
    ("progressColors", "Progress colours"),
    // Key sequences
    ("seqTimeout", "Sequence timeout"),
    // Page list & previews
    ("thumbnails", "Hover thumbnails"),
    ("indent", "Tree indentation"),
    ("thumbWidth", "Thumbnail width"),
    ("thumbQuality", "Thumbnail quality"),
    ("consoleRowTagPath", "Tag names on page rows"),
    // Console filters
    ("consoleTagPath", "Tag names in filters"),
    // Browser
    ("browserProxy", "Proxy server"),
    ("browserSearch", "Search URL template"),
    // Reader
    ("readerFontSize", "Text size"),
    ("readerLineWidth", "Column width"),
    ("readerTheme", "Theme"),
    ("readerZoom", "Initial zoom"),
    ("readerRemoteAssets", "Remote assets"),
];

pub fn label_of(key: &str) -> &str {
    LABELS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
        .unwrap_or(key)
}

/// Short, plain-language explanation under each setting. Complete sentences,
/// no shortcuts through the config key name; the label above already says what
/// the control is, and this says what changing it does.
const HELP: &[(&str, &str)] = &[
    // Page indicator
    (
        "stripWidth",
        "Thickness of the page indicator line in pixels.",
    ),
    (
        "stripInset",
        "Gap in pixels between the page indicator strip and the window's left edge.",
    ),
    (
        "stripLength",
        "Maximum height in pixels of the page-position indicator. Pages share the available height and each page in a group counts toward the total.",
    ),
    (
        "stripCorner",
        "Round the ends of the indicator chips.",
    ),
    (
        "stripGradient",
        "Colour the indicator chips with a gradient from each page's extracted palette. Requires a captured thumbnail.",
    ),
    (
        "stripActive",
        "How the current page's chip stands out. Highlight keeps it fully opaque while the others are half opaque. Expand keeps all chips at half opacity and makes the current one thicker and flush with the window edge.",
    ),
    // Status bar
    (
        "statusFont",
        "CSS font shorthand for the status bar text, for example 12px monospace.",
    ),
    ("statusHeight", "Status bar height in pixels."),
    (
        "statusFg",
        "Colour of the status bar text. Choose auto to pick black or white from the background colour.",
    ),
    (
        "statusBg",
        "Background colour of the status bar. Transparency is part of the colour value.",
    ),
    (
        "insertFg",
        "Text colour while a text field has focus. Choose auto to pick black or white from the insert background.",
    ),
    (
        "insertBg",
        "Background colour of the status bar while a text field has focus.",
    ),
    (
        "statusBlur",
        "Frosted-glass blur radius in pixels for the status bar. Set to 0 to disable blur.",
    ),
    (
        "statusActions",
        "Strip places page controls on the left and status on the right. Chip shows only a compact status chip.",
    ),
    // Link hints
    (
        "hintFg",
        "Colour of the hint characters. Choose auto to pick black or white from the label background.",
    ),
    (
        "hintBg",
        "Background colour of link hint labels. Its transparency is controlled by label opacity.",
    ),
    (
        "hintPrefixBg",
        "Background colour of the typed window-instance digit chip shown in the status bar while the digit waits for its hint key.",
    ),
    (
        "hintPrefixTimeout",
        "How long in milliseconds a typed window-instance digit waits for its hint key before it is dropped.",
    ),
    (
        "hintBorderColor",
        "Colour of the thin outline around each hint label.",
    ),
    (
        "hintBorderWidth",
        "Outline thickness in pixels. Set to 0 to remove the outline.",
    ),
    (
        "hintBlur",
        "Frosted-glass blur radius in pixels behind hint labels. Set to 0 to disable blur.",
    ),
    (
        "hintChars",
        "Characters assigned to links in this order. Put the easiest keys to type first.",
    ),
    (
        "hintHand",
        "Which hand types the hint labels. Both uses the full character pool unchanged. Left or right keeps only keys physically on that hand (US QWERTY layout), preserving the configured order, for one-handed typing.",
    ),
    ("hintFontSize", "Size of the hint characters in pixels."),
    (
        "hintOpacity",
        "Opacity of hint label backgrounds, from 0 (fully transparent) to 1 (solid).",
    ),
    (
        "hintTextUpper",
        "Show hint characters in lowercase or uppercase.",
    ),
    // Console theme
    ("consoleBg", "Background colour of the console."),
    ("consoleFg", "Main text colour in the console."),
    (
        "consolePanel",
        "Background colour of cards, popovers and hover panels.",
    ),
    (
        "consoleChip",
        "Background colour of buttons, inputs and resting pills.",
    ),
    (
        "consoleLine",
        "Colour of hairlines, borders and dividers.",
    ),
    (
        "consoleMuted",
        "Colour of counts, hints and secondary labels.",
    ),
    // Scrolling
    (
        "scrollStepLines",
        "Number of text lines moved by each scroll-key press.",
    ),
    (
        "pageOverlapPercent",
        "Percentage of the viewport kept when paging. A value of 20 leaves an 80% step.",
    ),
    (
        "pageBreakColor",
        "Colour of the marker shown at page breaks. Choose a colour that stays visible on warm page backgrounds.",
    ),
    (
        "scrollbarWidth",
        "Thickness of the page scrollbar line in pixels. It is set independently of the page indicator.",
    ),
    (
        "scrollbarInset",
        "Gap in pixels between the page scrollbar line and the window's right edge. Set to 0 to place it on the edge.",
    ),
    (
        "scrollbarColor",
        "Colour of the page scrollbar line. grey keeps a translucent grey-black that reads on any page; page derives a contrasting tint from each page's captured background colour and falls back to grey until a background is available.",
    ),
    // Command panel
    (
        "cmdBg",
        "Background colour of the omnibar and command panel. Transparency is controlled by panel opacity.",
    ),
    (
        "cmdFg",
        "Text colour in the omnibar and command panel.",
    ),
    (
        "cmdOpacity",
        "Opacity of the command panel background, from 0 (transparent) to 1 (solid).",
    ),
    (
        "cmdScrollbar",
        "Width in pixels of the candidate list scrollbar. Set to 0 to hide it.",
    ),
    // Find bar
    (
        "findBg",
        "Background colour of the in-page find bar. Transparency is controlled by bar opacity.",
    ),
    ("findFg", "Text colour in the in-page find bar."),
    (
        "findOpacity",
        "Opacity of the find bar background, from 0 (transparent) to 1 (solid).",
    ),
    // Index search
    (
        "searchNext",
        "Key that moves to the next title match while walking index search results (for example n or Alt+n).",
    ),
    (
        "searchPrev",
        "Key that moves to the previous title match while walking index search results (for example p or Alt+p).",
    ),
    // Loading bar
    (
        "progressHeight",
        "Thickness of the page-loading bar in pixels. Set to 0 to hide the bar.",
    ),
    (
        "progressColors",
        "Colour stops for the loading bar, shown side by side. The bar advances one flat colour at a time from left to right.",
    ),
    // Key sequences
    (
        "seqTimeout",
        "How long in milliseconds a two-key shortcut waits for its second key.",
    ),
    // Page list & previews
    (
        "thumbnails",
        "Capture and keep one preview image per page for console hover cards.",
    ),
    (
        "indent",
        "Indentation per nesting level in the page tree, measured in em.",
    ),
    (
        "thumbWidth",
        "Width in pixels to which preview captures are scaled. The page itself is not resized.",
    ),
    (
        "thumbQuality",
        "WebP compression quality for preview captures, from 0 to 100.",
    ),
    (
        "consoleRowTagPath",
        "On a page's title line, show each tag's full path instead of only its own name.",
    ),
    // Console filters
    (
        "consoleTagPath",
        "In the console filter row, show each tag's full path instead of only its own name.",
    ),
    // Browser
    (
        "browserProxy",
        "Proxy server used by every browser window. This is a launch setting.",
    ),
    (
        "browserSearch",
        "URL template used when address-line text is treated as a search query. The placeholder {q} is replaced by the encoded query.",
    ),
    // Reader
    (
        "readerFontSize",
        "Base text size in pixels for EPUB chapters. Books scale relative to this value.",
    ),
    (
        "readerLineWidth",
        "Maximum column width in pixels of an EPUB chapter card. PDF pages keep fitting the window.",
    ),
    (
        "readerTheme",
        "Reader surface palette. Auto follows the system colour scheme; dark and light force a choice.",
    ),
    (
        "readerZoom",
        "Initial zoom of PDF pages and text scale of EPUB chapters. The =, - and _ keys change it while reading.",
    ),
    (
        "readerRemoteAssets",
        "Allow EPUB chapters to load remote images, fonts and styles. Scripts stay blocked either way.",
    ),
];

/// What control the console should draw for a key. The key decides the control,
/// so the page never asks a person what type something is.
///
/// The fallback goes through `kind_of`, not straight to `int`: a key that is not a
/// colour, a switch or a range is whatever the key's declared type says it is, and
/// a string (a search URL, a font list) was being drawn as a number box — a field
/// that cannot hold its own value.
pub fn control_of(key: &str) -> &'static str {
    if COLOR_KEYS.contains(&key) {
        "color"
    } else if COLOR_LIST_KEYS.contains(&key) {
        "colors"
    } else if choices_of(key).is_some() {
        "choice"
    } else if BOOL_KEYS.contains(&key) {
        "bool"
    } else if RANGES.iter().any(|(k, ..)| *k == key) {
        "slider"
    } else if kind_of(key) == Some(Kind::Text) {
        "text"
    } else {
        "int"
    }
}

/// (min, max, step) for a key that has a useful range, if it has one.
pub fn range_of(key: &str) -> Option<(f64, f64, f64)> {
    RANGES
        .iter()
        .find(|(k, ..)| *k == key)
        .map(|(_, min, max, step)| (*min, *max, *step))
}

pub fn help_of(key: &str) -> Option<&'static str> {
    HELP.iter().find(|(k, _)| *k == key).map(|(_, h)| *h)
}

/// One row of the settings page: where the key sits in `config.kdl`, what it is
/// called there, and what to draw for it.
pub struct KeyInfo {
    pub group: &'static str,
    pub name: &'static str,
    pub key: &'static str,
}

/// Every extension-facing key with its place in the file, in file order — the
/// console's sections are the file's sections, not an invention of the page.
pub fn key_infos() -> Vec<KeyInfo> {
    let mut out = Vec::new();
    for (group, children) in GROUP_TABLES {
        for (name, flat) in *children {
            if !LAUNCH_ONLY_KEYS.contains(flat) {
                out.push(KeyInfo {
                    group,
                    name,
                    key: flat,
                });
            }
        }
    }
    out
}

/// What a key's value must be. The key carries the type — the settings table
/// stores text and asks here, so there is no second column that could disagree.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Int,
    Float,
    Bool,
    Text,
    /// One merged object stored as JSON text — the keymap today. It has no row in
    /// `GROUP_TABLES` (a map is not a child of a section), and the console does
    /// not draw it, but `:set keybindings.j=pageDown` still has to be storable
    /// somewhere that every window hears about.
    Json,
}

/// Keys the store holds that are not a section's child.
const JSON_KEYS: &[&str] = &["keybindings"];

pub fn kind_of(key: &str) -> Option<Kind> {
    if JSON_KEYS.contains(&key) {
        return Some(Kind::Json);
    }
    if !known_keys().iter().any(|k| *k == key) {
        return None;
    }
    Some(if INT_KEYS.contains(&key) {
        Kind::Int
    } else if FLOAT_KEYS.contains(&key) {
        Kind::Float
    } else if BOOL_KEYS.contains(&key) {
        Kind::Bool
    } else {
        Kind::Text
    })
}

/// Every flat key the extension can be given, in table order. This is the set a
/// settings override may name: anything else is a typo or a key that belongs to a
/// launch, and both are refused rather than stored to be silently ignored later.
pub fn known_keys() -> Vec<&'static str> {
    let mut out = Vec::new();
    for (_, children) in GROUP_TABLES {
        for (_, flat) in *children {
            if !LAUNCH_ONLY_KEYS.contains(flat) {
                out.push(*flat);
            }
        }
    }
    out
}

/// Read one typed value out of its stored text form.
pub fn parse_value(kind: Kind, text: &str) -> Option<Value> {
    let t = text.trim();
    match kind {
        Kind::Int => t.parse::<i64>().ok().map(Value::from),
        Kind::Float => t.parse::<f64>().ok().map(|f| json!(f)),
        Kind::Bool => match t {
            "true" | "1" | "on" | "yes" => Some(json!(true)),
            "false" | "0" | "off" | "no" => Some(json!(false)),
            _ => None,
        },
        Kind::Text => Some(json!(t)),
        // one object, stored as text: the keymap, so a browser-wide override has
        // a home in the store and every window hears it on the same push
        Kind::Json => serde_json::from_str::<Value>(t)
            .ok()
            .filter(|v| v.is_object()),
    }
}

/// Fold the store's overrides over the file layers: the file gives a value, a
/// person's override replaces it. Same order as `/adblock` and export rules —
/// what NixOS owns is the floor, not the ceiling.
///
/// Returns the keys that were refused (unknown key or a value its type cannot
/// hold), so the caller can say so instead of pretending the save worked.
pub fn apply_overrides(cfg: &mut Value, overrides: &[(String, String)]) -> Vec<String> {
    let Some(map) = cfg.as_object_mut() else {
        return Vec::new();
    };
    let mut refused = Vec::new();
    for (key, text) in overrides {
        if let Some(choices) = choices_of(key)
            && !choices.contains(&text.as_str())
        {
            refused.push(key.clone());
            continue;
        }
        match kind_of(key).and_then(|kind| parse_value(kind, text).map(|v| (kind, v))) {
            Some((Kind::Json, value)) => {
                // A map merges per entry: the store row is one object and the
                // file's map keeps every key the row does not name. Inserting the
                // row over the map would delete the file's bindings, which is what
                // a one-line override must never do.
                let slot = map.entry(key.clone()).or_insert_with(|| json!({}));
                if let (Some(dst), Some(src)) = (slot.as_object_mut(), value.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            Some((_, value)) => {
                map.insert(key.clone(), value);
            }
            None => refused.push(key.clone()),
        }
    }
    refused
}

/// `export` group: child spelling -> JSON key. Scalar children are the
/// global rule; a child with its own block is a per-host rule keyed by the
/// node name (a host or host suffix) and its children use this same table.
/// `dir` is the one key the extension never sees: only the daemon writes.
const EXTRACT_KEYS: &[(&str, &str)] = &[
    ("dir", "dir"),
    ("frontmatter", "frontmatter"),
    ("content", "content"),
    ("drop", "drop"),
    ("images", "images"),
    ("minWidth", "minWidth"),
    ("minHeight", "minHeight"),
    ("maxImages", "maxImages"),
];

const EXTRACT_INT_KEYS: &[&str] = &["minWidth", "minHeight", "maxImages"];

/// Render a KDL value as JSON. `wants_int`: integer-valued setting —
/// a whole-number float is admitted and narrowed to i64 (mirrors the
/// Python coerce without its isinstance(float) round-trip quirk; a
/// fractional float on an int key stays a float, same as Python).
fn to_json(v: &kdl::KdlValue, wants_int: bool) -> Value {
    match v {
        kdl::KdlValue::String(s) => json!(s),
        kdl::KdlValue::Bool(b) => json!(b),
        kdl::KdlValue::Integer(i) => i64::try_from(*i)
            .map(Value::from)
            .unwrap_or_else(|_| json!(*i as f64)),
        kdl::KdlValue::Float(f) => {
            if wants_int && f.fract() == 0.0 && *f >= i64::MIN as f64 && *f <= i64::MAX as f64 {
                Value::from(*f as i64)
            } else {
                json!(*f)
            }
        }
        kdl::KdlValue::Null => Value::Null,
    }
}

/// A node's child nodes (empty when it has no `{ }` block).
fn children(node: &kdl::KdlNode) -> &[kdl::KdlNode] {
    node.children().map(|d| d.nodes()).unwrap_or(&[])
}

/// A node's first positional argument (entries without a name; Python
/// `child.args[0]`).
fn first_arg(node: &kdl::KdlNode) -> Option<&kdl::KdlValue> {
    node.entries()
        .iter()
        .find(|e| e.name().is_none())
        .map(|e| e.value())
}

/// miette's `Display` for `KdlError` is a bare "Failed to parse KDL
/// document" — surface the first diagnostic's message and offset instead
/// (the fields are public; spans are byte offsets into the input).
fn parse_err(e: kdl::KdlError) -> String {
    match e.diagnostics.first() {
        Some(d) => format!(
            "{} (at byte {})",
            d.message.clone().unwrap_or_else(|| "parse error".into()),
            d.span.offset()
        ),
        None => "parse failed".into(),
    }
}

/// KDL text -> flat config dict (Python `parse`). The `keys` group is
/// emitted under a `keybindings` sub-object. `server` lands under a `server` object.
pub fn parse(text: &str) -> Result<Value, String> {
    let doc: kdl::KdlDocument = text.parse().map_err(parse_err)?;
    let mut out = serde_json::Map::new();
    // The shipped defaults sit under one `default { }` node: the file states what
    // every key is worth before anyone overrides it, and the store holds what this
    // person made it. Its children ARE the groups — `default` is a statement about
    // the layer, not a group of its own — so they are walked as if they sat at the
    // top level, and every other node keeps its meaning.
    let mut groups: Vec<&kdl::KdlNode> = Vec::new();
    for node in doc.nodes() {
        if node.name().value() == "default" {
            groups.extend(children(node).iter());
        } else {
            groups.push(node);
        }
    }
    for group in groups {
        let gname = group.name().value();
        if let Some((_, table)) = GROUP_TABLES.iter().find(|(g, _)| *g == gname) {
            for child in children(group) {
                let cname = child.name().value();
                let Some(key) = table.iter().find(|(c, _)| *c == cname).map(|(_, k)| *k) else {
                    continue;
                };
                let Some(value) = first_arg(child) else {
                    continue;
                };
                out.insert(key.to_string(), to_json(value, INT_KEYS.contains(&key)));
            }
        } else if gname == "extensions" {
            // ADR-extension-protocol §1: name -> what to run. Routing metadata
            // only — which processes to run; what they listen to lives in the
            // script's schema (hello-carried).
            //
            // Two spellings: a bare string is the executable path (defaults
            // apply), a block adds the residency options
            // (`{ cmd "…"; idle_ttl 60; resident true }`).
            let ex = out
                .entry("extensions")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            // Created two lines up, so the object arm is the only reachable
            // one; `continue` states that without an unwrap.
            let Some(ex) = ex.as_object_mut() else {
                continue;
            };
            for child in children(group) {
                let value = if let Some(arg) = first_arg(child) {
                    to_json(arg, false)
                } else {
                    let mut options = serde_json::Map::new();
                    for opt in children(child) {
                        let key = opt.name().value().to_string();
                        if key == "on" {
                            // `on "skiff:page_open" "skiff:tag_set"` — one line reads as the
                            // subscription list, like `pages { exclude "…" "…" }`.
                            let mut list = Vec::new();
                            for entry in opt.entries() {
                                if entry.name().is_none() {
                                    list.push(to_json(entry.value(), false));
                                }
                            }
                            if list.is_empty()
                                && let Some(arg) = first_arg(opt)
                            {
                                list.push(to_json(arg, false));
                            }
                            options.insert(key, Value::Array(list));
                            continue;
                        }
                        let Some(arg) = first_arg(opt) else { continue };
                        options.insert(key.clone(), to_json(arg, INT_KEYS.contains(&key.as_str())));
                    }
                    Value::Object(options)
                };
                ex.insert(child.name().value().to_string(), value);
            }
        } else if gname == "pages" {
            // Which targets are not reading material. The Chromium surfaces
            // (chrome://, chrome-extension:// …) are hidden unconditionally in
            // `pages.rs`; this node adds prefixes the operator never wants in
            // the list. One `exclude` line with several quoted args, so the
            // whole list reads as one setting.
            let mut exclude: Vec<Value> = Vec::new();
            for child in children(group) {
                if child.name().value() != "exclude" {
                    continue;
                }
                for entry in child.entries() {
                    if entry.name().is_some() {
                        continue; // properties (`k=v`), not list items
                    }
                    exclude.push(to_json(entry.value(), false));
                }
            }
            out.insert(
                "pages".to_string(),
                serde_json::json!({ "exclude": exclude }),
            );
        } else if gname == "server" {
            // The loopback HTTP/JSON listener (ADR-0004): `port N` enables it, `port "off"` (or a
            // missing group) leaves it closed. Parsed here so `/config` carries what the daemon read.
            let mut server = serde_json::Map::new();
            for child in children(group) {
                if child.name().value() == "port"
                    && let Some(arg) = first_arg(child)
                {
                    server.insert("port".to_string(), to_json(arg, true));
                }
            }
            if !server.is_empty() {
                out.insert("server".to_string(), Value::Object(server));
            }
        } else if gname == "keys" {
            // per-key entries: child name = key, first arg = command name
            let kb = out
                .entry("keybindings")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            // Same shape as the `extensions` group above: the entry was just
            // created as an object, so the arm is the only reachable one.
            let Some(kb) = kb.as_object_mut() else {
                continue;
            };
            for child in children(group) {
                if let Some(value) = first_arg(child) {
                    // keybinding commands are strings; no int coercion
                    // applies (Python `_coerce(child.name)` is a no-op)
                    kb.insert(child.name().value().to_string(), to_json(value, false));
                }
            }
        } else if gname == "commands" {
            // User-defined omnibar commands: a URL template (optionally with `{q}` for the argument)
            // plus the label, placeholder and destination the omnibar draws. The engine registers
            // these through the same `define` call the built-in commands use.
            let cmds = out
                .entry("commands")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            let Some(cmds) = cmds.as_object_mut() else {
                continue;
            };
            for child in children(group) {
                let mut spec = serde_json::Map::new();
                if let Some(arg) = first_arg(child) {
                    spec.insert("url".to_string(), to_json(arg, false));
                }
                for opt in children(child) {
                    let Some(arg) = first_arg(opt) else { continue };
                    let key = opt.name().value().to_string();
                    spec.insert(key, to_json(arg, false));
                }
                cmds.insert(child.name().value().to_string(), Value::Object(spec));
            }
        } else if gname == "extract" {
            // Structured (ADR-export): scalar children are the global rule;
            // a child node with a block is a per-host rule whose node name
            // is the host (or a host suffix). Repeated node names would fold
            // into one key, which is why sites are keyed by name instead of
            // listed.
            let ex = out
                .entry("extract")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            // just created/kept as an object: the arm is the only reachable one
            let Some(ex) = ex.as_object_mut() else {
                continue;
            };
            for child in children(group) {
                let cname = child.name().value();
                if let Some(value) = first_arg(child) {
                    let Some(key) = EXTRACT_KEYS
                        .iter()
                        .find(|(c, _)| *c == cname)
                        .map(|(_, k)| *k)
                    else {
                        continue;
                    };
                    ex.insert(
                        key.to_string(),
                        to_json(value, EXTRACT_INT_KEYS.contains(&key)),
                    );
                    continue;
                }
                // a site rule: children use the same spelling table
                let mut rule = serde_json::Map::new();
                for opt in children(child) {
                    let Some(arg) = first_arg(opt) else { continue };
                    let oname = opt.name().value();
                    let Some(key) = EXTRACT_KEYS
                        .iter()
                        .find(|(c, _)| *c == oname)
                        .map(|(_, k)| *k)
                    else {
                        continue;
                    };
                    rule.insert(
                        key.to_string(),
                        to_json(arg, EXTRACT_INT_KEYS.contains(&key)),
                    );
                }
                let sites = ex
                    .entry("sites")
                    .or_insert_with(|| Value::Object(serde_json::Map::new()));
                if let Some(sites) = sites.as_object_mut() {
                    sites.insert(cname.to_string(), Value::Object(rule));
                }
            }
        }
        // `server` and unknown groups: structure only, not consumed
    }
    Ok(Value::Object(out))
}

/// Fold one parsed layer into the accumulator (Python `load`'s body):
/// flat keys replace, `keybindings` and `extensions` merge per-key (an
/// empty group is skipped — `if kb:` truthiness; a layer with no keys
/// never injects the object into the result).
fn apply_layer(base: &mut serde_json::Map<String, Value>, parsed: Value) {
    let Value::Object(mut parsed) = parsed else {
        return;
    };
    let mut mergeable: Vec<(&str, serde_json::Map<String, Value>)> = Vec::new();
    for key in ["keybindings", "extensions", "extract", "commands"] {
        if let Some(Value::Object(group)) = parsed.remove(key)
            && !group.is_empty()
        {
            mergeable.push((key, group));
        }
    }
    for (k, v) in parsed {
        base.insert(k, v);
    }
    for (key, group) in mergeable {
        let entry = base
            .entry(key)
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(e) = entry.as_object_mut() {
            for (k, v) in group {
                e.insert(k, v);
            }
        }
    }
}

/// Load and merge the layers (Python `load`, plus the machine layer). The
/// default layer is required; the user and machine layers are optional.
/// Parse errors propagate with the file location (callers surface them as a
/// failed /config, not a dead daemon).
///
/// The machine layer is folded in here rather than only for launch settings:
/// `local.kdl` is where a keymap for THIS machine belongs (the shipped file may
/// not carry key overrides — see the repo test), and `/config` is the only way
/// the extension ever learns it.
pub fn load(
    default_path: &std::path::Path,
    user_path: &std::path::Path,
    local_path: &std::path::Path,
) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    for (path, required) in [
        (default_path, true),
        (user_path, false),
        (local_path, false),
    ] {
        match std::fs::read_to_string(path) {
            Ok(text) => apply_layer(&mut out, parse(&text)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if required {
                    return Err(format!("default config missing: {}", path.display()));
                }
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Ok(Value::Object(out))
}

/// The same three layers, with the shipped default given as text: skiff compiles its defaults in
/// (`include_str!`), so a moved binary still has a config, and only the two on-disk layers are read.
/// A missing user/local file is normal; a malformed one is an error, not a silently ignored file.
pub fn load_embedded(
    default_text: &str,
    user_path: Option<&std::path::Path>,
    local_path: Option<&std::path::Path>,
) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    apply_layer(&mut out, parse(default_text)?);
    for path in [user_path, local_path].into_iter().flatten() {
        match std::fs::read_to_string(path) {
            Ok(text) => apply_layer(&mut out, parse(&text)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Ok(Value::Object(out))
}

/// The user layer path, `~/.config/skiff/config.kdl` (Python `USER_PATH`
/// — literal home/.config, no XDG override, same as the Python tree).
pub fn user_config_path() -> Option<std::path::PathBuf> {
    crate::os::platform()
        .config_dir()
        .map(|d| d.join("config.kdl"))
}

/// The ad-filter list the adblock extension pulls: `<config dir>/adblock.txt`,
/// one DNR `urlFilter` per line, `#` starts a comment. A text file and not a
/// config.kdl group on purpose — the parser folds repeated node names into one
/// key, and this list is nothing but repeated entries.
///
/// Absent file = no user rules; the extension's own static ruleset still works,
/// so a machine that never edits this file is not a broken machine.
pub fn adblock_filters() -> Vec<String> {
    let Some(dir) = crate::os::platform().config_dir() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(dir.join("adblock.txt")) else {
        return Vec::new();
    };
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// The machine layer, `~/.config/skiff/local.kdl`, folded in after the user
/// layer. It exists for settings that belong to THIS machine and must not be
/// committed: the deployed tree is a git worktree, so anything written into
/// `config.kdl` there shows up as a repository edit. Git-ignored by name.
pub fn local_config_path() -> Option<std::path::PathBuf> {
    crate::os::platform()
        .config_dir()
        .map(|d| d.join("local.kdl"))
}

/// Resolve a launch-only setting from the three layers, last one wins.
/// A file that fails to parse is not fatal here: the caller is about to spawn
/// a browser, and a broken config must not stop a window from opening (the
/// `/config` endpoint reports the same error properly to the extension).
pub fn launch_setting(default: &std::path::Path, key: &str) -> Option<String> {
    let user = user_config_path().unwrap_or_default();
    let local = local_config_path().unwrap_or_default();
    let mut out = None;
    for path in [default, user.as_path(), local.as_path()] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        if let Ok(cfg) = parse(&text)
            && let Some(Value::String(v)) = cfg.get(key)
        {
            out = Some(v.clone());
        }
    }
    out.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The `browser { proxy … }` a window is launched with, if any.
pub fn browser_proxy(default: &std::path::Path) -> Option<String> {
    launch_setting(default, "browserProxy").filter(|v| !matches!(v.as_str(), "none" | "off"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &std::path::Path, name: &str, text: &str) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    /// The machine layer, for tests that do not have one: `load` folds in a
    /// real `local.kdl` when given one, and a test that reads the machine it
    /// runs on is not a test.
    fn no_local() -> std::path::PathBuf {
        std::path::PathBuf::from("/nonexistent-local.kdl")
    }

    #[test]
    fn a_key_that_holds_a_string_is_drawn_as_text() {
        // `browserSearch` is a URL template: it used to fall through `control_of`
        // to "int" and the console drew a number box that could not hold its value.
        assert_eq!(control_of("browserSearch"), "text");
        for k in known_keys() {
            if kind_of(k) == Some(Kind::Text)
                && !COLOR_KEYS.contains(&k)
                && !COLOR_LIST_KEYS.contains(&k)
                && choices_of(k).is_none()
            {
                assert_eq!(
                    control_of(k),
                    "text",
                    "{k} holds a string, drawn as {}",
                    control_of(k)
                );
            }
        }
    }

    #[test]
    fn strip_active_is_a_choice_with_two_values() {
        assert_eq!(control_of("stripActive"), "choice");
        assert_eq!(choices_of("stripActive"), Some(&["highlight", "expand"][..]));
        assert_eq!(kind_of("stripActive"), Some(Kind::Text));
        assert_eq!(bool_labels_of("stripGradient"), Some(("solid", "gradient")));
        assert_eq!(bool_labels_of("stripCorner"), Some(("square", "round")));
        let cfg = parse("default {\n    strip {\n        active \"expand\"\n    }\n}\n").unwrap();
        assert_eq!(cfg["stripActive"], json!("expand"));
        let mut merged = parse("strip {\n    active \"highlight\"\n}\n").unwrap();
        let refused = apply_overrides(&mut merged, &[("stripActive".into(), "wobble".into())]);
        assert_eq!(refused, vec!["stripActive".to_string()]);
        assert_eq!(merged["stripActive"], json!("highlight"));
    }

    #[test]
    fn hint_hand_is_a_three_way_choice() {
        assert_eq!(control_of("hintHand"), "choice");
        assert_eq!(
            choices_of("hintHand"),
            Some(&["left", "both", "right"][..])
        );
        let mut merged = parse("hint {\n    hand \"left\"\n}\n").unwrap();
        assert_eq!(merged["hintHand"], json!("left"));
        let refused = apply_overrides(&mut merged, &[("hintHand".into(), "middle".into())]);
        assert_eq!(refused, vec!["hintHand".to_string()]);
        assert_eq!(merged["hintHand"], json!("left"));
    }

    #[test]
    fn a_group_inside_default_means_what_it_means_at_the_top() {
        // `default { }` states which LAYER its children belong to — the numbers a
        // section is reset to — and nothing else. Parsing treats them as the same
        // groups, so a key cannot behave differently for having moved inside.
        let wrapped = parse("default {\n    status {\n        height 16\n    }\n}\n").unwrap();
        let plain = parse("status {\n    height 16\n}\n").unwrap();
        assert_eq!(wrapped, plain);
        assert_eq!(wrapped["statusHeight"], json!(16));
    }

    #[test]
    fn a_default_block_can_carry_several_groups_and_leave_the_rest_alone() {
        let cfg = parse(
            "browser {\n    search \"https://s.test/?q={q}\"\n}\n\
             default {\n    hint {\n        opacity 0.5\n    }\n    title {\n        indent 2\n    }\n}\n",
        )
        .unwrap();
        assert_eq!(cfg["hintOpacity"], json!(0.5));
        assert_eq!(cfg["indent"], json!(2));
        assert_eq!(cfg["browserSearch"], json!("https://s.test/?q={q}"));
    }

    #[test]
    fn machine_layer_overrides_the_user_layer() {
        let dir = tempfile::tempdir().unwrap();
        let default = write(dir.path(), "default.kdl", "status {\n    height 16\n}\n");
        let user = write(dir.path(), "user.kdl", "keys {\n    f \"hint\"\n}\n");
        let local = write(dir.path(), "local.kdl", "keys {\n    f \"pageDown\"\n}\n");
        let cfg = load(&default, &user, &local).unwrap();
        assert_eq!(cfg["keybindings"]["f"], json!("pageDown"));
    }

    #[test]
    fn two_layer_merge_user_overrides_scalars() {
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            r##"status {
    font "12px monospace"
    height 16
    bg "#000000"
}
scroll { stepLines 3 }
"##,
        );
        let user = write(
            dir.path(),
            "user.kdl",
            r##"status { bg "#ff0000" }
"##,
        );
        let cfg = load(&default, &user, &no_local()).unwrap();
        assert_eq!(cfg["statusFont"], json!("12px monospace")); // repo layer survives
        assert_eq!(cfg["statusBg"], json!("#ff0000")); // user layer wins
        assert_eq!(cfg["scrollStepLines"], json!(3)); // untouched by the user layer
    }

    #[test]
    fn browser_search_reaches_the_extension_but_the_proxy_does_not() {
        // The two halves of the `browser` group have opposite audiences: the
        // proxy is a launch setting (stripped from /config), the search template
        // is read by the address line at Enter time and must survive the strip.
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            r#"browser {
    proxy "127.0.0.1:7890"
    search "https://example.test/s?q={q}"
}
"#,
        );
        let user = write(
            dir.path(),
            "user.kdl",
            "browser { search \"https://u.test/?q={q}\" }\n",
        );
        let cfg = load(&default, &user, &no_local()).unwrap();
        assert_eq!(cfg["browserSearch"], json!("https://u.test/?q={q}"));
        assert_eq!(cfg["browserProxy"], json!("127.0.0.1:7890")); // still parsed, stripped later
        assert!(LAUNCH_ONLY_KEYS.contains(&"browserProxy"));
        assert!(!LAUNCH_ONLY_KEYS.contains(&"browserSearch"));
    }

    #[test]
    fn the_page_break_colour_reaches_the_extension() {
        // `scroll markColor` is the one colour a reader tunes per site (a warm
        // page needs a line that is not): it must survive the group table, or
        // the knob is a comment.
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            "scroll {\n    overlapPercent 20\n    markColor \"#fbf1c7\"\n}\n",
        );
        let user = write(dir.path(), "user.kdl", "scroll { markColor \"#83a598\" }\n");
        let cfg = load(&default, &user, &no_local()).unwrap();
        assert_eq!(cfg["pageBreakColor"], json!("#83a598"));
        assert_eq!(
            cfg["pageOverlapPercent"],
            json!(20),
            "the sibling key still parses"
        );
    }

    #[test]
    fn keys_group_merges_per_key() {
        // the regression the Python flat-update lost on: one user key
        // change must leave every other binding untouched
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            r#"keys {
    j "scrollDown"
    k "scrollUp"
    f "hints"
}
"#,
        );
        let user = write(dir.path(), "user.kdl", "keys { j \"scrollPageDown\" }\n");
        let cfg = load(&default, &user, &no_local()).unwrap();
        let kb = cfg["keybindings"].as_object().unwrap();
        assert_eq!(
            kb.len(),
            3,
            "group replaced wholesale — per-key merge broken"
        );
        assert_eq!(kb["j"], json!("scrollPageDown"));
        assert_eq!(kb["k"], json!("scrollUp"));
        assert_eq!(kb["f"], json!("hints"));
    }

    #[test]
    fn unknown_groups_and_keys_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            r#"server { port 8899 }
future-group { whatever 1 }
status { height 16 not-a-known-child "x" }
"#,
        );
        let user = write(dir.path(), "user.kdl", "");
        let cfg = load(&default, &user, &no_local()).unwrap();
        // placeholder group parsed but not consumed
        assert!(cfg.get("port").is_none());
        assert!(cfg.get("whatever").is_none());
        assert!(cfg.get("not-a-known-child").is_none());
        assert_eq!(cfg["statusHeight"], json!(16));
    }

    #[test]
    fn int_keys_read_as_json_integers_including_whole_floats() {
        // the float->int convergence is a typed read, not a post-hoc
        // coercion: kdl-rs gives Integer for `16` directly, and a
        // hand-written `16.0` (Float, fract==0) is admitted + narrowed
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            r#"status { height 16 }
hint { fontSize 12.0 }
scroll { stepLines 4 }
"#,
        );
        let user = write(dir.path(), "user.kdl", "");
        let cfg = load(&default, &user, &no_local()).unwrap();
        for key in ["statusHeight", "hintFontSize", "scrollStepLines"] {
            let v = &cfg[key];
            assert!(v.is_i64(), "{key} must be a JSON integer, got {v}");
        }
        assert_eq!(cfg["hintFontSize"], json!(12));
    }

    #[test]
    fn status_blur_maps_to_a_status_blur_integer() {
        // The bar's frosted-glass radius: `blur 12` in the file, an integer flat
        // key (the extension reads it as a px number; 0 = translucency only).
        let dir = tempfile::tempdir().unwrap();
        let default = write(dir.path(), "default.kdl", "status { blur 12 }\n");
        let user = write(dir.path(), "user.kdl", "");
        let cfg = load(&default, &user, &no_local()).unwrap();
        assert_eq!(cfg["statusBlur"], json!(12));
        assert!(cfg["statusBlur"].is_i64(), "a px count reads as an integer");
    }

    #[test]
    fn status_colour_keeps_the_alpha_it_was_written_with() {
        // The alpha is part of the colour, not a second knob: 0.15 read as 0 would
        // erase the bar, and a separate opacity field used to overwrite this one.
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            "status { bg \"oklch(0 0 0 / 0.15)\" }\n",
        );
        let user = write(dir.path(), "user.kdl", "");
        let cfg = load(&default, &user, &no_local()).unwrap();
        assert_eq!(cfg["statusBg"], json!("oklch(0 0 0 / 0.15)"));
    }

    #[test]
    fn missing_default_is_an_error_user_layer_optional() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope.kdl");
        let user = write(dir.path(), "user.kdl", "");
        let err = load(&missing, &user, &no_local()).unwrap_err();
        assert!(err.contains("default config missing"), "{err}");
        // user layer absent -> repo layer alone is fine
        let default = write(dir.path(), "default.kdl", "hint { chars \"asdf\" }\n");
        let cfg = load(&default, &missing, &no_local()).unwrap();
        assert_eq!(cfg["hintChars"], json!("asdf"));
    }

    #[test]
    fn bare_identifier_values_parse_without_quotes() {
        // kdl-py's quoting quirk (v1) does not exist in the v2 grammar:
        // a bare identifier is a value
        let dir = tempfile::tempdir().unwrap();
        let default = write(dir.path(), "default.kdl", "keys {\n    gg scrollToTop\n}\n");
        let user = write(dir.path(), "user.kdl", "");
        let cfg = load(&default, &user, &no_local()).unwrap();
        assert_eq!(cfg["keybindings"]["gg"], json!("scrollToTop"));
    }

    #[test]
    fn bare_bool_spelling_parses_via_v1_fallback() {
        // the shared repo file's kdl-py spelling (`thumbnails false`,
        // bare); v2 reserves bare bools, the fallback grammar accepts
        // them. NOTE: v1 and v2 spellings must not mix in ONE file —
        // bare bool is v1-only, bare-identifier values are v2-only, and
        // v1-fallback retries the WHOLE document.
        let dir = tempfile::tempdir().unwrap();
        let default = write(
            dir.path(),
            "default.kdl",
            "title {\n    thumbnails true\n}\n",
        );
        let user = write(dir.path(), "user.kdl", "");
        let cfg = load(&default, &user, &no_local()).unwrap();
        assert_eq!(cfg["thumbnails"], json!(true));
    }

    #[test]
    fn pages_exclude_reads_every_positional_prefix() {
        // one line, several quoted prefixes: the list is positional args on
        // the `exclude` node, not repeated node names (those would fold)
        let cfg = parse(
            "pages {\n    exclude \"https://vault.bitwarden.com\" \"chrome-extension://abc\"\n}\n",
        )
        .unwrap();
        assert_eq!(
            cfg["pages"]["exclude"],
            json!(["https://vault.bitwarden.com", "chrome-extension://abc"])
        );
    }

    #[test]
    fn commands_group_parses_and_merges_by_name() {
        let cfg = parse(
            "commands {\n    gh {\n        desc \"GitHub search\"\n        url \"https://github.com/search?q={q}\"\n        destination \"tab\"\n    }\n}\n",
        )
        .unwrap();
        assert_eq!(cfg["commands"]["gh"]["desc"], json!("GitHub search"));
        assert_eq!(
            cfg["commands"]["gh"]["url"],
            json!("https://github.com/search?q={q}")
        );
        assert_eq!(cfg["commands"]["gh"]["destination"], json!("tab"));
    }

    #[test]
    fn repo_config_kdl_parses_to_expected_shape() {
        // the shipped default file is part of the contract: load it
        // through the same code path (CARGO_MANIFEST_DIR/../config.kdl)
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config.kdl");
        let cfg = load(
            &repo,
            std::path::Path::new("/nonexistent-user-config.kdl"),
            std::path::Path::new("/nonexistent-local.kdl"),
        )
        .unwrap();
        assert_eq!(cfg["statusHeight"], json!(16));
        assert_eq!(cfg["hintChars"], json!("asdfghjkl;qwertyuiopzxcv"));
        assert_eq!(cfg["hintHand"], json!("both"));
        assert_eq!(cfg["scrollStepLines"], json!(1));
        assert_eq!(cfg["cmdBg"], json!("oklch(0.956 0.055 96.2)"));
        assert_eq!(cfg["cmdFg"], json!("oklch(0.344 0.007 48.5)"));
        assert_eq!(cfg["searchNext"], json!("n"));
        assert_eq!(cfg["searchPrev"], json!("p"));
        assert_eq!(cfg["cmdScrollbar"], json!(2));
        assert_eq!(cfg["progressHeight"], json!(2));
        assert_eq!(
            cfg["progressColors"],
            json!("oklch(0.832 0.159 83), oklch(0.765 0.158 110.8)")
        );
        assert_eq!(cfg["hintOpacity"], json!(0.42));
        assert_eq!(cfg["hintFontSize"], json!(14));
        assert_eq!(cfg["hintPrefixBg"], json!("oklch(0.38 0.12 250)"));
        assert_eq!(cfg["hintPrefixTimeout"], json!(3500));
        assert_eq!(cfg["seqTimeout"], json!(1200));
        assert_eq!(cfg["thumbnails"], json!(true));
        assert_eq!(cfg["thumbWidth"], json!(420));
        assert_eq!(cfg["thumbQuality"], json!(72));
        // the export group is structured: scalars, typed ints, and a `sites`
        // map for per-host rules (keyed by node name — repeated KDL nodes fold)
        // no `dir` in the shipped config: the default is `<data>/md`, next to
        // the pictures, and a test that pins a home path would pin the old one
        assert_eq!(cfg["extract"]["dir"], serde_json::Value::Null);
        assert_eq!(cfg["extract"]["frontmatter"], json!(true));
        assert_eq!(cfg["extract"]["minWidth"], json!(120));
        assert_eq!(cfg["extract"]["maxImages"], json!(200));
        // em, and a float must stay a float (the panel multiplies it as one)
        assert_eq!(cfg["indent"], json!(1.4));
        // the shipped file carries no key overrides on purpose: the layout lives in
        // content.js COMMANDS, and an entry here would silently shadow a default
        assert!(
            cfg["keybindings"].as_object().is_none_or(|m| m.is_empty()),
            "shipped config must not override keys"
        );
        assert!(cfg.get("port").is_none(), "server group must not leak");
        // the loopback HTTP port is parsed (config.kdl ships 8899; the daemon decides whether to bind).
        assert_eq!(cfg["server"]["port"], json!(8899));
        // the shipped default declares no guests: a default layer has no directory of
        // its own, so a relative cmd would resolve against the daemon's cwd; machine
        // guests belong in local.kdl with an absolute or `~/…` cmd.
        assert!(
            cfg["extensions"]
                .as_object()
                .is_none_or(|m| m.is_empty()),
            "shipped config must not declare guests"
        );
    }

    #[test]
    fn extensions_http_carrier_parses_url_and_on_list() {
        let parsed = parse(
            "extensions {\n    hooky {\n        url \"http://127.0.0.1:7788/hook\"\n        on \"skiff:page_open\" \"skiff:tag_set\"\n    }\n}\n",
        )
        .expect("parse");
        assert_eq!(
            parsed["extensions"]["hooky"]["url"],
            json!("http://127.0.0.1:7788/hook")
        );
        assert_eq!(
            parsed["extensions"]["hooky"]["on"],
            json!(["skiff:page_open", "skiff:tag_set"])
        );
    }
}
