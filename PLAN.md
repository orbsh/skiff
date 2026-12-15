# skiff — implementation plan

设计源：本仓 `docs/`（`ADR-0001-own-the-renderer.md`、`ADR-0002-one-process.md`、`ADR-0003-window-modes.md`、`MIGRATION.md`），mudra 仓 `docs/SCHEMA.md`、`docs/EXTENSIONS.md`、`docs/KEYS.md`、`PLAN.md`（迁移来源的行为记录）。本文件是索引：哪些落了、哪些还开着、每项"算完成"的判据是什么。

## 前置（2026-12-14）

- [x] 立项与命名 — skiff / `skiffd` / `skiff://panel/` / `window.__skiff_invoke` / `skiff:before_navigate` — 见 `docs/ideas` 前身（mudra `docs/ideas/skiff-cef.md`）与 README
- [x] 架构文档 — 三种形态（swarm / 集成 / 混合）、四态 hint、单进程裁决 — `docs/ADR-0001..0003`
- [ ] 名字占位：远端 `orbsh/skiff`、`iffy.me:infra/skiff`（用户手工建仓）

## P1 — 把 mudra 搬过来（能用的直接复制）

判据：`cargo test --workspace` 全绿；用复制过来的 store 打一条新页面，console 能列出来。

- [x] 复制 crate：`mudra-store` → `skiff-store`（`MudraStore` 类型同步改 `SkiffStore`）、`tag-forest` 原样、`mudra-panel` → `skiff-panel`（包名与 `mudra_store::` 引用改完，代码不动）— 2026-12-14，`cargo test -p skiff-store -p tag-forest` 通过
- [x] okm 始终跟随最新（用户裁决 2026-12-14）：workspace 一律 `branch = "main"`，rev 只由 Cargo.lock 钉；升级到 `4ae9a539` 后同一个 store 仍读得出来（141 页、epoch 5461 不变），布局若变了就随那次提交做 `/export` → `/import`，不因为怕转换而停在上游
- [x] 复制数据：`~/.local/share/skiff/{store,md,extensions}`（261M / 24K / 111M）、`~/.config/skiff/{config.kdl,local.kdl,adblock.txt}`；`profiles/` 不搬（chromium 格式）。实测 `skiffd check`：**141 页在开、epoch 5461、ctx inbox**
- [x] `skiffd` 骨架：`check`（读库自查）与 `run`（unix socket，一行 JSON 一答：`status` / `pages`），实测三答正常、未知动词被拒 — 2026-12-14
- [x] 搬 `config.rs` / `os.rs` / `wm.rs` 进 `skiffd`（lib + bin 两层）：配置三层（**编进二进制的默认层** + `~/.config/skiff/{config.kdl,local.kdl}`），路径与锁走 `os::platform()`，niri 适配原样 — 2026-12-14，26 条测试全绿（配置合并/键别名/平台/窗口管理器各半）
- [x] 单实例锁：`flock <data>/skiffd.lock`，先抢锁再绑 socket。实测第二个 `skiffd run` → `another daemon is already running`，退出码 1；第一个的 `status` 正常
- [ ] 复制 `control.rs` 的动词面与召回索引（3250 行里大半是 instance/target 模型，要按 CEF 的窗口模型重接，不是照搬）
- [ ] 砍掉（复制时确认这些没有一起进来）：`spawn.rs`（外部进程与锁）、`cdp/`（tungstenite 客户端、轮询）、`frontend/`（MV3 扩展）、`extensions/adblock/`、`mudra-cli` 的 `targets`/`reopen` 一类进程动词
- [ ] `skiff` CLI：`open`、`ui`、`ctx`、`tag`、`adblock`、`export`/`import` 先接到新 daemon 上（unix socket 或本地 HTTP，二选一，见 ADR-0002）

## P2 — CEF 底座（窗口 / 键 / 错误页，最小可用）

判据：一个无框窗口能开网页；`OnStatusMessage` 静默；`z`/`e`/`d` 在任意页面（含 404）生效；断网走内置错误页且键位仍可用。

