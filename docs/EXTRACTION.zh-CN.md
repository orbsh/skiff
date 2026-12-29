# 提取：一条默认流水线加分层规则

状态：规则流水线已实现（ADR-0014）。目前只有 Markdown 一个输出目标；block model 允许的 JSON 目标仅是设计——今天没有 `/extract_json` verb，也没有 JSON 导出路径。设计记录见 `docs/ADR-0014-extractor-pipelines.md`；markdown 文件形状见 `docs/ADR-0008-markdown-export.md`。

## 模型

提取把一张活页面变成一份文档，不需要每站一份模板。由三件事完成：

- **默认流水线**遍历一次 DOM：选内容根（content root）、跳过要丢的元素、把剩下的走成 block 列表、渲染 block 列表。它不需要任何规则，每张页面都从它开始。
- **特化规则**是按页面特征匹配的记录——host 后缀、URL 模式、CSS selector、text 模式。命中的规则是挂进流水线各阶段的小 hook，不是流水线的替代品：它只处理默认流水线做错的那一部分。
- **一个引擎**组合它们。页面引擎（`crates/skiff-window/src/markdown.js`）拿到 daemon 给出的有序规则表，按层序在所有命中的规则上跑同一个 block model 和同一个共享 context，再渲染出目标格式。

规则是 store 里的行。console 的 `extractor` 面编辑它们，同样的 verbs 也可以由脚本或 AI 编辑；一条规则是针对默认流水线的差异，不是每个页面模板重写的完整脚本。默认输出已经正确的页面不需要规则。规则作用于 block model，从不作用于 Markdown 文本，所以规则集与目标渲染器无关。

## 层与优先级

两层参数加一个 hook 顺序；后一层胜出，规则留空的字段保留下面一层的值。

扁平（legacy）参数——`content`、`drop`、`cover`、`images`、`links`、`meta`、`filename`、`minWidth`、`minHeight`、`maxImages`、`h1`——逐字段合并，从低到高：

1. 内置默认值（引擎的 `RULES`，与 `extract::defaults()` 一致）；
2. 配置文件的 `extract { }` 组；
3. 配置文件的 `extract.sites`——按 host 后缀匹配，由宽到长；
4. store 的 `tpl:<name>`——被最具体的命中 `site:` 行指定的模板，没有则 `article`（`tpl:article`）；
5. store 的 `site:<host>` 行——按 host 后缀匹配，由宽到长。

Pipeline hook 遵循同样的精神，越具体越靠后，所有 match 成立的规则都保留：

1. 带 `source` 的配置 `extract.sites` 条目——host 后缀由宽到长；
2. 选中的 store 模板的 hook（`tpl:<name>`）；
3. store 的 `site:<host>` hook——host 后缀由宽到长；
4. store 的 `rule:<name>` hook——host 条件由 daemon 预过滤，host 由宽到长，再按 key 排序。

match 对象是数据，形状与 Markdown profile 条件相同：`host`（后缀匹配，开头的点被忽略）、`url`（字面子串或 `/regex/`）、`selector`（必须在文档中存在的 CSS selector）与 `text`（字面或 `/regex/`，有 selector 时匹配该 selector 的文本，没有 selector 时匹配页面正文）。daemon 过滤它不用 DOM 就能看到的部分（host 后缀、模板、site 行）；页面在 `ruleMatches` 里评估完整 match 对象，因为 selector 与 text 需要活的文档。

优先级是一个顺序，不是数字；它是细化，不是选择。所有命中的规则按上面的顺序运行；同一阶段内，后执行的 op 看到前面 op 留下的结果，可以隐藏、改写、删除或替换它。key 与前一行相同的规则在该层替换那一行，更具体的 host 或层总是更靠后。没有隐式短路：命中的规则不会停掉默认流水线或其他规则，除非它显式删除或隐藏了它们的输出。一条规则只携带默认流水线做错的那一部分。

## 阶段与 block model

DOM 遍历产出 block，不是字符串。规则与渲染器作用于同一个模型。

- **select**——daemon 构建有序 pipeline（`extract::pipeline_for`，扁平参数由 `rules_for` 合并）；页面引擎随后对每条规则评估 `ruleMatches`，并用 `new Function(source)()` 实例化其 source（工厂函数返回 hooks；加载错误会被记录并跳过该规则）。
- **dom(ctx)**——遍历前运行的 hook。规则可以查询元素、改写提取文本、从本次提取中隐藏或删除节点、把值存进 `ctx.data`。活的页面 DOM 从不被改动：`ctx.hide` 把节点加进提取的 skip 集合，`ctx.text` 写进提取的 rewrite 映射。
- **walk**——DOM 遍历（`blocks(root, st)`）应用 skip/rewrite 映射，把内容根变成 block 对象：`heading`（带 `level`）、`paragraph`、`quote`、`list`、`code`、`table`、`image`、`rule`、`raw`。带行号的阶段运行之前会先合成一个标题块（`h1`）。
- **emit(ctx, doc)**——hook 作用于 block 列表：按 block 索引或按行谓词（`atLine`）插入、包裹、删除、替换、隐藏一个 block。
- **md(ctx, doc)**——hook 作用于渲染后的文档：搬移 block、插到标题之后、插入 `ctx.data` 携带的值、重排、合并。
- **finish**——已有的尾部：`doc.toMarkdown()`、`meta()`，以及 daemon 侧的 filename（`extract::filename_for`）与 frontmatter（`export.rs`）。

