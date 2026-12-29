# skiff —— 为高通量信息流冲浪与提纯设计的全键盘纯净浏览器引擎

> English: [README.md](README.md)

skiff 是 mudra 的继任者。mudra 驱动的不是自己的浏览器：它启动 chromium，盯锁文件，经 socket 说 CDP，轮询 `/json` 取标题，并把每个 verb 转经一个 MV3 service worker —— 这一切都是因为渲染器属于别人。skiff 自己拥有渲染器：**CEF 运行在 `skiffd` 二进制内部**，与承载窗口的是同一个进程，于是窗口、键位、错误页、弹窗和网络层都由我们定义，而不是绕开它们工作。

模型本身没有任何变化。页面先是一次 store 写入，然后才是一个窗口；页面活在标签森林里（多轴、无 session），按重要度与紧迫度评分，所以浏览器是在排序流入的信息，而不仅仅把它们显示出来。

## 无缝模式：文档与订阅

传统浏览把 PDF、EPUB 和 RSS 当成外来格式：先下载文件，再用另一个阅读器打开，或者把订阅地址粘进别的应用。skiff 把这种立场称为**无缝模式**：文档与订阅就是普通页面——同一个窗口、同一套键表、同一张存储行、同一棵标签森林和同一个索引。

- **PDF 与 EPUB** 在窗口内的 `skiff://reader/` 打开（PDF 用 pdf.js；EPUB 的章节由 zip 提供，放在禁用脚本的 iframe 中堆叠）。进度、目录、页内查找、提示、链接、书签和 markdown 导出都沿用普通键表；书签是一个索引行，一本书只有一个根行，侧窗视图是它子树里的副本。本地文件与远程 PDF 分块读取（远程 PDF 走 HTTP Range）；阅读设置（字号、行宽、主题、缩放、远程资源）在 `reader { }` 配置组。`read --raw <pdf>` 把表单/脚本 PDF 交给 Chromium 自带的查看器。
- **Markdown** 文件（`file://*.md`，例如导出文件和 agent 简报）走同一个阅读器（`skiff://reader/`）：浏览器提供文本，壳内渲染标题、行内标记与链接、嵌套列表、引用、围栏代码、GFM 表格和分隔线；标题就是目录和章节跳转，阅读位置与书签像 ebook 一样工作，frontmatter 里的 title 成为页面标题，`M` 回到它 `url` 指向的页面。索引的类型筛选把 Markdown 计为 ebook。
- **RSS 与 Atom** 用 omnibar 命令 `feed <url>`（或 `/feed_add`）订阅。一个订阅就是一个 page 行；打开它是两栏的订阅页（左条目标题列表，右内容预览）。条目是订阅内容，不是 page 行——只有在把条目用新 page 打开时才生成子行。daemon 每 30 分钟做一次条件 GET 刷新，`/feed_refresh` 可强制刷新。索引的类型筛选区分 全部 / web / rss / ebook；源页照常有标签、rank、comment、pin 和删除。

设计记录见 `docs/ADR-0012-reading-documents.md` 与 `docs/ADR-0013-feeds.md`。

## 窗口实例：主窗口与侧窗

一个窗口就是一个**窗口实例**：一个 OS 窗口加一条标签带。实例 `0` 是**主窗口**（标题 `skiff — <page>`）；`1..9` 是**侧窗 N**（标题 `skiff N — <page>`）。主窗口关闭而侧窗仍在时，编号最小的侧窗成为主窗口。没有窗口模式，也没有标签内分屏（ADR-0011 取代 ADR-0003 并撤回 ADR-0009）：两三个并排的窗口就是各自独立的实例，由窗口管理器摆放。

跟随链接的落点默认是发起它的窗口；数字前缀指定另一个实例，`Alt+o` 打开新的侧窗：

    s           在当前窗口跟随链接（小写标签）
    1s ... 9s   跟随到侧窗 N（0s 到主窗口）；侧窗 N 不存在时创建
    S           ... 到当前窗口的新标签（大写标签）
    Alt+s       ... 到当前窗口的后台标签（大写标签）
    Alt+digit   把当前页面移到那个窗口实例