- [x] CEF 供给（不编 CEF 本体，Linux 上连 C++ 那一层都不编）— 2026-12-14：官方预编译分发包；实测 `cef-dll-sys` 的 build script 在 Linux 上只解压 minimal 包到 `CEF_PATH/158.0.7/cef_linux_x86_64` 并 `rustc-link-lib=dylib=cef`，没有一次 cmake/ninja/clang 调用（`libcef_dll_wrapper` 只属于 Windows/macOS）。版本必须对齐：crate `cef 158.1.1+158.0.7` = CEF 158.0.7；crates.io 没有 151.x，本机 nixpkgs 的 `cef-binary` 是 151.3.16，故 `NIX_CEF_BINARY=1` 现在用不了。首次构建 5m43s、`~/.local/share/cef` 1.9G
- [x] CEF 能在 `skiffd` 里起来 — 2026-12-14：`execute()` 在 `main` 最顶分流子进程，`boot()` 设 resolve/locales/cache 后进 `run_message_loop`。实测（`skiffd cef`）进程活到被 `timeout 25` 杀掉（exit 124），即消息循环在跑
  - 坑① CEF 133 起的 API 版本握手：libcef 回调客户端提供的 `cef_api_version()` 确认对方按哪个 API 版本编译，答负数就对每一个交出去的对象 FATAL `… called with invalid version -1`（App/Client/Task 一样），并 core dump。Win/macOS 上这个符号来自 `libcef_dll_wrapper`；Linux 不编 wrapper，libcef 的兜底实现返回 -1（dlopen 直调实测 `cef_api_version()=-1`）。修法：从发行包自己的 `include/cef_api_versions.h` 读 `CEF_API_VERSION_LAST`，编成 `crates/skiffd/{build.rs,src/api_version.c}` 的 C 垫片并用 `--export-dynamic` 从可执行文件导出。**不是结构体尺寸问题**：`RcImpl::new` 本来就设 `base.size`，`tests/abi.rs` 证明 Rust 侧等于发行包头文件（app 80 / client 200 / task 48 / base 40）
  - 坑② 本会话 `WAYLAND_DISPLAY` 在 agent shell 里为空，CEF 因此默认 X11 并退出，必须显式传 `WAYLAND_DISPLAY=wayland-1`
