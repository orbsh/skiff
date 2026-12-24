(() => {
  // crates/skiff-panel/ui/src/i18n.ts
  var lang = "en";
  var ZH = {
    // ---- shared / module chrome ----
    "save": "\u4FDD\u5B58",
    "cancel": "\u53D6\u6D88",
    "Delete": "\u5220\u9664",
    "Markdown": "Markdown",
    "Web": "\u7F51\u9875",
    "Serif": "\u886C\u7EBF",
    "Compact": "\u7D27\u51D1",
    "Mono": "\u7B49\u5BBD",
    "Anthropic beige": "Anthropic \u7C73\u9EC4",
    "Gruvbox Light": "Gruvbox \u6D45\u8272",
    "Gruvbox Dark": "Gruvbox \u6DF1\u8272",
    "Flexoki Light": "Flexoki \u6D45\u8272",
    "GitHub Light": "GitHub \u6D45\u8272",
    "Solarized Light": "Solarized \u6D45\u8272",
    "Tokyo Night": "Tokyo Night",
    "Dracula": "Dracula",
    "default size": "\u9ED8\u8BA4\u5B57\u53F7",
    "generate md": "\u751F\u6210 md",
    "the upsert identity": "\u552F\u4E00\u6807\u8BC6\uFF08\u540C\u540D\u66F4\u65B0\uFF09",
    "domain: * or empty = all, suffix example.com, or /regex/": "\u57DF\u540D\uFF1A* \u6216\u7559\u7A7A = \u5168\u90E8\uFF0C\u540E\u7F00 example.com\uFF0C\u6216 /regex/",
    "selector: optional CSS selector (existence; with text, matches its node text)": "selector\uFF1A\u53EF\u9009 CSS \u9009\u62E9\u5668\uFF08\u68C0\u67E5\u5B58\u5728\u6027\uFF1B\u6709 text \u65F6\u5339\u914D\u5176\u8282\u70B9\u6587\u672C\uFF09",
    "selector: optional CSS selector (existence only; with text, matches its node text)": "selector\uFF1A\u53EF\u9009 CSS \u9009\u62E9\u5668\uFF08\u53EA\u68C0\u67E5\u5B58\u5728\u6027\uFF1B\u6709 text \u65F6\u5339\u914D\u5176\u8282\u70B9\u6587\u672C\uFF09",
    "text: optional literal or /regex/ (page text, or the selector's node text)": "text\uFF1A\u53EF\u9009\u5B57\u9762\u91CF\u6216 /regex/\uFF08\u9875\u9762\u6587\u672C\uFF0C\u6216 selector \u8282\u70B9\u6587\u672C\uFF09",
    "theme": "\u4E3B\u9898",
    "style": "\u98CE\u683C",
    "no git metadata in this build": "\u6B64\u6784\u5EFA\u6CA1\u6709 git \u5143\u6570\u636E",
    "text: optional literal or /regex/": "text\uFF1A\u53EF\u9009\u5B57\u9762\u91CF\u6216 /regex/",
    "text size px (empty = inherit)": "\u6587\u5B57\u5927\u5C0F px\uFF08\u7559\u7A7A\u7EE7\u627F\uFF09",
    "left/right margin px (empty = built-in gutter)": "\u5DE6\u53F3\u8FB9\u8DDD px\uFF08\u7559\u7A7A\u7528\u5185\u7F6E\u7559\u767D\uFF09",
    "when a matching page is opened/captured, write pages/<id>/index.md": "\u5339\u914D\u7684\u9875\u9762\u6253\u5F00/\u91C7\u96C6\u65F6\u5199\u51FA pages/<id>/index.md",
    "generate markdown when a matching page is captured": "\u91C7\u96C6\u5339\u914D\u9875\u9762\u65F6\u751F\u6210 Markdown",
    "enabled: applied to matching markdown documents": "\u542F\u7528\uFF1A\u4F5C\u7528\u4E8E\u5339\u914D\u7684 Markdown \u6587\u6863",
    "enabled: injected into matching pages (disable stops future documents only)": "\u542F\u7528\uFF1A\u6CE8\u5165\u5339\u914D\u9875\u9762\uFF08\u7981\u7528\u53EA\u5F71\u54CD\u4E4B\u540E\u6253\u5F00\u7684\u6587\u6863\uFF09",
    "enabled: handed to the extension on its next poll": "\u542F\u7528\uFF1A\u6269\u5C55\u4E0B\u6B21\u8F6E\u8BE2\u65F6\u751F\u6548",
    "enabled: declared to the extension host": "\u542F\u7528\uFF1A\u58F0\u660E\u7ED9\u6269\u5C55\u5BBF\u4E3B",
    "enabled: compiled into the browser proxy rules": "\u542F\u7528\uFF1A\u7F16\u5165\u6D4F\u89C8\u5668\u4EE3\u7406\u89C4\u5219",
    "a profile needs a name": "\u9875\u9762\u914D\u7F6E\u9700\u8981\u540D\u79F0",
    "font size must be 0 (inherit) or 1..48": "\u5B57\u53F7\u5FC5\u987B\u4E3A 0\uFF08\u7EE7\u627F\uFF09\u6216 1..48",
    "left/right margin must be 0 (built-in gutter) or 1..480 px": "\u5DE6\u53F3\u8FB9\u8DDD\u5FC5\u987B\u4E3A 0\uFF08\u5185\u7F6E\u7559\u767D\uFF09\u6216 1..480 px",
    "a modifier needs a name and code": "\u4FEE\u6539\u5668\u9700\u8981\u540D\u79F0\u548C\u4EE3\u7801",
    "a hook needs a name": "hook \u9700\u8981\u540D\u79F0",
    "a hook needs exactly one of cmd (stdio guest) or url (http endpoint)": "hook \u5FC5\u987B\u4E8C\u9009\u4E00\uFF1Acmd\uFF08stdio \u5B50\u8FDB\u7A0B\uFF09\u6216 url\uFF08http \u7AEF\u70B9\uFF09",
    "idle_ttl must be a non-negative integer": "idle_ttl \u5FC5\u987B\u662F\u975E\u8D1F\u6574\u6570",
    "a proxy rule needs a name and a proxy address": "\u4EE3\u7406\u89C4\u5219\u9700\u8981\u540D\u79F0\u548C\u4EE3\u7406\u5730\u5740",
    "a filter is required (e.g. ||ads.example^)": "\u9700\u8981\u8FC7\u6EE4\u5668\uFF08\u4F8B\u5982 ||ads.example^\uFF09",
    "key must be tpl:<name> or site:<host>": "key \u5FC5\u987B\u662F tpl:<\u540D\u79F0> \u6216 site:<\u4E3B\u673A>",
    "\uFF0B new profile": "\uFF0B \u65B0\u5EFA\u9875\u9762\u914D\u7F6E",
    "\uFF0B new modifier": "\uFF0B \u65B0\u5EFA\u4FEE\u6539\u5668",
    "\uFF0B new hook": "\uFF0B \u65B0\u5EFA hook",
    "\uFF0B new proxy": "\uFF0B \u65B0\u5EFA\u4EE3\u7406\u89C4\u5219",
    "page profiles": "\u9875\u9762\u914D\u7F6E",
    "proxy rules": "\u4EE3\u7406\u89C4\u5219",
    // ---- page view ----
    "filter titles \u2014 Tab/\u2193 selects, Enter opens": "\u7B5B\u9009\u6807\u9898 \u2014 Tab/\u2193 \u9009\u62E9\uFF0CEnter \u6253\u5F00",
    "close search (Esc)": "\u5173\u95ED\u641C\u7D22\uFF08Esc\uFF09",
    "close search": "\u5173\u95ED\u641C\u7D22",
    "show every page": "\u663E\u793A\u5168\u90E8\u9875\u9762",
    "show only unread pages": "\u53EA\u663E\u793A\u672A\u8BFB\u9875\u9762",
    "show only pinned pages": "\u53EA\u663E\u793A\u5DF2\u7F6E\u9876\u9875\u9762",
    "page filter: All / unread / pin": "\u9875\u9762\u7B5B\u9009\uFF1A\u5168\u90E8 / \u672A\u8BFB / \u7F6E\u9876",
    "filter by page type": "\u6309\u9875\u9762\u7C7B\u578B\u7B5B\u9009",
    "filter by tags \u2014 every tag you pick has to match": "\u6309\u6807\u7B7E\u7B5B\u9009 \u2014 \u6240\u9009\u6807\u7B7E\u5FC5\u987B\u5168\u90E8\u5339\u914D",
    "row spacing: normal \u2014 click to change": "\u884C\u8DDD\uFF1A\u6B63\u5E38 \u2014 \u70B9\u51FB\u5207\u6362",
    "row spacing: tight \u2014 click to change": "\u884C\u8DDD\uFF1A\u7D27\u51D1 \u2014 \u70B9\u51FB\u5207\u6362",
    "row spacing: loose \u2014 click to change": "\u884C\u8DDD\uFF1A\u5BBD\u677E \u2014 \u70B9\u51FB\u5207\u6362",
    "what the tree is ordered by; the arrow is the direction": "\u9875\u9762\u6811\u6392\u5E8F\u4F9D\u636E\uFF1B\u7BAD\u5934\u8868\u793A\u65B9\u5411",
    "descending \u2014 click for ascending": "\u964D\u5E8F \u2014 \u70B9\u51FB\u6539\u4E3A\u5347\u5E8F",
    "ascending \u2014 click for descending": "\u5347\u5E8F \u2014 \u70B9\u51FB\u6539\u4E3A\u964D\u5E8F",
    "live pages the daemon listed": "daemon \u5217\u51FA\u7684\u6D3B\u52A8\u9875\u9762",
    "every live page in the store is in the tree": "store \u91CC\u7684\u6240\u6709\u6D3B\u52A8\u9875\u9762\u90FD\u5728\u6811\u4E2D",
    "no opens recorded": "\u8FD8\u6CA1\u6709\u6253\u5F00\u8BB0\u5F55",
    "copy failed: ": "\u590D\u5236\u5931\u8D25\uFF1A",
    "copied link: ": "\u5DF2\u590D\u5236\u94FE\u63A5\uFF1A",
    "closed": "\u5DF2\u5173\u95ED",
    "read \u2014 click to mark unread": "\u5DF2\u8BFB \u2014 \u70B9\u51FB\u6807\u4E3A\u672A\u8BFB",
    "unread \u2014 click to mark read": "\u672A\u8BFB \u2014 \u70B9\u51FB\u6807\u4E3A\u5DF2\u8BFB",
    "pinned \u2014 unpin to delete": "\u5DF2\u7F6E\u9876 \u2014 \u53D6\u6D88\u7F6E\u9876\u540E\u624D\u80FD\u5220\u9664",
    "Delete from the list": "\u4ECE\u5217\u8868\u5220\u9664",
    "Close window": "\u5173\u95ED\u7A97\u53E3",
    "Close sidecar": "\u5173\u95ED\u4FA7\u680F",
    "has a comment": "\u6709\u8BC4\u8BBA",
    "tags \u2014 hover to open the list, click to keep it": "\u6807\u7B7E \u2014 \u60AC\u6D6E\u6253\u5F00\u5217\u8868\uFF0C\u70B9\u51FB\u56FA\u5B9A",
    "all": "\u5168\u90E8",
    "web": "\u7F51\u9875",
    "rss": "RSS",
    "ebook": "\u7535\u5B50\u4E66",
    "recent": "\u6700\u8FD1",
    "time": "\u65F6\u95F4",
    "importance": "\u91CD\u8981\u5EA6",
    "urgency": "\u7D27\u6025\u5EA6",
    "aversion": "\u6392\u65A5\u5EA6",
    "brief": "\u6458\u8981",
    "Copy link": "\u590D\u5236\u94FE\u63A5",
    "\u590D\u5236\u94FE\u63A5": "\u590D\u5236\u94FE\u63A5",
    // ---- profile / proxy / modifier / hook / extractor / adblock ----
    "delete profile ": "\u5220\u9664\u9875\u9762\u914D\u7F6E ",
    "delete proxy rule ": "\u5220\u9664\u4EE3\u7406\u89C4\u5219 ",
    "delete modifier ": "\u5220\u9664\u4FEE\u6539\u5668 ",
    "delete hook ": "\u5220\u9664 hook ",
    "delete filter ": "\u5220\u9664\u8FC7\u6EE4\u5668 ",
    "delete rule ": "\u5220\u9664\u89C4\u5219 ",
    "proxy: host:port, or http:// / socks5:// host:port": "proxy\uFF1Ahost:port\uFF0C\u6216 http:// / socks5:// host:port",
    "cmd: stdio induction guest path (or leave empty for an http endpoint)": "cmd\uFF1Astdio induction \u5B50\u8FDB\u7A0B\u8DEF\u5F84\uFF08HTTP \u7AEF\u70B9\u65F6\u7559\u7A7A\uFF09",
    "url: loopback http://127.0.0.1:port/path endpoint": "url\uFF1A\u672C\u673A\u56DE\u73AF http://127.0.0.1:port/path \u7AEF\u70B9",
    "on: comma-separated event kinds (required for an http endpoint)": "on\uFF1A\u9017\u53F7\u5206\u9694\u7684\u4E8B\u4EF6\u7C7B\u578B\uFF08HTTP \u7AEF\u70B9\u5FC5\u586B\uFF09",
    "idle_ttl: seconds before a quiet guest is reaped; 0 = never reap": "idle_ttl\uFF1A\u7A7A\u95F2\u5B50\u8FDB\u7A0B\u56DE\u6536\u79D2\u6570\uFF1B0 = \u4E0D\u56DE\u6536",
    " resident (start at boot / never reap)": " \u5E38\u9A7B\uFF08\u542F\u52A8\u5373\u8FD0\u884C / \u4E0D\u56DE\u6536\uFF09",
    "code \u2014 the JavaScript injected into matching pages": "code \u2014 \u6CE8\u5165\u5339\u914D\u9875\u9762\u7684 JavaScript",
    "tpl:article  or  site:mp.weixin.qq.com": "tpl:article  \u6216  site:mp.weixin.qq.com",
    "site rows: which template (empty = article)": "\u7AD9\u70B9\u884C\uFF1A\u4F7F\u7528\u54EA\u4E2A\u6A21\u677F\uFF08\u7559\u7A7A = article\uFF09",
    "selector chain, first hit is the root (empty = article, main, [role=main])": "\u9009\u62E9\u5668\u94FE\uFF0C\u9996\u4E2A\u547D\u4E2D\u4E3A\u6839\uFF08\u7559\u7A7A = article, main, [role=main]\uFF09",
    "removed inside the root (empty = the built-in list)": "\u5728\u6839\u5185\u79FB\u9664\uFF08\u7559\u7A7A = \u5185\u7F6E\u5217\u8868\uFF09",
    "keep / drop / link": "keep / drop / link",
    "keep / strip": "keep / strip",
    "page facts for the frontmatter: author, published, site": "frontmatter \u9875\u9762\u4FE1\u606F\uFF1Aauthor, published, site",
    "{date}-{host}-{title} \u2014 the id always leads": "{date}-{host}-{title} \u2014 id \u59CB\u7EC8\u5728\u524D",
    "narrower pictures are not content": "\u5C0F\u4E8E\u6B64\u5BBD\u5EA6\u7684\u56FE\u7247\u4E0D\u7B97\u6B63\u6587",
    " h1: write the title as the first line": " h1\uFF1A\u628A\u6807\u9898\u5199\u6210\u7B2C\u4E00\u884C",
    "stored in the store (ns 13); the next export uses it": "\u4FDD\u5B58\u5728 store\uFF08ns 13\uFF09\uFF1B\u4E0B\u6B21\u5BFC\u51FA\u4F7F\u7528\u5B83",
    "no rules yet \u2014 exports use the built-in article template": "\u8FD8\u6CA1\u6709\u89C4\u5219 \u2014 \u5BFC\u51FA\u4F7F\u7528\u5185\u7F6E article \u6A21\u677F",
    "filter \u2014 a DNR urlFilter: ||ads.example^  /banner\\d+/  ||host^$image": "\u8FC7\u6EE4\u5668 \u2014 DNR urlFilter\uFF1A||ads.example^  /banner\\d+/  ||host^$image",
    "note (why this one is here)": "\u5907\u6CE8\uFF08\u4E3A\u4EC0\u4E48\u52A0\u8FD9\u6761\uFF09",
    "served at GET /adblock; the extension polls every 5 minutes": "\u7531 GET /adblock \u63D0\u4F9B\uFF1B\u6269\u5C55\u6BCF 5 \u5206\u949F\u8F6E\u8BE2\u4E00\u6B21",
    "unknown endpoint": "\u672A\u77E5\u7AEF\u70B9",
    "no managed filters \u2014 the extension's built-in ruleset still applies": "\u6CA1\u6709\u6258\u7BA1\u8FC7\u6EE4\u5668 \u2014 \u6269\u5C55\u5185\u7F6E\u89C4\u5219\u96C6\u4ECD\u7136\u751F\u6548",
    // ---- tag view ----
    "new tag": "\u65B0\u5EFA\u6807\u7B7E",
    "no tags yet \u2014 tag a page first": "\u8FD8\u6CA1\u6709\u6807\u7B7E \u2014 \u5148\u7ED9\u9875\u9762\u52A0\u6807\u7B7E",
    "new root tag": "\u65B0\u5EFA\u6839\u6807\u7B7E",
    "add a child tag": "\u6DFB\u52A0\u5B50\u6807\u7B7E",
    "delete this tag and its subtree": "\u5220\u9664\u6B64\u6807\u7B7E\u53CA\u5176\u5B50\u6811",
    "Delete this tag and everything under it?": "\u5220\u9664\u6B64\u6807\u7B7E\u53CA\u5176\u6240\u6709\u5B50\u6807\u7B7E\uFF1F",
    "forest: ": "\u6807\u7B7E\u6811\uFF1A",
    // ---- event view ----
    "events": "\u4E8B\u4EF6",
    // ---- widget hints ----
    "pin this page": "\u7F6E\u9876\u6B64\u9875\u9762",
    "pinned \u2014 click to unpin": "\u5DF2\u7F6E\u9876 \u2014 \u70B9\u51FB\u53D6\u6D88\u7F6E\u9876",
    "click to put it away, click again to bring it back": "\u70B9\u51FB\u6536\u8D77\uFF0C\u518D\u70B9\u6062\u590D",
    "sometimes a rank card stays": "\u6709\u65F6\u4F1A\u4FDD\u7559\u6392\u5E8F\u5361\u7247",
    "remove ": "\u79FB\u9664 ",
    "add a tag": "\u6DFB\u52A0\u6807\u7B7E",
    "no tags here": "\u8FD9\u91CC\u6CA1\u6709\u6807\u7B7E",
    // ---- settings page chrome ----
    "click to keep the panel open": "\u70B9\u51FB\u4FDD\u6301\u9762\u677F\u6253\u5F00",
    "click to keep the editor open": "\u70B9\u51FB\u4FDD\u6301\u7F16\u8F91\u5668\u6253\u5F00",
    "double-click to type a number": "\u53CC\u51FB\u8F93\u5165\u6570\u5B57",
    "Reset every setting in this section to its file default": "\u5C06\u6B64\u5206\u533A\u6240\u6709\u8BBE\u7F6E\u91CD\u7F6E\u4E3A\u51FA\u5382\u9ED8\u8BA4",
    "export KDL": "\u5BFC\u51FA KDL",
    "hide KDL": "\u9690\u85CF KDL",
    "import KDL": "\u5BFC\u5165 KDL",
    "paste KDL here or export first": "\u5728\u6B64\u7C98\u8D34 KDL\uFF0C\u6216\u5148\u5BFC\u51FA",
    "merge: replace only rows named in the KDL; overwrite: clear the config surface first": "merge\uFF1A\u53EA\u66FF\u6362 KDL \u4E2D\u70B9\u540D\u7684\u884C\uFF1Boverwrite\uFF1A\u5148\u6E05\u7A7A\u914D\u7F6E\u9762",
    " Changes are saved as you make them. The proxy and search URL are store settings now; the config surface (settings, keybindings, modifiers, hooks, adblock, extractors) exports and imports as sparse KDL.": " \u4FEE\u6539\u5373\u65F6\u4FDD\u5B58\u3002\u4EE3\u7406\u548C\u641C\u7D22 URL \u73B0\u5728\u4E5F\u662F store \u8BBE\u7F6E\uFF1B\u914D\u7F6E\u9762\uFF08\u8BBE\u7F6E\u3001\u6309\u952E\u3001\u4FEE\u6539\u5668\u3001hook\u3001adblock\u3001\u63D0\u53D6\u5668\uFF09\u4EE5\u7A00\u758F KDL \u5BFC\u51FA\u548C\u5BFC\u5165\u3002",
    "mode: ": "\u6A21\u5F0F\uFF1A",
    // ---- config.rs group meta ----
    "Page indicator": "\u9875\u9762\u6307\u793A\u5668",
    "The slim strip along the left edge of the window: one chip per page showing the open pages and their position.": "\u7A97\u53E3\u5DE6\u4FA7\u7684\u7EC6\u957F\u6307\u793A\u6761\uFF1A\u6BCF\u4E2A\u9875\u9762\u4E00\u4E2A\u8272\u5757\uFF0C\u663E\u793A\u5DF2\u6253\u5F00\u9875\u9762\u53CA\u5176\u4F4D\u7F6E\u3002",
    "Status bar": "\u72B6\u6001\u680F",
    "The bar along the bottom of each page: title, messages, tags, page controls and reading position.": "\u6BCF\u4E2A\u9875\u9762\u5E95\u90E8\u7684\u680F\uFF1A\u6807\u9898\u3001\u6D88\u606F\u3001\u6807\u7B7E\u3001\u9875\u9762\u63A7\u5236\u548C\u9605\u8BFB\u8FDB\u5EA6\u3002",
    "Link hints": "\u94FE\u63A5\u63D0\u793A",
    "Keyboard labels drawn over clickable links so they can be followed without the mouse.": "\u8986\u76D6\u5728\u53EF\u70B9\u51FB\u94FE\u63A5\u4E0A\u7684\u952E\u76D8\u6807\u7B7E\uFF0C\u65E0\u9700\u9F20\u6807\u5373\u53EF\u8DDF\u968F\u94FE\u63A5\u3002",
    "Console theme": "\u63A7\u5236\u53F0\u4E3B\u9898",
    "Colours used by the index and other console views.": "\u7D22\u5F15\u548C\u5176\u4ED6\u63A7\u5236\u53F0\u89C6\u56FE\u4F7F\u7528\u7684\u914D\u8272\u3002",
    "Scrolling": "\u6EDA\u52A8",
    "Keyboard scroll distance, the page-break marker and the page scrollbar.": "\u952E\u76D8\u6EDA\u52A8\u8DDD\u79BB\u3001\u7FFB\u9875\u6807\u8BB0\u548C\u9875\u9762\u6EDA\u52A8\u6761\u3002",
    "Command panel": "\u547D\u4EE4\u9762\u677F",
    "Colours and scrollbar of the omnibar and command palette.": "\u5730\u5740\u680F\u548C\u547D\u4EE4\u9762\u677F\u7684\u989C\u8272\u4E0E\u6EDA\u52A8\u6761\u3002",
    "Find bar": "\u67E5\u627E\u680F",
    "Appearance of the in-page search bar opened with /.": "\u7528 / \u6253\u5F00\u7684\u9875\u5185\u67E5\u627E\u680F\u5916\u89C2\u3002",
    "Index search": "\u7D22\u5F15\u641C\u7D22",
    "Keys used while walking index search results (Tab or Down from the search box enters the walk).": "\u5728\u7D22\u5F15\u641C\u7D22\u7ED3\u679C\u4E4B\u95F4\u79FB\u52A8\u4F7F\u7528\u7684\u6309\u952E\uFF08\u4ECE\u641C\u7D22\u6846\u6309 Tab \u6216 \u2193 \u8FDB\u5165\u904D\u5386\uFF09\u3002",
    "Loading bar": "\u52A0\u8F7D\u6761",
    "The thin progress bar shown while a page loads.": "\u9875\u9762\u52A0\u8F7D\u65F6\u663E\u793A\u7684\u7EC6\u8FDB\u5EA6\u6761\u3002",
    "Key sequences": "\u6309\u952E\u5E8F\u5217",
    "Timing for two-key shortcuts such as yy and yt.": "yy\u3001yt \u8FD9\u7C7B\u53CC\u952E\u5FEB\u6377\u952E\u7684\u7B49\u5F85\u65F6\u95F4\u3002",
    "Page list & previews": "\u9875\u9762\u5217\u8868\u4E0E\u9884\u89C8",
    "Page-tree layout and hover thumbnails in the console.": "\u63A7\u5236\u53F0\u4E2D\u7684\u9875\u9762\u6811\u5E03\u5C40\u548C\u60AC\u6D6E\u7F29\u7565\u56FE\u3002",
    "Console filters": "\u63A7\u5236\u53F0\u7B5B\u9009",
    "How tag names appear in the filter row.": "\u7B5B\u9009\u884C\u4E2D\u6807\u7B7E\u540D\u7684\u663E\u793A\u65B9\u5F0F\u3002",
    "Browser": "\u6D4F\u89C8\u5668",
    "How text entered in the address line becomes a URL or a search.": "\u5730\u5740\u680F\u8F93\u5165\u7684\u6587\u5B57\u5982\u4F55\u53D8\u6210 URL \u6216\u641C\u7D22\u3002",
    "Interface": "\u754C\u9762",
    "Language used by the console and browser chrome.": "\u63A7\u5236\u53F0\u548C\u6D4F\u89C8\u5668\u754C\u9762\u4F7F\u7528\u7684\u8BED\u8A00\u3002",
    "Console rail": "\u63A7\u5236\u53F0\u8F68\u9053",
    "Tabs along the edge of the console.": "\u63A7\u5236\u53F0\u8FB9\u7F18\u7684\u6807\u7B7E\u680F\u3002",
    "Reader": "\u9605\u8BFB\u5668",
    "PDF pages and EPUB chapters: text size, column width, theme, zoom and remote assets.": "PDF \u9875\u9762\u4E0E EPUB \u7AE0\u8282\uFF1A\u6587\u5B57\u5927\u5C0F\u3001\u680F\u5BBD\u3001\u4E3B\u9898\u3001\u7F29\u653E\u548C\u8FDC\u7A0B\u8D44\u6E90\u3002",
    // ---- config.rs labels ----
    "Language": "\u8BED\u8A00",
    "Line width": "\u7EBF\u6761\u5BBD\u5EA6",
    "Distance from window edge": "\u8DDD\u7A97\u53E3\u8FB9\u7F18\u8DDD\u79BB",
    "Indicator height limit": "\u6307\u793A\u5668\u6700\u5927\u9AD8\u5EA6",
    "Indicator chip ends": "\u6307\u793A\u5757\u7AEF\u70B9",
    "Indicator colours": "\u6307\u793A\u5668\u989C\u8272",
    "Active page marker": "\u5F53\u524D\u9875\u9762\u6807\u8BB0",
    "Font": "\u5B57\u4F53",
    "Height": "\u9AD8\u5EA6",
    "Text colour": "\u6587\u5B57\u989C\u8272",
    "Background colour": "\u80CC\u666F\u989C\u8272",
    "Insert-mode text colour": "\u8F93\u5165\u6A21\u5F0F\u6587\u5B57\u989C\u8272",
    "Insert-mode background": "\u8F93\u5165\u6A21\u5F0F\u80CC\u666F",
    "Background blur": "\u80CC\u666F\u6A21\u7CCA",
    "Layout": "\u5E03\u5C40",
    "Label text colour": "\u6807\u7B7E\u6587\u5B57\u989C\u8272",
    "Label background": "\u6807\u7B7E\u80CC\u666F",
    "Typed digit background": "\u5DF2\u8F93\u5165\u6570\u5B57\u80CC\u666F",
    "Digit prefix timeout": "\u6570\u5B57\u524D\u7F00\u8D85\u65F6",
    "Border colour": "\u8FB9\u6846\u989C\u8272",
    "Border width": "\u8FB9\u6846\u5BBD\u5EA6",
    "Label blur": "\u6807\u7B7E\u6A21\u7CCA",
    "Hint characters": "\u63D0\u793A\u5B57\u7B26\u96C6",
    "Typing hand": "\u8F93\u5165\u624B",
    "Font size": "\u5B57\u53F7",
    "Label opacity": "\u6807\u7B7E\u4E0D\u900F\u660E\u5EA6",
    "Label letter case": "\u6807\u7B7E\u5927\u5C0F\u5199",
    "Page background": "\u9875\u9762\u80CC\u666F",
    "Primary text colour": "\u4E3B\u8981\u6587\u5B57\u989C\u8272",
    "Card and popover background": "\u5361\u7247\u4E0E\u6D6E\u5C42\u80CC\u666F",
    "Button and input background": "\u6309\u94AE\u4E0E\u8F93\u5165\u6846\u80CC\u666F",
    "Borders and dividers": "\u8FB9\u6846\u4E0E\u5206\u9694\u7EBF",
    "Secondary text colour": "\u6B21\u8981\u6587\u5B57\u989C\u8272",
    "Lines per scroll key": "\u6BCF\u6B21\u6EDA\u52A8\u7684\u884C\u6570",
    "Page overlap": "\u7FFB\u9875\u91CD\u53E0",
    "Page-break marker colour": "\u7FFB\u9875\u6807\u8BB0\u989C\u8272",
    "Scrollbar width": "\u6EDA\u52A8\u6761\u5BBD\u5EA6",
    "Scrollbar distance from edge": "\u6EDA\u52A8\u6761\u8DDD\u8FB9\u7F18\u8DDD\u79BB",
    "Scrollbar colour": "\u6EDA\u52A8\u6761\u989C\u8272",
    "Panel background": "\u9762\u677F\u80CC\u666F",
    "Panel text colour": "\u9762\u677F\u6587\u5B57\u989C\u8272",
    "Panel opacity": "\u9762\u677F\u4E0D\u900F\u660E\u5EA6",
    "Candidate scrollbar width": "\u5019\u9009\u5217\u8868\u6EDA\u52A8\u6761\u5BBD\u5EA6",
    "Bar background": "\u680F\u80CC\u666F",
    "Bar text colour": "\u680F\u6587\u5B57\u989C\u8272",
    "Bar opacity": "\u680F\u4E0D\u900F\u660E\u5EA6",
    "Next hit key": "\u4E0B\u4E00\u547D\u4E2D\u6309\u952E",
    "Previous hit key": "\u4E0A\u4E00\u547D\u4E2D\u6309\u952E",
    "Bar thickness": "\u6761\u539A\u5EA6",
    "Progress colours": "\u8FDB\u5EA6\u6761\u989C\u8272",
    "Sequence timeout": "\u5E8F\u5217\u8D85\u65F6",
    "Hover thumbnails": "\u60AC\u6D6E\u7F29\u7565\u56FE",
    "Tree indentation": "\u6811\u7F29\u8FDB",
    "Thumbnail width": "\u7F29\u7565\u56FE\u5BBD\u5EA6",
    "Thumbnail quality": "\u7F29\u7565\u56FE\u8D28\u91CF",
    "Tag names on page rows": "\u9875\u9762\u884C\u4E0A\u7684\u6807\u7B7E\u540D",
    "Tag names in filters": "\u7B5B\u9009\u5668\u4E2D\u7684\u6807\u7B7E\u540D",
    "Proxy server": "\u4EE3\u7406\u670D\u52A1\u5668",
    "Search URL template": "\u641C\u7D22 URL \u6A21\u677F",
    "Text size": "\u6587\u5B57\u5927\u5C0F",
    "Column width": "\u680F\u5BBD",
    "Theme": "\u4E3B\u9898",
    "Initial zoom": "\u521D\u59CB\u7F29\u653E",
    "Remote assets": "\u8FDC\u7A0B\u8D44\u6E90",
    // ---- config.rs help ----
    "Thickness of the page indicator line in pixels.": "\u9875\u9762\u6307\u793A\u7EBF\u6761\u5BBD\u5EA6\uFF08\u50CF\u7D20\uFF09\u3002",
    "Gap in pixels between the page indicator strip and the window's left edge.": "\u9875\u9762\u6307\u793A\u6761\u4E0E\u7A97\u53E3\u5DE6\u8FB9\u7F18\u4E4B\u95F4\u7684\u50CF\u7D20\u8DDD\u79BB\u3002",
    "Maximum height in pixels of the page-position indicator. Pages share the available height and each page in a group counts toward the total.": "\u9875\u9762\u4F4D\u7F6E\u6307\u793A\u5668\u6700\u5927\u9AD8\u5EA6\uFF08\u50CF\u7D20\uFF09\u3002\u591A\u4E2A\u9875\u9762\u5171\u4EAB\u53EF\u7528\u9AD8\u5EA6\uFF0C\u7EC4\u5185\u6BCF\u4E2A\u9875\u9762\u5404\u5360\u4E00\u4EFD\u3002",
    "Round the ends of the indicator chips.": "\u6307\u793A\u5757\u7AEF\u70B9\u4F7F\u7528\u5706\u89D2\u3002",
    "Colour the indicator chips with a gradient from each page's extracted palette. Requires a captured thumbnail.": "\u7528\u9875\u9762\u63D0\u53D6\u7684\u8C03\u8272\u677F\u6E10\u53D8\u7ED9\u6307\u793A\u5757\u4E0A\u8272\u3002\u9700\u8981\u5DF2\u91C7\u96C6\u7F29\u7565\u56FE\u3002",
    "How the current page's chip stands out. Highlight keeps it fully opaque while the others are half opaque. Expand keeps all chips at half opacity and makes the current one thicker and flush with the window edge.": "\u5F53\u524D\u9875\u9762\u7684\u8272\u5757\u5982\u4F55\u7A81\u51FA\u3002highlight\uFF1A\u5F53\u524D\u5757\u5168\u4E0D\u900F\u660E\uFF0C\u5176\u4F59\u534A\u900F\u660E\uFF1Bexpand\uFF1A\u5168\u90E8\u534A\u900F\u660E\uFF0C\u5F53\u524D\u5757\u52A0\u7C97\u5E76\u8D34\u7D27\u7A97\u53E3\u8FB9\u7F18\u3002",
    "CSS font shorthand for the status bar text, for example 12px monospace.": "\u72B6\u6001\u680F\u6587\u5B57\u7684 CSS font \u7B80\u5199\uFF0C\u4F8B\u5982 12px monospace\u3002",
    "Status bar height in pixels.": "\u72B6\u6001\u680F\u9AD8\u5EA6\uFF08\u50CF\u7D20\uFF09\u3002",
    "Colour of the status bar text. Choose auto to pick black or white from the background colour.": "\u72B6\u6001\u680F\u6587\u5B57\u989C\u8272\u3002auto \u4F1A\u6839\u636E\u80CC\u666F\u989C\u8272\u81EA\u52A8\u9009\u9ED1\u6216\u767D\u3002",
    "Background colour of the status bar. Transparency is part of the colour value.": "\u72B6\u6001\u680F\u80CC\u666F\u989C\u8272\u3002\u900F\u660E\u5EA6\u5305\u542B\u5728\u989C\u8272\u503C\u4E2D\u3002",
    "Text colour while a text field has focus. Choose auto to pick black or white from the insert background.": "\u8F93\u5165\u6846\u83B7\u5F97\u7126\u70B9\u65F6\u7684\u6587\u5B57\u989C\u8272\u3002auto \u6839\u636E\u8F93\u5165\u80CC\u666F\u81EA\u52A8\u9009\u9ED1\u6216\u767D\u3002",
    "Background colour of the status bar while a text field has focus.": "\u8F93\u5165\u6846\u83B7\u5F97\u7126\u70B9\u65F6\u7684\u72B6\u6001\u680F\u80CC\u666F\u989C\u8272\u3002",
    "Frosted-glass blur radius in pixels for the status bar. Set to 0 to disable blur.": "\u72B6\u6001\u680F\u6BDB\u73BB\u7483\u6A21\u7CCA\u534A\u5F84\uFF08\u50CF\u7D20\uFF09\u30020 \u8868\u793A\u5173\u95ED\u6A21\u7CCA\u3002",
    "Strip places page controls on the left and status on the right. Chip shows only a compact status chip.": "strip\uFF1A\u9875\u9762\u63A7\u5236\u653E\u5DE6\u4FA7\u3001\u72B6\u6001\u653E\u53F3\u4FA7\uFF1Bchip\uFF1A\u53EA\u663E\u793A\u7D27\u51D1\u7684\u72B6\u6001\u5757\u3002",
    "Colour of the hint characters. Choose auto to pick black or white from the label background.": "\u63D0\u793A\u5B57\u7B26\u989C\u8272\u3002auto \u6839\u636E\u6807\u7B7E\u80CC\u666F\u81EA\u52A8\u9009\u9ED1\u6216\u767D\u3002",
    "Background colour of link hint labels. Its transparency is controlled by label opacity.": "\u94FE\u63A5\u63D0\u793A\u6807\u7B7E\u7684\u80CC\u666F\u989C\u8272\u3002\u900F\u660E\u5EA6\u7531\u6807\u7B7E\u4E0D\u900F\u660E\u5EA6\u63A7\u5236\u3002",
    "Background colour of the typed window-instance digit chip shown in the status bar while the digit waits for its hint key.": "\u5DF2\u8F93\u5165\u7A97\u53E3\u5B9E\u4F8B\u6570\u5B57\u5757\u5728\u7B49\u5F85\u63D0\u793A\u952E\u65F6\u7684\u80CC\u666F\u989C\u8272\u3002",
    "How long in milliseconds a typed window-instance digit waits for its hint key before it is dropped.": "\u5DF2\u8F93\u5165\u7A97\u53E3\u5B9E\u4F8B\u6570\u5B57\u7B49\u5F85\u63D0\u793A\u952E\u7684\u6BEB\u79D2\u6570\uFF0C\u8D85\u65F6\u4E22\u5F03\u3002",
    "Colour of the thin outline around each hint label.": "\u6BCF\u4E2A\u63D0\u793A\u6807\u7B7E\u7EC6\u8F6E\u5ED3\u7684\u989C\u8272\u3002",
    "Outline thickness in pixels. Set to 0 to remove the outline.": "\u8F6E\u5ED3\u5BBD\u5EA6\uFF08\u50CF\u7D20\uFF09\u30020 \u8868\u793A\u53BB\u6389\u8F6E\u5ED3\u3002",
    "Frosted-glass blur radius in pixels behind hint labels. Set to 0 to disable blur.": "\u63D0\u793A\u6807\u7B7E\u80CC\u540E\u7684\u6BDB\u73BB\u7483\u6A21\u7CCA\u534A\u5F84\uFF08\u50CF\u7D20\uFF09\u30020 \u8868\u793A\u5173\u95ED\u6A21\u7CCA\u3002",
    "Characters assigned to links in this order. Put the easiest keys to type first.": "\u6309\u6B64\u987A\u5E8F\u5206\u914D\u94FE\u63A5\u63D0\u793A\u5B57\u7B26\u3002\u628A\u6700\u597D\u6309\u7684\u952E\u653E\u524D\u9762\u3002",
    "Which hand types the hint labels. Both uses the full character pool unchanged. Left or right keeps only keys physically on that hand (US QWERTY layout), preserving the configured order, for one-handed typing.": "\u7528\u54EA\u53EA\u624B\u8F93\u5165\u63D0\u793A\u6807\u7B7E\u3002both \u4F7F\u7528\u5B8C\u6574\u5B57\u7B26\u96C6\uFF1Bleft/right \u53EA\u4FDD\u7559\u8BE5\u624B\u7269\u7406\u6309\u952E\uFF08US QWERTY\uFF09\uFF0C\u4FDD\u6301\u914D\u7F6E\u987A\u5E8F\uFF0C\u9002\u5408\u5355\u624B\u8F93\u5165\u3002",
    "Size of the hint characters in pixels.": "\u63D0\u793A\u5B57\u7B26\u5927\u5C0F\uFF08\u50CF\u7D20\uFF09\u3002",
    "Opacity of hint label backgrounds, from 0 (fully transparent) to 1 (solid).": "\u63D0\u793A\u6807\u7B7E\u80CC\u666F\u7684\u4E0D\u900F\u660E\u5EA6\uFF0C0\uFF08\u5168\u900F\u660E\uFF09\u5230 1\uFF08\u4E0D\u900F\u660E\uFF09\u3002",
    "Show hint characters in lowercase or uppercase.": "\u63D0\u793A\u5B57\u7B26\u4F7F\u7528\u5C0F\u5199\u6216\u5927\u5199\u3002",
    "Background colour of the console.": "\u63A7\u5236\u53F0\u7684\u80CC\u666F\u989C\u8272\u3002",
    "Main text colour in the console.": "\u63A7\u5236\u53F0\u4E3B\u8981\u6587\u5B57\u989C\u8272\u3002",
    "Background colour of cards, popovers and hover panels.": "\u5361\u7247\u3001\u6D6E\u5C42\u548C\u60AC\u6D6E\u9762\u677F\u7684\u80CC\u666F\u989C\u8272\u3002",
    "Background colour of buttons, inputs and resting pills.": "\u6309\u94AE\u3001\u8F93\u5165\u6846\u548C\u9759\u6B62\u80F6\u56CA\u7684\u80CC\u666F\u989C\u8272\u3002",
    "Colour of hairlines, borders and dividers.": "\u7EC6\u7EBF\u3001\u8FB9\u6846\u548C\u5206\u9694\u7EBF\u7684\u989C\u8272\u3002",
    "Colour of counts, hints and secondary labels.": "\u8BA1\u6570\u3001\u63D0\u793A\u548C\u6B21\u8981\u6807\u7B7E\u7684\u989C\u8272\u3002",
    "Number of text lines moved by each scroll-key press.": "\u6BCF\u6B21\u6309\u6EDA\u52A8\u952E\u79FB\u52A8\u7684\u6587\u5B57\u884C\u6570\u3002",
    "Percentage of the viewport kept when paging. A value of 20 leaves an 80% step.": "\u7FFB\u9875\u65F6\u4FDD\u7559\u7684\u89C6\u53E3\u767E\u5206\u6BD4\u300220 \u8868\u793A\u6BCF\u6B21\u7FFB 80%\u3002",
    "Colour of the marker shown at page breaks. Choose a colour that stays visible on warm page backgrounds.": "\u7FFB\u9875\u5904\u5206\u9694\u6807\u8BB0\u7684\u989C\u8272\u3002\u9009\u4E00\u4E2A\u5728\u6696\u8272\u9875\u9762\u80CC\u666F\u4E0A\u4ECD\u53EF\u89C1\u7684\u989C\u8272\u3002",
    "Thickness of the page scrollbar line in pixels. It is set independently of the page indicator.": "\u9875\u9762\u6EDA\u52A8\u6761\u7EBF\u5BBD\uFF08\u50CF\u7D20\uFF09\u3002\u4E0E\u9875\u9762\u6307\u793A\u5668\u72EC\u7ACB\u8BBE\u7F6E\u3002",
    "Gap in pixels between the page scrollbar line and the window's right edge. Set to 0 to place it on the edge.": "\u9875\u9762\u6EDA\u52A8\u6761\u4E0E\u7A97\u53E3\u53F3\u8FB9\u7F18\u7684\u50CF\u7D20\u8DDD\u79BB\u30020 \u8868\u793A\u8D34\u8FB9\u3002",
    "Colour of the page scrollbar line. grey keeps a translucent grey-black that reads on any page; page derives a contrasting tint from each page's captured background colour and falls back to grey until a background is available.": "\u9875\u9762\u6EDA\u52A8\u6761\u989C\u8272\u3002grey \u4E3A\u534A\u900F\u660E\u7070\u9ED1\uFF0C\u5728\u4EFB\u4F55\u9875\u9762\u90FD\u53EF\u89C1\uFF1Bpage \u4ECE\u9875\u9762\u91C7\u96C6\u7684\u80CC\u666F\u8272\u63A8\u5BFC\u5BF9\u6BD4\u8272\uFF0C\u672A\u91C7\u96C6\u524D\u56DE\u9000 grey\u3002",
    "Background colour of the omnibar and command panel. Transparency is controlled by panel opacity.": "\u5730\u5740\u680F\u548C\u547D\u4EE4\u9762\u677F\u80CC\u666F\u989C\u8272\u3002\u900F\u660E\u5EA6\u7531\u9762\u677F\u4E0D\u900F\u660E\u5EA6\u63A7\u5236\u3002",
    "Text colour in the omnibar and command panel.": "\u5730\u5740\u680F\u548C\u547D\u4EE4\u9762\u677F\u6587\u5B57\u989C\u8272\u3002",
    "Opacity of the command panel background, from 0 (transparent) to 1 (solid).": "\u547D\u4EE4\u9762\u677F\u80CC\u666F\u4E0D\u900F\u660E\u5EA6\uFF0C0\uFF08\u900F\u660E\uFF09\u5230 1\uFF08\u4E0D\u900F\u660E\uFF09\u3002",
    "Width in pixels of the candidate list scrollbar. Set to 0 to hide it.": "\u5019\u9009\u5217\u8868\u6EDA\u52A8\u6761\u5BBD\u5EA6\uFF08\u50CF\u7D20\uFF09\u30020 \u9690\u85CF\u3002",
    "Background colour of the in-page find bar. Transparency is controlled by bar opacity.": "\u9875\u5185\u67E5\u627E\u680F\u80CC\u666F\u989C\u8272\u3002\u900F\u660E\u5EA6\u7531\u680F\u4E0D\u900F\u660E\u5EA6\u63A7\u5236\u3002",
    "Text colour in the in-page find bar.": "\u9875\u5185\u67E5\u627E\u680F\u6587\u5B57\u989C\u8272\u3002",
    "Opacity of the find bar background, from 0 (transparent) to 1 (solid).": "\u67E5\u627E\u680F\u80CC\u666F\u4E0D\u900F\u660E\u5EA6\uFF0C0\uFF08\u900F\u660E\uFF09\u5230 1\uFF08\u4E0D\u900F\u660E\uFF09\u3002",
    "Key that moves to the next title match while walking index search results (for example n or Alt+n).": "\u5728\u7D22\u5F15\u641C\u7D22\u7ED3\u679C\u4E4B\u95F4\u79FB\u52A8\u5230\u4E0B\u4E00\u4E2A\u547D\u4E2D\u7684\u6309\u952E\uFF08\u5982 n \u6216 Alt+n\uFF09\u3002",
    "Key that moves to the previous title match while walking index search results (for example p or Alt+p).": "\u5728\u7D22\u5F15\u641C\u7D22\u7ED3\u679C\u4E4B\u95F4\u79FB\u52A8\u5230\u4E0A\u4E00\u4E2A\u547D\u4E2D\u7684\u6309\u952E\uFF08\u5982 p \u6216 Alt+p\uFF09\u3002",
    "Thickness of the page-loading bar in pixels. Set to 0 to hide the bar.": "\u9875\u9762\u52A0\u8F7D\u6761\u539A\u5EA6\uFF08\u50CF\u7D20\uFF09\u30020 \u9690\u85CF\u3002",
    "Colour stops for the loading bar, shown side by side. The bar advances one flat colour at a time from left to right.": "\u52A0\u8F7D\u6761\u7684\u989C\u8272\u505C\u9760\u70B9\uFF0C\u5E76\u6392\u663E\u793A\uFF1B\u52A0\u8F7D\u6761\u4ECE\u5DE6\u5230\u53F3\u9010\u4E2A\u7EAF\u8272\u524D\u8FDB\u3002",
    "How long in milliseconds a two-key shortcut waits for its second key.": "\u53CC\u952E\u5FEB\u6377\u952E\u7B49\u5F85\u7B2C\u4E8C\u952E\u7684\u6BEB\u79D2\u6570\u3002",
    "Capture and keep one preview image per page for console hover cards.": "\u4E3A\u6BCF\u4E2A\u9875\u9762\u91C7\u96C6\u5E76\u4FDD\u7559\u4E00\u5F20\u9884\u89C8\u56FE\uFF0C\u7528\u4E8E\u63A7\u5236\u53F0\u60AC\u6D6E\u5361\u7247\u3002",
    "Indentation per nesting level in the page tree, measured in em.": "\u9875\u9762\u6811\u6BCF\u5C42\u5D4C\u5957\u7684\u7F29\u8FDB\uFF0C\u5355\u4F4D em\u3002",
    "Width in pixels to which preview captures are scaled. The page itself is not resized.": "\u9884\u89C8\u91C7\u96C6\u7F29\u653E\u5230\u7684\u5BBD\u5EA6\uFF08\u50CF\u7D20\uFF09\u3002\u9875\u9762\u672C\u8EAB\u4E0D\u7F29\u653E\u3002",
    "WebP compression quality for preview captures, from 0 to 100.": "\u9884\u89C8\u91C7\u96C6\u7684 WebP \u538B\u7F29\u8D28\u91CF\uFF0C0 \u5230 100\u3002",
    "On a page's title line, show each tag's full path instead of only its own name.": "\u9875\u9762\u6807\u9898\u884C\u663E\u793A\u6807\u7B7E\u5B8C\u6574\u8DEF\u5F84\uFF0C\u800C\u4E0D\u662F\u53EA\u663E\u793A\u540D\u79F0\u3002",
    "In the console filter row, show each tag's full path instead of only its own name.": "\u63A7\u5236\u53F0\u7B5B\u9009\u884C\u663E\u793A\u6807\u7B7E\u5B8C\u6574\u8DEF\u5F84\uFF0C\u800C\u4E0D\u662F\u53EA\u663E\u793A\u540D\u79F0\u3002",
    "Proxy server used by every browser window. This is a launch setting.": "\u6240\u6709\u6D4F\u89C8\u5668\u7A97\u53E3\u4F7F\u7528\u7684\u4EE3\u7406\u670D\u52A1\u5668\u3002\u8FD9\u662F\u542F\u52A8\u8BBE\u7F6E\u3002",
    "URL template used when address-line text is treated as a search query. The placeholder {q} is replaced by the encoded query.": "\u5730\u5740\u680F\u6587\u5B57\u88AB\u5F53\u4F5C\u641C\u7D22\u67E5\u8BE2\u65F6\u7684 URL \u6A21\u677F\u3002\u5360\u4F4D\u7B26 {q} \u4F1A\u66FF\u6362\u4E3A\u7F16\u7801\u540E\u7684\u67E5\u8BE2\u3002",
    "Language of the console and browser chrome. Takes effect immediately; existing pages pick it up when their status bar refreshes.": "\u63A7\u5236\u53F0\u548C\u6D4F\u89C8\u5668\u754C\u9762\u7684\u8BED\u8A00\u3002\u7ACB\u5373\u751F\u6548\uFF1B\u5DF2\u6253\u5F00\u9875\u9762\u5728\u72B6\u6001\u680F\u5237\u65B0\u65F6\u91C7\u7528\u3002",
    "Base text size in pixels for EPUB chapters. Books scale relative to this value.": "EPUB \u7AE0\u8282\u7684\u57FA\u7840\u5B57\u53F7\uFF08\u50CF\u7D20\uFF09\uFF0C\u4E66\u7C4D\u6309\u6B64\u6BD4\u4F8B\u7F29\u653E\u3002",
    "Maximum column width in pixels of an EPUB chapter card. PDF pages keep fitting the window.": "EPUB \u7AE0\u8282\u5361\u7247\u6700\u5927\u680F\u5BBD\uFF08\u50CF\u7D20\uFF09\uFF1BPDF \u9875\u9762\u4ECD\u9002\u5E94\u7A97\u53E3\u3002",
    "Reader surface palette. Auto follows the system colour scheme; dark and light force a choice.": "\u9605\u8BFB\u5668\u914D\u8272\u3002auto \u8DDF\u968F\u7CFB\u7EDF\u914D\u8272\uFF0Cdark/light \u5F3A\u5236\u9009\u62E9\u3002",
    "Initial zoom of PDF pages and text scale of EPUB chapters. The =, - and _ keys change it while reading.": "PDF \u9875\u9762\u521D\u59CB\u7F29\u653E\u4E0E EPUB \u7AE0\u8282\u6587\u5B57\u6BD4\u4F8B\u3002\u9605\u8BFB\u65F6\u53EF\u7528 =\u3001-\u3001_ \u8C03\u6574\u3002",
    "Allow EPUB chapters to load remote images, fonts and styles. Scripts stay blocked either way.": "\u5141\u8BB8 EPUB \u7AE0\u8282\u52A0\u8F7D\u8FDC\u7A0B\u56FE\u7247\u3001\u5B57\u4F53\u548C\u6837\u5F0F\uFF1B\u811A\u672C\u59CB\u7EC8\u963B\u6B62\u3002"
  };
  var PATTERNS = [
    [/^page profiles \((\d+)\)$/, "\u9875\u9762\u914D\u7F6E\uFF08$1\uFF09"],
    [/^proxy rules \((\d+)\) · \* = all traffic$/, "\u4EE3\u7406\u89C4\u5219\uFF08$1\uFF09\xB7 * \u8868\u793A\u5168\u90E8\u6D41\u91CF"],
    [/^(\d+) hooks$/, "Hook \u89C4\u5219\uFF08$1\uFF09"],
    [/^(\d+) modifiers$/, "\u4FEE\u6539\u5668\uFF08$1\uFF09"],
    [/^(\d+) of (\d+) events · head #(\d+)$/, "\u4E8B\u4EF6 $1/$2 \xB7 \u6700\u65B0 #$3"],
    [/^\+(\d+) earlier$/, "\u66F4\u65E9 $1 \u6761"],
    [/^margin (\d+)px$/, "\u5DE6\u53F3\u8FB9\u8DDD $1px"],
    [/^page (\d+)$/, "\u9875\u9762 $1"],
    [/^delete profile (.*)\?$/, "\u5220\u9664\u9875\u9762\u914D\u7F6E $1\uFF1F"],
    [/^delete proxy rule (.*)\?$/, "\u5220\u9664\u4EE3\u7406\u89C4\u5219 $1\uFF1F"],
    [/^delete modifier (.*)\?$/, "\u5220\u9664\u4FEE\u6539\u5668 $1\uFF1F"],
    [/^delete hook (.*)\?$/, "\u5220\u9664 hook $1\uFF1F"],
    [/^delete filter (.*)\?$/, "\u5220\u9664\u8FC7\u6EE4\u5668 $1\uFF1F"],
    [/^delete rule (.*)\?$/, "\u5220\u9664\u89C4\u5219 $1\uFF1F"],
    [/^(\d+) live pages are excluded from the tree: built-ins \(chrome:\/\/, about:, extension pages\) and pages\.exclude$/, "$1 \u4E2A\u6D3B\u52A8\u9875\u9762\u88AB\u6392\u9664\u51FA\u6811\uFF1A\u5185\u7F6E\u9875\u9762\uFF08chrome://\u3001about:\u3001\u6269\u5C55\u9875\uFF09\u53CA pages.exclude"],
    [/^pinned — click to mark (read|unread); unpin in the page status bar$/, "\u5DF2\u7F6E\u9876 \u2014 \u70B9\u51FB\u6807\u4E3A\u5DF2\u8BFB/\u672A\u8BFB\uFF1B\u5728\u9875\u9762\u72B6\u6001\u680F\u53D6\u6D88\u7F6E\u9876"],
    [/^pinned — click to mark unread; unpin in the page status bar$/, "\u5DF2\u7F6E\u9876 \u2014 \u70B9\u51FB\u6807\u4E3A\u672A\u8BFB\uFF1B\u5728\u9875\u9762\u72B6\u6001\u680F\u53D6\u6D88\u7F6E\u9876"],
    [/^pinned — click to mark read; unpin in the page status bar$/, "\u5DF2\u7F6E\u9876 \u2014 \u70B9\u51FB\u6807\u4E3A\u5DF2\u8BFB\uFF1B\u5728\u9875\u9762\u72B6\u6001\u680F\u53D6\u6D88\u7F6E\u9876"],
    [/^Close sidecar (.*) window$/, "\u5173\u95ED\u4FA7\u680F $1 \u7A97\u53E3"],
    [/^profile: (.*)$/, "\u914D\u7F6E\uFF1A$1"],
    [/^default \(built-in\)$/, "\u9ED8\u8BA4\uFF08\u5185\u7F6E\uFF09"],
    [/^reading format$/, "\u9605\u8BFB\u683C\u5F0F"],
    [/^size px$/, "\u5B57\u53F7 px"],
    [/^margin px$/, "\u8FB9\u8DDD px"],
    [/^theme$/, "\u4E3B\u9898"],
    [/^style$/, "\u98CE\u683C"]
  ];
  function trText(text) {
    if (lang !== "zh" || !text) return text;
    const exact = ZH[text];
    if (exact !== void 0) return exact;
    for (const [re, rep] of PATTERNS) {
      if (re.test(text)) return text.replace(re, rep);
    }
    return text;
  }

  // crates/skiff-panel/ui/src/dom.ts
  var S = window.__skiff_solid;
  var createSignal = S.createSignal;
  var createEffect = S.createEffect;
  var createMemo = S.createMemo;
  var createRoot = S.createRoot;
  var onCleanup = S.onCleanup;
  var batch = S.batch;
  var render = S.render;
  var Show = S.Show;
  var For = S.For;
  function txt(value) {
    const node = document.createTextNode("");
    if (typeof value === "function") {
      createEffect(() => {
        node.data = trText(String(value() ?? ""));
      });
    } else {
      node.data = trText(String(value ?? ""));
    }
    return node;
  }
  function append(parent, child) {
    if (child == null || child === false) return;
    if (Array.isArray(child)) {
      for (const c of child) append(parent, c);
      return;
    }
    if (typeof child === "function") {
      parent.appendChild(txt(child));
      return;
    }
    parent.appendChild(child.nodeType ? child : document.createTextNode(trText(String(child))));
  }
  function setProp(node, key, value) {
    if (value == null || value === false) {
      if (key === "value" || key === "checked" || key === "disabled") {
        node[key] = value ?? (key === "value" ? "" : false);
      } else {
        node.removeAttribute(key);
      }
      return;
    }
    if (key === "class" || key === "className") {
      node.setAttribute("class", String(value));
    } else if (key === "style") {
      if (typeof value === "string") node.setAttribute("style", value);
      else {
        for (const [k, v] of Object.entries(value)) {
          if (v == null) continue;
          if (k.startsWith("--")) node.style.setProperty(k, String(v));
          else node.style[k] = String(v);
        }
      }
    } else if (key === "value" || key === "checked" || key === "disabled" || key === "selected") {
      node[key] = value;
    } else if (key === "html") {
      node.innerHTML = String(value);
    } else if (key === "dataset" && typeof value === "object") {
      for (const [k, v] of Object.entries(value)) node.dataset[k] = String(v);
    } else if (key === "text") {
      node.textContent = trText(String(value));
    } else if (key === "title" || key === "placeholder" || key === "aria-label" || key === "data-hint" || key === "alt") {
      node.setAttribute(key, trText(String(value)));
    } else {
      node.setAttribute(key, value === true ? "" : String(value));
    }
  }
  var EVENT_RE = /^on[A-Z]/;
  function bindProps(node, props) {
    if (!props) return;
    for (const [key, value] of Object.entries(props)) {
      if (EVENT_RE.test(key)) {
        const type = key.slice(2).toLowerCase();
        node.addEventListener(type, value);
      } else if (typeof value === "function") {
        createEffect(() => setProp(node, key, value()));
      } else if (key === "style" && value && typeof value === "object") {
        for (const [k, v] of Object.entries(value)) {
          if (typeof v === "function") {
            createEffect(() => {
              const val = v();
              if (k.startsWith("--")) node.style.setProperty(k, String(val ?? ""));
              else node.style[k] = String(val ?? "");
            });
          }
        }
        const statics = {};
        for (const [k, v] of Object.entries(value)) if (typeof v !== "function") statics[k] = v;
        setProp(node, "style", statics);
      } else {
        setProp(node, key, value);
      }
    }
  }
  function el(tag, props, ...children) {
    const node = document.createElement(tag);
    bindProps(node, props);
    for (const c of children) append(node, c);
    return node;
  }
  function svg(tag, attrs, ...children) {
    const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    bindProps(node, attrs);
    for (const c of children) append(node, c);
    return node;
  }
  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  // crates/skiff-panel/ui/src/widgets.ts
  var FLAME_VIEWBOX = "-6.5 -19 288 288";
  var STAR = "M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.12 2.12 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.12 2.12 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.12 2.12 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.12 2.12 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.12 2.12 0 0 0 1.597-1.16z";
  var HEART = "M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5z";
  var FLAME = "M128 239C76 239 39 205 39 158c0-38 23-64 48-91 17-19 27-39 29-56 27 22 42 48 44 76 16-11 27-25 34-43 25 29 42 64 42 106 0 53-40 89-108 89Z";
  var THUMBS_DOWN = "M15 3H6c-.83 0-1.54.5-1.84 1.22l-3.02 7.05c-.09.23-.14.47-.14.73v2c0 1.1.9 2 2 2h6.31l-.95 4.57-.03.32c0 .41.17.79.44 1.06L9.83 23l6.59-6.59c.36-.36.58-.86.58-1.41V5c0-1.1-.9-2-2-2zm4 0v12h4V3h-4z";
  var GLYPH = {
    imp: ["0 0 24 24", STAR],
    rate: ["0 0 24 24", HEART],
    urg: [FLAME_VIEWBOX, FLAME],
    avr: ["0 0 24 24", THUMBS_DOWN]
  };
  function svgOf(viewBox, shapes) {
    const root = svg("svg", { viewBox, "aria-hidden": "true" });
    for (const shape of shapes) {
      const { t, ...attrs } = shape;
      root.appendChild(svg(t, attrs));
    }
    return root;
  }
  function rankMark(kind) {
    const g = GLYPH[kind] || GLYPH.urg;
    return svgOf(g[0], [{ t: "path", d: g[1], fill: "currentColor" }]);
  }
  function plusSvg() {
    return svgOf("0 0 12 12", [{
      t: "path",
      d: "M6 2.6v6.8M2.6 6h6.8",
      fill: "none",
      stroke: "currentColor",
      "stroke-width": "1.3",
      "stroke-linecap": "round"
    }]);
  }
  function hintAttrs(hint, title, text) {
    const out = {};
    if (hint) out["data-hint"] = text;
    if (title != null) out.title = title;
    return out;
  }
  var PUSH_PIN = "M16 9V4h1c.55 0 1-.45 1-1s-.45-1-1-1H7c-.55 0-1 .45-1 1s.45 1 1 1h1v5c0 1.66-1.34 3-3 3v2h5.97v7l1 1 1-1v-7H19v-2c-1.66 0-3-1.34-3-3z";
  function pinGlyph(pinned, size = 13) {
    const root = svg("svg", {
      width: String(size),
      height: String(size),
      viewBox: "0 0 13 13",
      "aria-hidden": "true"
    });
    root.appendChild(svg("path", {
      d: PUSH_PIN,
      transform: `scale(${13 / 24})`,
      fill: pinned ? "currentColor" : "none",
      stroke: "currentColor",
      "stroke-width": pinned ? "0" : "1.6",
      "stroke-linejoin": "round"
    }));
    return root;
  }
  var COMMENT = "M21.99 4c0-1.1-.89-2-1.99-2H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h14l4 4V4z";
  var COMMENT_OUTLINE = "M20 2H4c-1.1 0-2 .9-2 2v18l4-4h14c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm0 14H6l-2 2V4h16v12z";
  function commentGlyph(has = false, size = 13) {
    const root = svg("svg", {
      width: String(size),
      height: String(size),
      viewBox: "0 0 13 13",
      "aria-hidden": "true"
    });
    root.appendChild(svg("path", {
      d: has ? COMMENT : COMMENT_OUTLINE,
      transform: `scale(${13 / 24})`,
      fill: has ? "currentColor" : "none",
      stroke: "currentColor",
      "stroke-width": has ? "0" : "1.4",
      "stroke-linejoin": "round"
    }));
    return root;
  }
  function markGlyph(read) {
    const root = svg("svg", {
      width: "13",
      height: "13",
      viewBox: "0 0 13 13",
      "aria-hidden": "true"
    });
    if (read) {
      root.appendChild(svg("path", {
        d: "M10.9 3.4 5.2 9.1 2.3 6.2",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.5",
        "stroke-linecap": "round",
        "stroke-linejoin": "round"
      }));
    } else {
      root.appendChild(svg("circle", { cx: "6.5", cy: "6.5", r: "2.1", fill: "currentColor" }));
    }
    return root;
  }
  function Mark(props) {
    const btn = el("button", { class: "rd", "data-hint": "unread \u2014 click to mark read" }, markGlyph(false));
    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      props.onToggle();
    });
    createEffect(() => {
      const read = !!props.read();
      btn.className = "rd" + (read ? " done" : "");
      btn.dataset.hint = read ? "read \u2014 click to mark unread" : "unread \u2014 click to mark read";
      clear(btn);
      btn.appendChild(markGlyph(read));
    });
    return btn;
  }
  function Pin(props) {
    const btn = el("button", { class: "rd", "data-hint": "pin this page" }, pinGlyph(false));
    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      props.onToggle();
    });
    createEffect(() => {
      const pinned = !!props.pinned();
      btn.className = "rd" + (pinned ? " pin" : "");
      btn.dataset.hint = pinned ? "pinned \u2014 click to unpin" : "pin this page";
      clear(btn);
      btn.appendChild(pinGlyph(pinned));
    });
    return btn;
  }
  function RankFuse(props) {
    const [open, setOpen] = createSignal(false);
    const [hover, setHover] = createSignal(null);
    const [stash, setStash] = createSignal(null);
    const cur = () => props.value() | 0;
    const shown = () => hover() != null ? hover() + 1 : cur();
    const has = () => shown() > 0;
    const chipBase = () => `${props.chipClass || "thr"}${props.axisClass ? " " + props.axisClass : ""}`;
    const chipTitle = props.quick ? "click to put it away, click again to bring it back" : props.title || props.label;
    const head = () => {
      const g = el("span", { class: "g" }, rankMark(props.kind));
      if (has()) g.appendChild(el("b", { class: "mark-n" }, String(shown())));
      return g;
    };
    const toggle = () => {
      if (!props.quick) return;
      const now = cur();
      if (now > 0) {
        setStash(now);
        props.onSet(null);
      } else if (stash() != null) props.onSet(stash());
      setOpen(false);
    };
    const chip = () => {
      const c = el("span", {
        class: chipBase(),
        ...hintAttrs(props.hint, props.quick ? chipTitle : props.title, chipTitle)
      }, head());
      c.addEventListener("click", (e) => {
        e.stopPropagation();
        toggle();
      });
      return c;
    };
    const chipHold = chip();
    const chipHead = chip();
    const picks = [1, 2, 3, 4, 5].map((n, i) => {
      const b = el("button", {
        class: "fuse-pick",
        ...hintAttrs(props.hint, void 0, `${props.label} ${n}`)
      }, rankMark(props.kind));
      b.addEventListener("mouseenter", () => setHover(i));
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        props.onSet(cur() === n ? null : n);
        setOpen(false);
      });
      return b;
    });
    const list = el("span", { class: "fuse-list" }, picks);
    list.addEventListener("mouseleave", () => setHover(null));
    const up = props.place !== "down";
    const card = el("span", {
      class: "fuse-card" + (props.horizontal ? " row" : "") + (up ? " up" : "")
    }, chipHead, list);
    const host = el("div", { class: "skiff-ui" });
    host.style.cssText = "position:fixed;z-index:2147483647;display:none;width:max-content;--tint:" + (props.tint || "currentColor");
    host.appendChild(card);
    let closeT = 0;
    let anchorAt = { x: 0, y: 0 };
    let watchRaf = 0;
    const cancel = () => {
      if (closeT) {
        clearTimeout(closeT);
        closeT = 0;
      }
    };
    const shut = () => {
      cancel();
      setOpen(false);
      setHover(null);
    };
    const removeHost = () => {
      cancel();
      if (watchRaf) {
        window.cancelAnimationFrame(watchRaf);
        watchRaf = 0;
      }
      host.style.display = "none";
      host.remove();
    };
    try {
      onCleanup(removeHost);
    } catch {
    }
    const scheduleClose = () => {
      cancel();
      closeT = window.setTimeout(shut, 160);
    };
    const place = () => {
      const r = chipHold.getBoundingClientRect();
      const w = host.offsetWidth || 120;
      const h = host.offsetHeight || 24;
      anchorAt = { x: r.left, y: r.top };
      host.style.left = Math.max(2, Math.min(r.left, window.innerWidth - w - 2)) + "px";
      host.style.top = (up ? Math.max(2, r.bottom - h) : r.top) + "px";
    };
    const root = el("span", {
      class: "fuse" + (props.axisClass ? " " + props.axisClass : ""),
      style: "--tint:" + (props.tint || "currentColor")
    }, chipHold);
    root.addEventListener("mousemove", () => {
      cancel();
      if (!open()) setOpen(true);
    }, { passive: true });
    root.addEventListener("mouseleave", scheduleClose);
    host.addEventListener("mouseenter", cancel);
    host.addEventListener("mouseleave", scheduleClose);
    const watch = () => {
      watchRaf = 0;
      if (!open()) return;
      const r = chipHold.getBoundingClientRect();
      if (!root.isConnected || Math.abs(r.left - anchorAt.x) > 1 || Math.abs(r.top - anchorAt.y) > 1) {
        shut();
        host.style.display = "none";
        host.remove();
        return;
      }
      watchRaf = window.requestAnimationFrame(watch);
    };
    createEffect(() => {
      const lit = hover() != null ? hover() + 1 : cur();
      chipHold.className = chipBase() + (cur() > 0 ? " on" : "") + (open() ? " hidden" : "");
      chipHead.className = chipBase() + (has() ? " on" : "");
      card.className = "fuse-card" + (props.horizontal ? " row" : "") + (up ? " up" : "");
      for (let i = 0; i < picks.length; i++) picks[i].className = "fuse-pick" + (i < lit ? " lit" : "");
      if (open()) {
        if (!host.isConnected) document.documentElement.appendChild(host);
        host.style.display = "block";
        place();
        if (!watchRaf) watchRaf = window.requestAnimationFrame(watch);
      } else {
        if (watchRaf) {
          window.cancelAnimationFrame(watchRaf);
          watchRaf = 0;
        }
        host.style.display = "none";
        host.remove();
      }
      clear(chipHold);
      chipHold.appendChild(head());
      clear(chipHead);
      chipHead.appendChild(head());
    });
    return root;
  }
  function Capsule(props) {
    const node = el("span", {
      class: "capsule",
      ...hintAttrs(props.hint, props.title, props.path)
    });
    const all = String(props.path || "").split("::").filter(Boolean);
    const last = all.length - 1;
    const leafOnly = props.leafOnly !== false;
    const segs = leafOnly ? all.slice(Math.max(0, last)) : all;
    segs.forEach((s, i) => node.appendChild(
      el("span", { class: "seg" + (leafOnly || i === last ? " leaf" : "") }, s)
    ));
    if (props.onRemove) {
      const x = el("span", {
        class: "cp-x",
        ...hintAttrs(props.hint, void 0, "remove " + props.path)
      }, "\u2715");
      x.addEventListener("click", (e) => {
        e.preventDefault();
        e.stopPropagation();
        props.onRemove();
      });
      node.appendChild(x);
    }
    return node;
  }
  function Plus(props) {
    const b = el("button", {
      class: "plus-b",
      "data-hint": props.title || "add a tag"
    }, plusSvg());
    b.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      props.onClick(b);
    });
    return b;
  }
  var parentOf = (path) => {
    const i = path.lastIndexOf("::");
    return i < 0 ? "" : path.slice(0, i);
  };
  function pickerRows(roots) {
    const rows = [];
    const walk = (nodes, prefix) => {
      for (const n of nodes || []) {
        const path = prefix ? `${prefix}::${n.name}` : n.name;
        const plain = n.rank == null && n.rank_axis == null;
        if (!prefix) {
          if (plain) rows.push({ id: n.id, name: n.name, path, pick: false });
        } else if (!n.root && plain) {
          rows.push({ id: n.id, name: n.name, path, pick: true });
        }
        if (n.children?.length) walk(n.children, path);
      }
    };
    walk(roots || [], "");
    return rows;
  }
  function TagPicker(props) {
    const [level, setLevel] = createSignal("");
    const [trail, setTrail] = createSignal([]);
    const cols = el("div", { class: "lcols" });
    let chosenSet = new Set(props.chosen ? props.chosen() : []);
    let base = null;
    let trailDom = [];
    let rowsRef = null;
    const rowsNow = () => props.rows() || [];
    const hasKids = (path, rows) => rows.some((r) => parentOf(r.path) === path);
    const at = (path, rows) => rows.filter((r) => parentOf(r.path) === path);
    const down = props.dir === "down";
    function placeTrail() {
      const colsTop = cols.getBoundingClientRect().top;
      for (const c of trailDom) {
        if (!c.row || !c.row.isConnected) continue;
        const pr = c.row.getBoundingClientRect();
        const h = c.el.getBoundingClientRect().height;
        const margin = down ? pr.top - colsTop - 4 : pr.bottom + 4 - colsTop - h;
        c.el.style.marginTop = margin + "px";
      }
    }
    function buildColumn(path, colIndex, rows) {
      const column = el("div", { class: "lcol" });
      const items = /* @__PURE__ */ new Map();
      const list = at(path, rows);
      if (!list.length) column.appendChild(el("div", { class: "mempty" }, "no tags here"));
      for (const r of list) {
        const pickable = r.pick !== false;
        const item = el("button", {
          class: "fitem" + (pickable && chosenSet.has(r.id) ? " on" : ""),
          "data-hint": r.path,
          title: r.path
        }, r.name || r.path.split("::").pop());
        if (pickable) items.set(r.id, item);
        const row = el("div", { class: "frow" }, item);
        const kids = hasKids(r.path, rows);
        if (kids) row.appendChild(el("span", { class: "fgo" }, "\u203A"));
        row.addEventListener("mousemove", () => {
          const cur = trail();
          const prefix = colIndex < 0 ? [] : cur.slice(0, colIndex + 1);
          const want = kids ? prefix.concat([{ path: r.path, row }]) : prefix;
          if (want.length !== cur.length || want.some((s, i) => s.path !== cur[i].path || s.row !== cur[i].row)) {
            setTrail(want);
          }
        });
        item.addEventListener("click", (e) => {
          e.stopPropagation();
          if (colIndex < 0 && !pickable) {
            setLevel(r.path);
            setTrail([]);
            return;
          }
          if (pickable) props.onToggle(r.id);
        });
        column.appendChild(row);
      }
      return { el: column, items, path };
    }
    createEffect(() => {
      const lv = level();
      const rows = rowsNow();
      if (base) base.el.remove();
      base = buildColumn(lv, -1, rows);
      cols.insertBefore(base.el, cols.firstChild);
    });
    createEffect(() => {
      const want = trail();
      const rows = rowsNow();
      if (rows !== rowsRef) {
        for (const c of trailDom) c.el.remove();
        trailDom = [];
        rowsRef = rows;
      }
      let keep = 0;
      while (keep < want.length && keep < trailDom.length && trailDom[keep].path === want[keep].path) {
        trailDom[keep].row = want[keep].row;
        keep++;
      }
      while (trailDom.length > keep) trailDom.pop().el.remove();
      for (let i = keep; i < want.length; i++) {
        const built = buildColumn(want[i].path, i, rows);
        trailDom.push({ ...built, path: want[i].path, row: want[i].row });
        cols.appendChild(built.el);
      }
      placeTrail();
    });
    createEffect(() => {
      chosenSet = props.chosen ? props.chosen() : /* @__PURE__ */ new Set();
      const mark = (items) => {
        for (const [id, item] of items) item.classList.toggle("on", chosenSet.has(id));
      };
      if (base) mark(base.items);
      for (const c of trailDom) mark(c.items);
    });
    return cols;
  }
  function openPicker(anchor, opts) {
    const [rows, setRows] = createSignal(opts.rows || []);
    const [chosen, setChosen] = createSignal(opts.chosen || /* @__PURE__ */ new Set());
    const host = el("div", { class: "skiff-ui" });
    host.style.cssText = "position:fixed;z-index:2147483647;display:block;width:max-content;visibility:hidden";
    document.documentElement.appendChild(host);
    const dispose = render(() => TagPicker({
      rows,
      chosen,
      dir: opts.dir || "up",
      onToggle: (id) => {
        const cur = chosen();
        const next = new Set(cur);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        setChosen(next);
        opts.onToggle(id);
      }
    }), host);
    let placed = false;
    let anchorAt = { x: 0, y: 0 };
    let watchRaf = 0;
    const place = () => {
      const r = anchor.getBoundingClientRect();
      anchorAt = { x: r.left, y: r.top };
      const w = host.getBoundingClientRect().width;
      if (!w) return;
      host.style.left = Math.max(4, Math.min(r.left, window.innerWidth - w - 4)) + "px";
      if (opts.placement === "auto" && r.bottom + 340 <= window.innerHeight) {
        host.style.top = r.bottom + 2 + "px";
        host.style.bottom = "";
      } else {
        host.style.top = "";
        host.style.bottom = window.innerHeight - r.top + 4 + "px";
      }
      if (!placed) {
        placed = true;
        host.style.visibility = "visible";
      }
    };
    place();
    if (!placed) requestAnimationFrame(place);
    let ro = null;
    if (window.ResizeObserver) {
      ro = new ResizeObserver(place);
      ro.observe(host);
    }
    let closeT = 0;
    const keep = () => {
      if (closeT) {
        clearTimeout(closeT);
        closeT = 0;
      }
    };
    let closed = false;
    const close = () => {
      if (closed) return;
      closed = true;
      keep();
      if (watchRaf) {
        window.cancelAnimationFrame(watchRaf);
        watchRaf = 0;
      }
      document.removeEventListener("mousedown", onDoc, true);
      document.removeEventListener("keydown", onKey, true);
      host.removeEventListener("mouseenter", keep);
      host.removeEventListener("mouseleave", leave);
      if (ro) ro.disconnect();
      if (typeof dispose === "function") {
        try {
          dispose();
        } catch {
        }
      }
      host.remove();
      opts.onClose?.();
    };
    const watch = () => {
      watchRaf = 0;
      if (closed) return;
      const r = anchor.getBoundingClientRect();
      if (!anchor.isConnected || Math.abs(r.left - anchorAt.x) > 1 || Math.abs(r.top - anchorAt.y) > 1) {
        close();
        return;
      }
      watchRaf = window.requestAnimationFrame(watch);
    };
    watchRaf = window.requestAnimationFrame(watch);
    const leave = () => {
      keep();
      closeT = window.setTimeout(close, 180);
    };
    const onDoc = (e) => {
      if (!host.contains(e.target) && e.target !== anchor) close();
    };
    const onKey = (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        close();
      }
    };
    host.addEventListener("mouseenter", keep);
    host.addEventListener("mouseleave", leave);
    window.setTimeout(() => {
      if (closed) return;
      document.addEventListener("mousedown", onDoc, true);
      document.addEventListener("keydown", onKey, true);
    }, 0);
    return { el: host, setRows, setChosen, close, keep, leave };
  }

  // crates/skiff-panel/ui/page-widgets.ts
  window.SkiffWidgets = {
    Mark,
    Pin,
    RankFuse,
    Capsule,
    Plus,
    TagPicker,
    openPicker,
    pickerRows,
    rankMark,
    plusSvg,
    svgOf,
    commentGlyph
  };
})();