context 对象每次提取一个：`url`、`host`、`title`、`root`、`data`（本次提取的所有阶段和所有规则共享的普通对象）、`query`/`queryAll`、`hide(target)`、`text(target, valueOrFn)` 以及 block 工厂。文档对象（`doc`）暴露 `blocks`、`block`、`insert`、`insertAtLine`、`replaceAtLine`、`removeAtLine`、`line`、`removeWhere`、`insertAfterTitle` 与 `toMarkdown`。行号是当前文档的、从 1 开始的非空渲染 Markdown 行数，标题计入；空白分隔行从不计数。结构性 op 使用 block 索引；`insertAtLine` 是给按输出行思考的规则准备的便利谓词。原始 Markdown 正则不是结构性 API——代码块、列表和引用跨多行。

规则是同步的 JavaScript 函数体，其工厂函数返回 `{ dom, emit, md }`。没有 import、没有网络、没有 timer、没有 await。规则在某阶段抛出异常时会被记录（`window.__skiff_rule_errors`、`console.warn`）并跳过；默认流水线与其他规则继续。规则状态只在一次提取内存在；`ctx.data` 是跨阶段的契约，闭包只在单个规则实例内有效，既不共享也不持久化。

两个调用方跑同一个引擎：导出（`m`）异步请求 `/extract_for` 然后运行 `pageAsMarkdown`；capture/collect/batch 用 `window.__skiff_rules(rules, pipeline)` 推入同一份计划并同步运行 `__skiff_capture_now()`。source 必须在同步调用之前到达。

## 各部分所在

- Daemon：`crates/skiffd/src/extract.rs`——`defaults`、`rules_for`（扁平合并）、`pipeline_for`（hook 顺序）、`filename_for`，以及 `host_of` 后缀规则。Verbs `/extract_for`、`/extract_rule_ls`、`/extract_rule_set`、`/extract_rule_del`；markdown 文件写入与 frontmatter 在 `export.rs`。
- 页面引擎：`crates/skiff-window/src/markdown.js`——`RULES` 兜底默认值、`ruleMatches`、`blocks`、`makeDoc`、`makeContext`、`runStage`、`pageAsMarkdown`，以及导出/采集入口（`__skiff_export`、`__skiff_capture_now`、`__skiff_rules`）。
- Store：`ExtractRule`（ns 15）保存规则身份（`key`）和 legacy 参数字段；`ExtractHook`（ns 21）保存 `matcher`（match JSON）、`source`（JS）、`enabled`、`updated_at`——独立侧表，因为 okm 拒绝在不做 layout generation 的情况下给已有表加字段。`rule:<name>` 行有一条空的 `ExtractRule` 行加它的 hook；`tpl:`/`site:` 行也可以带 hook。
- Console：`crates/skiff-panel/ui/src/extractor.ts` 编辑 key、match 的 host/url/selector/text、legacy 字段与 JS source；保存时在写 store 之前解析 source（`new Function`，不执行），并在该行旁边显示解析错误。

规则在页面的 main world 中求值；`new Function` 已在 `mp.weixin.qq.com` 上验证可运行。ADR-0014 要求 runner 在严格 CSP 页面上也能工作——main world 拒绝时改用 isolated world——而不是静默丢弃规则。

## 目标：Markdown 与 JSON

block model 是"页面说了什么"（blocks：kind、内联文本/Markdown、源元素）与"怎么写出来"（渲染器）之间的接缝。Markdown 是已实现的渲染器：`doc.toMarkdown()` 加上 meta/frontmatter/filename 尾部。JSON 目标是同一套 blocks 上的第二个渲染器——同样的 select、同样的阶段、同样的规则，只是序列化器不同——目前仅是设计：今天没有 verb、没有文件路径、也没有渲染器。因为规则作用于 blocks，JSON 渲染器可以直接复用同一套规则。

## 模型之外

- daemon 不解析 HTML（ADR-0008）：DOM 只存在于页面里，所以遍历与所有 DOM hook 都在那里运行；daemon 只负责解析、存储和命名文件。
- daemon 不执行脚本，页面里也不嵌入第二套运行时（无 Lua/WASM/Python）、没有 DOM 桥。
- 规则里没有 import、网络或 timer；没有跨提取的持久状态；没有跨规则的闭包共享。
- 没有数字优先级字段：顺序是层再具体度（host 后缀长度，然后 key）。
- 阅读器/书籍导出（PDF、EPUB、Markdown 阅读器文档）是阅读器里的独立转换器，不是这个提取器。
- 纯声明式 op JSON（不含 JS）被拒绝作为唯一词汇（ADR-0014）：`match` 是数据，阶段 hook 是代码；legacy 参数字段仍是声明式的常见情形。

## 维护规则

规则是有名字的记录，带一个作用域和一个 hook。身份是 `rule:<name>`、`site:<host>` 或一条 `tpl:<name>` 行；`match` 说明何时适用；hook 说明默认流水线错过了什么。console 面和 store verbs（`/extract_rule_set`、`/extract_rule_del`，用 `/extract_rule_ls` 读）是人维护规则与 AI 维护规则相同的写入面——没有单独的编写格式，也没有每站一份脚本。

验证走与用户相同的路径：`skiffd md --stdout <url>` 对真实页面运行 `/extract_for` 加页面流水线，所以规则可以在编辑前后核对；导出 verb 与采集路径应用完全相同的计划。需要页面 DOM 顺序的规则写针对承载值的 selector，不针对行号；需要在阶段间传递的值走 `ctx.data`；什么都匹配不到的规则被删除，而不是留作一层。错误按规则和阶段隔离，坏规则不会杀死默认提取。