- [x] 窗口：走 CEF Views，不需要 winit — 2026-12-14：`window_create_top_level` 与 `browser_view_create` 都存在（名字不是 `cef_window_create_top_level`），CEF 自己造 OS 窗口。`WindowDelegate` 造框、`is_frameless → 1` 去掉边框，`BrowserView` 从 `on_window_created` 装进去；造窗时机是从 `initialize` 之后往 `ThreadId::UI` post 一个 task（UI 线程只在初始化完成后才跑任务）。实测：niri 里出现一个 XWayland 窗口，`data:` URL 渲染出页面（截图确认），进程活到窗口关闭
- [x] 标题同步 — 2026-12-14：`DisplayHandler::on_title_change` → `Window::set_title`（挂在 `display_handler` 上，`on_status_message` 保持默认空实现即静默状态栏）。窗口句柄存在 `static WINDOW: Mutex<Option<Window>>`：标题按 `Browser` 送达而 `set_title` 在 `Window` 上，CEF 没有「哪扇窗属于这个 view」的查询；持有引用要自己加计数（`cef::rc::Rc::add_ref` + `ConvertReturnValue::wrap_result`），`on_window_destroyed` 里清空。实测 niri 显示 `Title: "skiff title test"`
- [x] `OnPreKeyEvent`：`z` 关页、`e`/`d` 滚动、`a` 认键但只打印（地址栏还没有 UI）— 2026-12-14 实测：`d` `d` `e` 令标题里的 `scrollY` 走 0 → 120 → 240 → 120（页内脚本把 `scrollY` 写进 `document.title`，niri 读标题即可观测）；随后 `z` 关窗、进程自行退出。滚动用 `frame.execute_java_script("window.scrollBy(0, ±120)")`，不发合成按键——页面自己的滚动容器才算「用户看到的位置」；只吃 `RAWKEYDOWN`（连 `CHAR` 一起吃会把键吞掉）
- [x] `OnLoadError`：内置错误页 — 2026-12-14：`data:text/html;charset=utf-8,` + 百分号编码，画错误码、失败 URL、`z closes this page`；键挂在窗口上而非页面上，所以错误页里 `z` 照样有效。实测 `file:///nonexistent/missing.html` → 标题变 `ERR_FILE_NOT_FOUND`、正文三行齐全（截图确认）
- [x] 真实站点能开 — 2026-12-14：此前 `https://example.org` 失败不是 CEF 的解析问题，本机 `getent`/`curl` 也解析不了该域名（本地解析器没有它）；而真正挡住所有站点的是一处环境事实：**本机直连 TLS 被重置**（`openssl s_client github.com:443` 无响应、CEF 报 `net_error -101 ERR_CONNECTION_RESET`），出口在 sing-box（127.0.0.1:7890）。chromium 不读 `http_proxy`，所以在 `MainArgs` 里加 `SKIFF_PROXY` → `--proxy-server=`。实测 `SKIFF_PROXY=http://127.0.0.1:7890 skiffd window https://github.com` 渲染出完整 GitHub 首页（截图确认）。代理配置以后要进 `config.kdl`，那时删掉这个环境变量
- [x] `skiff://panel/` scheme handler + `rust-embed` 载入 console wasm（替代面板**静态**服务那一半）— 2026-12-14：`trunk build --release` 出 6.4M wasm 进 `crates/skiff-panel/dist`，`rust-embed` 编进二进制，`skiff-window::panel` 的 factory + resource handler 供给。三个实测出来的坑：① `Read` 必须在「本次给出字节」时返回 1、只在被调用到结尾（0 字节）时返回 0——否则整份 1157 字节都送到了，导航仍然 `ERR_FAILED`；② 自定义 scheme 必须带 `CORS_ENABLED`，否则 module script 的请求根本到不了 factory（文档和 CSS 会到，JS 不会），`FETCH_ENABLED` 只管 fetch；③ trunk 默认给 dist 加 SRI：`no_sri = true`，字节在本二进制里、哈希只会多一次 CORS。已实测 index.html / styles.css / skiff-panel.js / 6.4M wasm 全量送达（CEF 按 64K 分块读完）。**视觉确认待补**：验证时桌面已锁屏，只拿到标题 `mudra console`
- [x] console 的 WS 那一半换成 CEF IPC — 2026-12-14：panel 不再连任何端口，verb 走 `window.__skiff_invoke(id, json)`（渲染进程的 V8 函数）→ `ProcessMessage("skiff")` → `Client::on_process_message_received` → `skiffd::verbs::dispatch`（同一个 store、同一进程）→ `frame.execute_java_script` 回调 `window.__skiff_resolve(id, obj)`，页面的 promise 落定。**前提发现**：CEF 的 `CefMessageRouter`（`window.cefQuery`）住在 `libcef_dll_wrapper` 里，Linux 不编 wrapper，所以这条路根本不存在，只能手搓上面那条。实测：`skiff://panel/` 起来后 console 连续发出 `/forest`、`/config`、`/ctx_pages`，全部到达 dispatch
- [x] console 的读面搬完 — 2026-12-14：`skiffd::verbs::Verbs`（store + 合并后的 config 一起持有）接上 `/config`、`/forest`、`/ctx_pages`，形状与 mudrad 一字不改，所以 panel 侧只换了传输、没动反序列化。实测（socket 与 CEF 两个载体）：`/config` 44 个键（`consoleBg`/`indent`/`thumbnails` 都在）、`/forest` 3 个根（situation/state/topic）+4 个 context+current=inbox、`/ctx_pages` 128 行 + 13 行隐藏；面板上直接看到 `128+13` 计数与页面列表
- [x] 写面（面板自己会发的那些）— 2026-12-14：`/create_tag`、`/tag_rename`、`/tag_delete`、`/tag_move`、`/hook_set`、`/hook_delete`、`/extract_rule_set`、`/extract_rule_del`、`/setting_set`、`/adblock_set`、`/adblock_delete`，形状与拒绝的理由都照 mudrad；缺字段保留库里原值（只改 code 不会顺手把 scope 清掉）、裸域名被拒而不是存成永不匹配的 filter、类型解析不了的 setting 不落库。实测在隔离 store（`SKIFF_HOME`）上 20 个问答全对。**没跟过来的**：写后的 fan-out（epoch 通知、hook 重注入活页面）——skiff 还没有可通知的 runtime，hook 在页面加载时生效；替代是 `remote::call` 在任何非读动词后触发 resync，面板那份 handler 本来就在、只是此前没有生产者
- [x] epoch 退役 — 2026-12-14：它原本是「库的单调计数器 + 每次写都 bump + 推送帧携带它」，给客户端判断"我漏了帧没有"（`on_stale` 走全量重读）。skiff 是单进程，没人推送，写的人也正好是通知的人（写后 resync 重读），于是它只剩两样东西：每次改动多写一行 State、`status` 里一个没人读的数字。现在写的返回值就是它本来要表达的意思：可能不动的返回 `bool`（true=写了），必写的返回 `()`；slot 6 保留（slot id 只追加，旧库里还有），面板侧的 push 残骸（`Delta.epoch`、`on_stale`）一并删掉
- [x] 页面级写面里的 store 那一半 — 2026-12-14：`/set_tags`（整组替换）、`/set_state`、`/set_rank`、`/mark_done`、`/brief_done`、`/delete`、`/close`（只关行）。实测含拒绝：关一扇已关的页 → `page N is not open`；删一个 pinned 页 → `unpin it first`；坏 axis → 说出两个合法值
- [x] 另外五个面的读 — 2026-12-14：`/events`（最新 tail 行 + head）、`/hook_list`、`/adblock_list`、`/extract_rule_ls`、`/setting_ls`（41 键，control/range/help 由 key 决定）。实测真库：head 1304；其余三张表为空（库本来没有）。**未做 UI 点击验证**，只核对了动词与面板反序列化结构
- [x] 浏览器自己写库 — 2026-12-14：窗口经同一条 IPC 通道报告它持有的页（`/page_open` 于 `on_load_start`、`/page_title` 于 `on_title_change`、`/page_close` 于 `on_before_close`），target id 用 CEF 的 `browser.identifier()`（`w<n>`，进程内唯一、生命周期稳定）；instance 行在第一页时创建（一进程一 instance，窗口是它的 target）。两个顺序坑当场修掉：标题报告不带 url（按 target 找行）、空标题不等于空（`on_load_end` 那条会擦掉刚写下的标题，已删）。隔离库实测：row `paper`、opens 1、关窗后 closed，日志里 `page_open`+`page_close` 都在
- [ ] 打开着的 console 不会自动看到新页（没有推送）；下一次读（切面/重启）才有
- [x] **窗口盘点（daemon → 窗口的反向通道）+ `/focus_page`、`/reopen`** — 2026-12-15：点击行现在真的会开/抬页面。窗口是 daemon 的**客户端**，所以方向反过来：窗口启动时在 daemon 的同一个 socket 上 `{"verb":"/window_register","pid":…}` 注册，这条连接被当成租约留着（答案 `{"ok":true,"window":"w1"}`），之后同一连接双向都是一行一个 JSON——窗口用普通动词报告它持有什么（`/window_pages {pages:[{page_id,target_id}], console}`，`/page_open` 拿到 page id 的那一刻发一次），daemon 用**普通请求**当帧推回去（`{"verb":"/focus_page","target_id":"w7"}`、`{"verb":"/window_open","page_id":N,"url":…}`），窗口把帧交给与页面动词同一个 dispatcher。连接断=注册消失（进程死、窗关都走这条），投递失败也当场注销。窗口模式是一个进程同时持 store 与窗口，注册走同一套 `Inventory` 但 sink 换成"CEEF UI 线程 post 一个 task"，所以两种布置下动词看不出差别（`skiff-window::Registry` 是这层缝）。路由是纯函数 `windows::decide`：认领该 page id 的窗口赢（认领带序号，最新者赢——重复认领是没报 close 的陈旧记账）；没人认领则开页面，交给**持 console 的那扇窗**（点击就来自它），无 console 则第一扇；一扇窗都没有就直说（daemon 没有 CEF，造不出 OS 窗）。`/focus_page` 对无人持有的活行报错并点名 `/reopen`；`/reopen` 先认领后开窗，开窗时把 page id 交给窗口，`on_load_start` 的 `/page_open` 带回来，store 的 `upsert_target(prefer=…)` 于是复活**同一行**（`skiff-panel` 那句 PendingRevive 的承诺现在兑现了）。实测：`cargo test -p skiffd --test windows` 5 例真 socket（注册/报告/断开消失、焦点帧、开窗帧、活行=关行、无窗两个动词都拒绝）；`cargo test --workspace` 127 全绿；真窗口 `SKIFF_TRACE=1 skiffd window skiff://panel/` 日志 `window w1 registered` → `reports 0 page(s), console true` → niri 关窗 → `window w1 unregistered`，进程退出。**仍缺**：`/shot`、`/nav`、`/close` 的"让真 target 走"那一半，以及真窗口里 CEF `bring_to_top`/`activate` 那一步只按代码路径核对过、没有用手点过（决定抬哪扇窗的逻辑有测试，抬窗的三个调用没有）
- [x] **store 单写者：daemon 持有，窗口经 socket 访问（修一个真 bug）** — 2026-12-15：每个窗口进程自己 `SkiffStore::open`，fjall 的锁文件于是让第二个进程死在 `FjallError: Locked`；一个丢了窗口的孤儿进程攥着锁，每次 `Mod+grave` 都静默失败，用户看到的是索引变空（背后那个 daemon 已经死了）。做法是结构性的，不是重试：`skiffd run` 是 store 唯一的写者，`skiffd window` 一行开库代码都没有——它只经 `$XDG_RUNTIME_DIR/skiffd.sock` 说话（`crates/skiffd/src/client.rs`：`call` 一次一问一答，`Lease` 一条长连接做注册、上报与收帧），没有 daemon 就 `no daemon is listening on …— the store has one writer and it is the daemon; start it with `skiffd run`` 出声退出 1。启动器（`~/Configuration/nixos/modules/desktop/units/skiff.nix`）先 `skiffd call '{"verb":"status"}'` 探活，不在就 `setsid skiffd run` 起一个、等到能答动词再开窗；`check`/`save`/`collect` 保留离线路径（`save` 有 daemon 走 socket，没有就自己开库）。顺手两件：`skiffd call <json>` 补上 socket 缺的那一半 CLI；daemon 启动多打一行 `store: <path>`（`SKIFF_HOME` 串味的第二个警报）。第二个坑当场撞上：同一个 `root_cache_path` 的第二个 CEF 进程被 chromium 的 ProcessSingleton 挡掉（`Opening in existing browser session.` → `cef_initialize returned 0`）。当时的绕法是每扇窗进程用自己的 `cef-cache/w<pid>`，代价是**不共享 cookie**——用户不接受，于是当天改成终态：**一个浏览器进程托管所有窗口、一个 profile**，开窗口变成 daemon 动词（`/window_open`，socket 在 daemon 的旁边），`skiffd window` 先问后启，ProcessSingleton 与 per-pid 目录一并消失（ADR-0002）。实测：两个窗口进程同时挂在一个 store 上（`/windows` 两条注册，niri 两扇窗 `skiff — winA` / `skiff — winB`），全程没有一行 `Locked`；杀掉 daemon，两扇窗各自打 `the daemon at … closed the connection` 并退出（不崩不挂）；daemon 死后 `skiffd window` 1.6s 内以 exit=1 说出原因；重新起 daemon 后同一个库直接可用、无需手工清理。`cargo test --workspace` 136 全绿，其中 `crates/skiffd/tests/window_link.rs` 4 例钉住「窗口不开库」（无 socket 时失败且不建 store 目录、stub socket 上注册+收帧+断线、两个注册挂一个真 daemon）
- [ ] 面板的 rail 仍显示 mudra 时代的固定动作名（SETTING/EXTRACTOR/…），skiff 里应是标签森林的根，跟写面一起重做
- [ ] 推送面（delta 帧）没有生产者：`remote::Link` 的 `on_delta`/`on_config`/`on_resync` 现在注册了也永远不触发，等 store 写路径有观察者再定帧