`t` 未绑定：经提示到达的 sidecar 总是由它的数字指明，而非盲目派生。

`o` / `O` / `Alt+o` 是 omnibar 对 当前窗口 / 新标签 / 新侧窗 的回答。索引行的标记与 `p` 列表显示实例：方块表示主窗口，四角带数字表示侧窗 N。完整键表和刻意留空的键位见 `docs/ADR-0006-strip-and-rail.md` 与 `docs/KEYS.md`。

## 每件事一个进程

`skiffd` 是一个二进制、两个进程，各是某一件事的唯一所有者：

- `skiffd run` —— daemon。它打开 store，绑定 `$XDG_RUNTIME_DIR/skiffd.sock`，回答 CLI、console 和各窗口说的 verbs。它从不启动渲染器，也不需要屏幕。
- `skiffd browse` —— 浏览器进程。它启动 CEF，拥有 profile，而且**本会话的每个窗口都是它的窗口**：一个 profile 就是一个 cookie jar，所以两个窗口看到同一套登录态。它不打开 store —— 页面是它经 daemon socket 取得的行，和 CLI 完全一样。

console 不是第三个东西。它是众多标签中的一个（`skiff://panel/`），所以关掉它什么也杀不死：store、其他窗口、键位都还在。

**打开窗口是一个 verb，而不是第二次启动。** `skiffd window <url>` 向已经在运行的浏览器进程（`$XDG_RUNTIME_DIR/skiffd-window.sock`，就在 daemon socket 旁边）发 `/window_open`，只有没人应答时才启动一个。带 url 时，若已有窗口就在当前窗口（聚焦的窗口，否则主窗口，否则第一个）新开标签，只有完全没有窗口时才建窗口；`Alt+o` / 数字前缀提示则要求它们自己的侧窗。不带 url 时，它就是离开时的浏览器：这次调用启动进程时恢复上次会话的窗口实例，而进程已经运行时显示索引页，因为满屏都是已经在显示的页面只会是重复。反方向是同一套协议，只是连接保持：窗口注册，daemon 沿这条 lease 推普通 verbs（`/focus_page`、`/tab_open`）。在索引里点击一行标题用的也是这个 verb：已持有的行被聚焦（抬起其窗口），关闭的或未持有的行在 console 所在窗口作为标签打开，绝不新开窗口。

`skiffd check`、`save`、`md`、`collect` 从不创建窗口。CLI verbs `open`、`ui`、`ctx`、`tag` 和 `adblock` 同样是 daemon unix socket 的薄客户端：`open <url>` 请求 `/open`，`ui <view>` 把 `/console_view` 路由给 console 窗口，`ctx [name]` 读 `/forest` 或经 `/ctx_set` 切换，`tag` 编辑森林，`adblock` 编辑 store 里的规则。浏览器进程运行时，`collect`/`md` 和后台缩略图都在该进程内经其控制 socket（`/osr_capture`、`/osr_batch`）在同一 profile 上捕获，所以保存或导出的页面看到的就是窗口已经拥有的会话；否则它们使用与全新 CEF 进程相同的 profile 根目录。为何窗口住在自己的独立进程里、以及为何每窗口一个进程被做出来又被放弃，见 `docs/ADR-0002-one-process.md`；离屏采集那一半见 `docs/ADR-0007-offscreen-collect.md`。

## 文档