## P4 — 采集（OSR）：缩略图与真主色

- [x] OSR 采集器 — 2026-12-14，见 ADR-0007。`skiffd collect <url> --out .png`：同进程内的隐藏 windowless browser，`RenderHandler::on_paint` 拿 BGRA 帧 → 翻成 RGBA → 写 PNG + 直方图算主色。实测 `{"colour":"#2c4c7c","title":"rail one","width":1280,...}`，页面 CSS 背景是 `#2b4f7f`（差一两个色阶，量化造成）
- [x] 共享登录态 — 同进程同 RequestContext，cookie/登录态天然共用；mudra 那套"reflink 拷 profile 再起外部无头 Chrome"整个不需要了（没有 SingletonLock 这回事）
- [ ] **修正了一条外部说法**：Linux 上 OSR 并不能免掉显示服务器——无 `DISPLAY` 时 `ui/aura/env.cc: The platform failed to initialize`。服务器端要在 Xvfb 下跑。`--headless` 也不是 CEF 的模式（CEF 的等价物就是 OSR），这套 CLI 也传不进去（clap 拦）
- [ ] 采集器目前也吃我们注入的页面脚本（hint/omnibar/rail/colour）——对一个不显示页面的采集器是白跑一遍；collector client 应跳过注入
- [x] DOM → Markdown 落地 — 2026-12-14，见 ADR-0008：`markdown.js`（从 mudra 的 `content.js` 整套移植的转换器，页面侧跑）→ `/export_md` → `skiffd/src/export.rs` 写 `<data>/md/<slug>.md`（frontmatter: title/url/author/exported；先写临时文件再 rename）。`m` 键触发，另留 `window.__skiff_export()`。实测一篇文章：标题、二级标题、嵌套列表、有序列表、引用、`rust` 代码块、表格都在；`nav`/`footer`/`hidden` 的文本与 1×1 `data:` 图都按规则丢掉。抽取规则表已接上（2026-12-14）：`/extract_for {url}` 按"默认 → 配置文件 `extract{}`（按 host 后缀由宽到窄）→ 库里 `tpl:`/`site:` 行（site 行压过它指定的模板，空字段不覆盖下层）"给规则，页面拿到后才转换；文件名模式 `{title}/{host}/{date}` 也由规则决定。实测 `tpl:article(content=div.body, h1, filename={date}-{title})` + `site:127.0.0.1(images=drop, links=strip)` → `2026-12-14-Rule-check.md`，正文只有 `div.body` 的内容、链接只剩文字、首行 `# Rule check`
- [ ] DOM → Markdown **不需要 OSR**（结论已写进 ADR-0007；本轮把落点做出来了）：`execute_java_script` / `frame.get_source` 在可见标签里就有；readability + HTML→MD 是本地纯文本处理，AI 摘要走外部 HTTP。下一步：`/collect` 动词（取 HTML → 转 MD → 落库）
- [ ] 缩略图存哪/什么格式：现在 PNG（无 C 编解码器），终态大概率 WebP（mudra 用的那个），要转码器不要渲染器
- [x] **批量导出落地** — 2026-12-14：`skiffd md <url>…` / `--from-store [--limit N]`；一页一个**无窗口**浏览器（`browser_host_create_browser` + 空 `WindowInfo`），按序排队，**导出落到 verbs 的那一刻就关**（不是定时关），加载超 30s / 导出超 10s 记错误并跳过。规则由浏览器侧 `/extract_for` 算好推进页面（`__skiff_rules`），再 `__skiff_export_now()` 一条消息完成——页面侧那版在两条消息之间 await，在队列里就是会挂（实测三页全部无导出）。实测三页：`{"errors":[],"ok":3,"requested":3}`，三个文件内容正确
- [x] **保存链接（外部打开流程）** — 2026-12-14，ADR-0010：`skiffd save <url> [--title] [--no-thumb] [--ctx]` 与动词 `/collect`。先落**行**（`collect_page`：closed 行、无 target、列表末尾），再让**子进程** `skiffd collect` 出图到 `<data>/thumbs/<page id>.webp`，标题从采集结果回填（调用方给的标题优先）。子进程不碰 store，所以父进程持锁时不会抢锁。实测：`{"ok":true,"page_id":1,"title":"Batch two","thumb":"…/1.webp","colour":"#040404"}`，`skiffd check` → `#1 Batch two`；`/collect` 带 title 保留调用方的标题，`no_thumb` 只落行
- [ ] 批量采集 141 页是作业（一页一次整渲染，1280×900 = 4.6MB/帧），不是每次导航的税

## P3 — 窗口模式与 hint 四态

判据：同一条链接能落在四处（原地 / 主窗口标签前 / 主窗口标签背 / 独立窗口前后），console 始终是主窗口，swarm 窗口在 niri 下能分到 workspace 并记住列宽。

- [x] 集成模式：一窗多标签（strip）— 2026-12-14，见 ADR-0006。一个窗口持有 N 个 browser view，切换只是 `set_visible`（每个标签保留自己的 browser、历史、滚动位置）；`Alt+q` 找 console 标签（没有就开一个）、`Alt+k`/`Alt+j` 前后切换、`z` 关当前标签（最后一个标签关掉就关窗）。**卡点当场解决**：CEF 一个窗口只允许一个 *Chrome style* browser view（`browser_view_impl.cc:322` 报 `Cannot add multiple Chrome style BrowserViews`），而 strip 天生是多个 —— 窗口与 view 双双声明 `alloy` runtime style（CEF 158 的 `CEF_RUNTIME_STYLE_ALLOY`，默认是 chrome style）。实测：`Alt+q` 在同一窗口开出 console 标签，窗口标题随之变成 `mudra console`
- [x] hint/omnibar 三去向 — 2026-12-14：`s`/`o` 本页跟随，`S`/`O` 本窗口新标签（页面发 `/tab_open`），`Alt+s`/`Alt+o` swarm 窗口（`/window_open`）。`s` 的 `alt` 分支与 `S` 含义相同，所以 Shift 与 Alt 是两种不同动作而不是同一动作的两种拼写
- [x] rail 的第一版（几何 + 主色 + 点击）— 2026-12-14：**画在页面里**（`rail.js` 注入每个 context，`position:fixed` 贴左缘），因为 CEF Views 没有 paint 钩子。段宽/段高/间隔/圆角来自新加的 `strip` 配置组（`stripWidth`/`stripSegment`/`stripGap`/`stripCorner`，各带 range 与 help）；主色由 `colour.js` 在页面侧启发式算出（`meta[name=theme-color]` → body 背景 → 最大可见块），页面用 `/page_color` 报给浏览器进程。**每段都带一道 1px 亮环**——填充是页面主色，而在当前页上主色就是背景色，没有环的话恰好最该看见的那一段看不见。实测（全屏截图）：同一个窗口 2 个标签 → 左侧居中两段、间隔正确
- [x] rail 改成「一条固定长度的条 + 分段」— 2026-12-14（用户裁决）：不再是一段一个胶囊、也不再缩短；整条固定长度（`stripLength`，默认 120px），内部按标签等分成带，每带用自己页面的主色；带之间一条 1px 分隔线、整条一道亮环（原因同上：当前页的主色就是背景）；悬停显示**名称**而不是缩略图。实测两页 #2b4f7f / #7f4f2b：上蓝下棕、有分隔线与环、长度不变
- [x] console 的竖排导航退役 — 2026-12-14（用户裁决）：`page/tag/hook/adblock/event/extractor/setting` 不再是一列字，而是 console 那个带里再分七个小带（当前的高亮），悬停显示小写名字，点一下切过去。页面自己发布这些带（`__skiff_sections` + `__skiff_set_view`），因为 rail 就注入在同一个页面里，不需要 IPC。实测像素列：七段颜色从 `#7f8fa6` 到 `#b06f8f` 依次可见
- [x] gutter 统一 — 2026-12-14（用户裁决）：指示器和滚动条是"同一条竖带看两次"，宽度（默认 4px）、离窗口边的空隙（默认 0，配置可加呼吸）、两端形状共用一套配置（`strip { width inset length corner }`，在 config.kdl 一处）；差别只有长度——滚动条长度随内容、单色；指示器长度固定、垂直居中、上下展开
- [x] 滚动条 — 2026-12-14，和其他 chrome 一样画在页面里（`scroll.js`）：`position:fixed` 拇指、长度按内容、单色、无轨道，读同一组 `strip { }` 数字（宽 6 / 内缩 4 / 圆角）。平台自带的滚条用 `display:none` 拿掉（只写 `scrollbar-width` 会留一条白色轨道正好压在拇指位置）。实测（OSR 渲染，不经窗口管理器）：裸渲染右侧是白的原生轨道，`--scripts` 渲染右侧是我们的 6px 拇指 + 4px 间隙，两者像素差 0.5%
- [x] `collect --scripts` — 采集器默认不装页面脚本；"不装"这个开关必须走浏览器的 `extra_info` 送到渲染进程（`RenderProcessHandler::on_browser_created`），进程级 static 传不过去——这条就是上面那个"采集器不吃注入"曾经不成立的原因
- [x] 翻页标记（彗星尾巴）— 2026-12-15：`scroll.js` 补上 mudra 的 `markBoundary`（来历见 `docs/mudra/ADR-page-break-marker.md`）：`d`/`e` 半页与 `D`/`E`/`SPC` 整页后画一条一行高的横带，硬边 1px 落在旧屏边界（位置按 `before/after` 量出来，夹在页端就什么都不画），渐变朝新内容来的方向；满色 0.7s + 淡出 0.42s 后移除，`pointer-events:none`、z-index 在页面之上提示/bar 之下。颜色读 `pageBreakColor`（`scroll { markColor }`，默认琥珀 `oklch(0.725 0.143 77.7)`，hex/rgb 手解、其余走 1×1 canvas），透明度 0.85/0.30 固定。实测（`collect --scripts`，1280×900 视口、900 高）：`page 1` 滚到 720（80%），标记 `top 180px` / `height 16px` / `linear-gradient(rgba(215,153,33,.85) …)`（`#d79921`）
- [x] 极简一条线 — 2026-12-14（用户裁决），定稿 2026-12-15：gutter 宽 **4px**、离边 **0**、方端、无边框、无轨道、单色 `rgba(0,0,0,.40)`；指示器与滚动条共用这一套，只有长度不同。**是实心色块，不空心**（空心框要够粗才成立，这里要的是细），活动项靠不透明度区分（1 / 0.5 / 悬停 1）。实测：OSR `--scripts` 回 `W1280 scroll=4@4`；真窗口回 `w=4.00 inset=3.86`（inset 4 时代）与 `w=4.00 inset=4.00`（钉住 1.0 缩放后）
- [ ] 指示条 3px 下的观感（每带 40px 高、一道内描边）**没做视觉确认**——截图会抢用户桌面焦点，留给人眼
- [~] 标签内多分屏（tile）— 2026-12-14，见 ADR-0009（**blocked**）：模型与接口都做了（`Tab` 持有 `panes`、`/tile_open`、`/tile_info` 探针、rail 按 pane 分带并在点击时切焦点），但**几何摆不出来**：CEF 的窗口会在自己的 layout pass 里把 child view 重新填满（`set_bounds` 一律被覆盖：436/873 → 873/873），box layout 给 233/640 而非等分，overlay view 能拿住 436/437 的 bounds 却让里面浏览器报 `innerWidth` 0（view 不在 layout 里，`was_resized()` 也救不回来）。因此 `t` 键**故意不绑**，免得打开的页面看不见。下次三条路：box layout 为何 233/640（浏览器 view 可能有 640 最小宽）、自定义 `CefLayout`（binding 没有 `wrap_layout!`）、或改走 swarm 多窗口让 WM 铺
：同一条 bar 内再分带，不缩小；悬停显示**整个窗口的缩略图** + 光标下那一块的标题——缩略图不是实时抓取（native 窗口没有像素），是采集器的一次渲染，等于悬停首个 tile 花一次采集
- [x] 键位改（2026-12-14 用户裁决，2026-12-15 落地）：页面内裸 `q` 直接回 index（console 那一页）；`Alt+q` 弹出菜单，菜单里是原来 console 中的那几个页面（SETTING / EXTRACTOR / ADBLOCK … 各自的内部页），选中即切过去。取代现在"`Alt+q` 直接开 index"。前置已解决：`editable.js` 上报焦点是否吃光标（含 shadow root、同源 iframe、designMode；checkbox 不算），browser 进程存一个 `AtomicBool`，`take(key, alt, session, editable)` 是唯一决策点。落地形态：裸 `q` 回 index，`Alt+q` 弹 console 各面的菜单（读 `__skiff_sections`、用 `__skiff_set_view` 切）。
- [x] 指示条"每页一个" — 2026-12-14 裁决，2026-12-15 落地：一个页面一个实心块（一个标签里 3 个 tile 就是 3 块），console 也只是一块普通标签；块与块之间留 `gap`（默认等于宽度），整组垂直居中；`length` 变成这组的预算，平分后每块最矮 8px，撞下限则整组变长而不是截断
- [x] 手动打开时界面放大 — 2026-12-15 已量完，结论：**不是 CEF 设错，正文的字号/布局两边相同**。① 比例：niri 的 eDP-1 自身 `scale 1.75`（3072 物理 → 1755 逻辑），窗口报 `devicePixelRatio 1.75`，873 逻辑像素宽的窗口 `innerWidth` 也是 873 → 缩放因子 873/873 = 1.000，窗口没有多乘一次。② 字号：同一探针页在 `collect`（OSR、dpr 1）与 stock chromium（全新 profile，dpr 1 与 `--force-device-scale-factor=1.75` 两种）报出**同一串数**：`body` 16px、`<pre>` 13px、`16px sans/serif/mono` 的 `measureText` 410.03/376.38/518.40，中日文回退也一样（15 字中文 240px），`dpr 1.75` 不改变任何 CSS 像素度量。③ 设置：字号/编码字段不在 `cef::Settings` 而在 `CefBrowserSettings`，且 CEF 自己的 C++ 默认就是**全零**（`CefStructBase::Init` 先 `memset` 再写 `size`），所以传 `default()` 就等于 stock——"显式写回 16/13"反而是发明一个 CEF 没有的默认值。④ 仓库与 `~/.config/skiff/config.kdl` 里没有任何 `--force-device-scale-factor/--high-dpi-support/--disable-lcd-text/--font-render-hinting`，`command_line_args_disabled=0`，唯一的开关是 `SKIFF_PROXY` 翻的 `--proxy-server`；也没有任何 `zoom_level`/`set_zoom_level`，profile 的 `Preferences` 里没有 `partition_per_host_zoom_levels`。所以"看起来大"只剩显示比例这一项（与 `strip {}` 那节同一条道理）；值本身现在可以一条命令打出来：`cargo test -p skiff-window --test settings -- --nocapture`。若还要复核，唯一没量的点是**开窗后**的字号（本次按规矩没开窗），量法同 PLAN 原条目
- [ ] `/rail_activate` 的鼠标点击未实测（只用 `Alt+q`/`Alt+k` 与页面 `/tab_open` 验过切换）
- [ ] 老条目：rail 设计要点（宽度=滚动条宽度，默认 4–5px；段高 1–2rem 可配置；垂直居中；间隔=滚动条宽度 5px；空间不足时（默认中间 2/3）段高自动缩短；悬停出缩略图；两端圆角/直角可配置）—— 画法待定：CEF Views 没有 paint 钩子，最可能是 `skiff://rail` 这种窄 CEF view 叠在左缘，或者自绘窗口
- [ ] 每页主色 + 悬停缩略图：native-window 模式拿不到页面像素（158.0.7 的公共头里没有截图/位图 API）→ 先走页面侧启发式（`meta[name=theme-color]` → body 背景 → 首图 canvas 均值），OSR 是精确路径
- [ ] `Alt+Shift` 的背景态四格（新标签/新窗口但不开在前台）
- [ ] 一个标签内多个 tile（分屏）—— 记录在 ADR-0006，未实现
- [ ] swarm 模式：每页一窗；`wm.rs` 绑 CEF 窗口句柄（`OnAfterCreated` 取 handle）
- [ ] 混合：主窗口可容纳标签，也可把标签"弹"成 swarm 窗口，反之收回来
- [x] hint 的两种基本去向 — 2026-12-14：`s`/`o` 在当前页跟随，`S`/`O`/`Alt+s`/`Alt+o` 新开窗口（页面经 IPC 发 `/window_open`，窗口只能由浏览器进程造）。`a`/`A` 空出来——mudra 里它们是地址行的键，这里还没有地址行。实测：`d` 让页面跳到 link-C；`s` 在 hint-new 页开出了第二个窗口、原窗保留
- [ ] 四态还差两态：`hintTab` / `hintTabBg`（集成模式的标签条与后台标签）随 P3 的标签条一起做；swarm 下"链接只能新开"是模式层策略，不是键的事
- [ ] 后台模式：不抢焦点（`OnAfterCreated` 里不 focus）、标签背景态不进前台