- `PLAN.md` —— 账本：已完成什么、还开放什么、每项“完成”意味着什么。
- `docs/ADR-0001-own-the-renderer.md` —— 进程内 CEF，以及它的代价。
- `docs/ADR-0002-one-process.md` —— daemon 拥有 store，一个浏览器进程拥有窗口，窗口是一个 verb。
- `docs/ADR-0003-window-modes.md` —— 被 ADR-0011 取代：swarm / nest，以及提示落点。
- `docs/ADR-0004-surfaces.md` —— 单进程没有消除什么：console 的 CEF IPC、socket 加可选回环 HTTP 共用一张 handler 表、两种 hook 载体（stdio 决策、HTTP 通知、store 承载常驻策略）。
- `docs/ADR-0005-omnibar-keys.md` —— 为何 omnibar 是 `o`，以及第二对名字（`q`/`Q`）的位置。
- `docs/ADR-0006-strip-and-rail.md` —— 窗口作为标签带、标签带作为 rail，以及键表。
- `docs/ADR-0007-offscreen-collect.md` —— 无窗口渲染页面，以及一张缩略图的代价。
- `docs/ADR-0008-markdown-export.md` —— 页面作为 markdown。
- `docs/ADR-0009-tiling-blocked.md` —— 被 ADR-0011 撤回：标签分成多 pane，以及 CEF 不肯给的几何。
- `docs/ADR-0010-saving-a-link.md` —— 在渲染之前先归档链接。
- `docs/ADR-0011-window-instances.md` —— 主窗口与侧窗实例、数字前缀提示、页面移动，以及剩下的一处窗口管理器接缝（raise）。
- `docs/ADR-0012-reading-documents.md` —— 阅读 PDF 与 EPUB：skiff 自己的阅读器视图、`skiff://reader/`、pdf.js 与 zip 提供的 EPUB、阅读位置、阅读器键位。
- `docs/ADR-0013-feeds.md` —— RSS/Atom 订阅作为 page 行：源行与条目行、推导出的 `kind`、条件刷新、抓取周期。
- `docs/ADR-0014-extractor-pipelines.md` —— 提取作为文档模型上的分阶段规则：默认流水线、命中 hook、优先级分层、block model。
- `docs/MIGRATION.md` —— 从 mudra 原样复制了什么、按什么顺序。
- `docs/SCHEMA.md` —— okm/fjall 存储布局（命名空间、索引、状态槽），改编自 mudra 的 schema 契约。
- `docs/KEYS.md` —— 键位表与配置参考：落点、默认键、键序列、omnibar、配置层与分组。
- `docs/EXTENSIONS.md` —— 扩展载体（stdio 决策、HTTP 通知、store 承载常驻策略）、hooks 与广告规则；状态表标出哪些 P4b 部分仍开放。
- `docs/EXTRACTION.zh-CN.md` —— 提取如何工作：默认流水线、分层规则与优先级、阶段与 block model、md/json 目标、规则维护。
- `docs/WINDOWS.md` —— Windows 交接：给 Windows agent 的范围限制、平台接缝（`skiff-ipc`、`os/windows.rs`）与调试清单。

## 构建

开发使用 `nix develop`（dev shell 导出 `CEF_PATH` 和运行时库路径，并带有 `nodejs` + `typescript` + `esbuild`）。运行 `crates/skiff-panel/ui/build.sh` 编译 console 与共享页面部件（Solid + TypeScript；写入 `crates/skiff-panel/dist`），然后 `cargo build -p skiffd --features window`。预编译的 release 包用 `nix/build-prebuilt.sh` 构建（release 二进制 + CEF 发行包发布到本地镜像，改写 `nix/prebuilt.json`），随后 `nix build .#skiff`：该包把 CEF 摆在二进制旁边，并用 `CEF_PATH` 与运行时库包裹 `skiffd`，nix 侧不编译任何东西。

## 状态

Pre-alpha，且已能运行：store、标签森林和 console 复制自 mudra；console 是 Solid + TypeScript 应用，由 `skiff://panel/` 提供；窗口是一条标签带，其 rail 和滚动条是注入的页面脚本；窗口实例是主窗口或侧窗 N，带页面移动、数字前缀提示和按窗口会话恢复；PDF 与 EPUB 在窗口内阅读器打开；RSS/Atom 订阅是一个 page 行、两栏列表/预览页，条目在被打开成 page 前不是存储行；键表是 mudra 的整套，仍在测试覆盖下。

尚未完成：omnibar 落点的后台形态；启动器按实例标题身份做的聚焦查找；以及侧窗流程的真实窗口验证（经 `Desktop` 抬起窗口、按窗口状态推送）—— 协议与单测都过，但 CEF 窗口路径是读出来的，不是手测的。数据是从 mudra 复制来的，不是迁移来的。