## P4 — 扩展与外部集成（保持现有模式）

判据：一个 CGI 扩展能拦导航（allow/deny/redirect 三态都验）；页面文本能喂给外部脚本；`compose` 的 verbs 与 mudra 一致（`/open`、`/brief`、`/exec_js` 形态）。

- [ ] `OnBeforeBrowse` → induction 子进程的 `skiff:before_navigate`，200ms 预算，失败放行
- [ ] 两载体一词汇：stdio（决策，可答）/ http（通知，答不读），`config.kdl` 一张注册表（ADR-0004）
- [ ] 页面文本出口：`CefFrame::GetSource` / 注入提取 → 管道喂 runner（AI 摘要、brief）
- [ ] 对外面：一张处理表两个监听——`$XDG_RUNTIME_DIR/skiffd.sock`（CLI 与本地程序）与可关的
      `127.0.0.1:<port>` HTTP/JSON（事件流走 WS 升级）；动词 `/open`、`/brief`、`/exec_js` 两边同一实现
      （ADR-0004）
- [ ] store 的 AdRule（ns 10）→ `OnBeforeResourceLoad` 内存匹配并 `RV_CANCEL`
- [ ] `rbw` 填密：按键 → 取当前 host 凭证 → 注入密码框

## P5 — 收尾

- [ ] flake 打包：`libcef.so`、`locales/`、`icudtl.dat` 布局与校验；`WAYLAND_DISPLAY` 自动加 `--ozone-platform=wayland`
- [ ] systemd user 单元 `skiffd`，替代 `mudrad`
- [ ] `docs/SCHEMA.md`、`docs/KEYS.md`、`docs/EXTENSIONS.md` 从 mudra 复制并去掉扩展段落
