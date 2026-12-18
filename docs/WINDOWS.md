# Windows port — scope and handoff notes

## Scope restriction (read first)

**On Windows the agent edits Windows-only files. Everything else is shared with Linux and stays as it is.**

Allowed to create or edit, freely:

- `crates/skiff-ipc/src/windows.rs` — the Windows transport implementation. The contract is `crates/skiff-ipc/src/lib.rs`; do not change that file. Replacing loopback TCP with named pipes is expected to touch only this file.
- `crates/skiffd/src/os/windows.rs` — the Windows `Os` implementation. The trait is in `crates/skiffd/src/os.rs`; do not change it.
- `crates/skiff-window/src/windows.rs` (new, if a platform hook is needed inside the window layer) — the window layer has no Windows-specific file yet; if one is needed, add the file and a `#[cfg(windows)] mod windows;` line in `crates/skiff-window/src/lib.rs`.
- `docs/WINDOWS.md` — this file; append findings, decisions and open questions here.
- Package/build files new to Windows (a `build.ps1`, a `.cargo/config.toml` `[target.windows]` block, etc.).

Allowed only as **additions tagged `#[cfg(windows)]` / `[target.'cfg(windows)'.dependencies]`**, never changing what Linux compiles:

- `Cargo.toml` / crate `Cargo.toml` files — a `windows-sys` (or `windows`) dependency under `[target.'cfg(windows)'.dependencies]` only.
- `crates/skiff-window/src/lib.rs` and `crates/skiff-window/src/app.rs` — only inside `#[cfg(windows)]` blocks (for example, a Windows-only dist lookup, keyboard-quirk or DPI switch).

Forbidden, because a change there breaks or changes the Linux build and is the Linux side's job:

- `crates/skiff-store/**`, `crates/skiff-keys/**`, `crates/tag-forest/**`, `crates/skiffd/src/{verbs,delta,save,export,extract,interchange,config,windows,wm,main,client}.rs`, `crates/skiffd/src/os.rs` and `os/linux.rs`, `crates/skiff-ipc/src/{lib,unix}.rs`, `crates/skiff-window/src/{host,ipc,panel,collect,batch}.rs`, `crates/skiff-panel/ui/**` (TypeScript/Solid console and all injected JS), `crates/skiffd/build.rs` (the Linux shim path).
- `PLAN.md`, `README.md`, `docs/ADR-*.md` — the ledger and decisions are swept on the Linux side. Put prose findings in this file.
- Any portable behaviour change. If a shared file genuinely needs a change, stop and record it under **Portable changes requested** at the bottom of this file instead of making it.

Linux is the reference: `cargo test --workspace` must keep passing on Linux for every commit from either side. When in doubt, run the same test on Linux before claiming a shared change is safe (or do not make it).

## What is already done (Linux side, 2026-12-17)

The platform seams are abstracted; no call site names a Unix socket or `/proc` any more outside cfg'd platform files.

- **Transport** — `crates/skiff-ipc`. `Stream` (connect, read/write timeouts, `try_clone`, `Read`/`Write`), `Listener` (bind, accept), `default_endpoint(name)`, and the framing helpers `write_line`/`read_one` live in `lib.rs`. `unix.rs` is the AF_UNIX implementation (stale socket file removed on bind, `AddrInUse` when a live endpoint answers, default `$XDG_RUNTIME_DIR/<name>`). All callers go through it: `skiffd` main/client, `skiffd` tests `windows.rs`/`window_link.rs`, `skiff-window` host + its test.
- **Windows transport** — `crates/skiff-ipc/src/windows.rs`, written blind: the endpoint path is hashed (FNV-1a) to a loopback TCP port in `20000..30000` on `127.0.0.1`. A connect failure is `ConnectionRefused` (same "nobody is there" as a stale unix socket); a held port is `AddrInUse` (same "already serving"). There is no file to remove. `default_endpoint` is `%LOCALAPPDATA%\skiff\run\<name>` (falls back to `TEMP`/`TMP`).
- **OS seam** — `crates/skiffd/src/os.rs` is now only the `Os` trait + dispatch + `Unsupported`; Linux lives in `os/linux.rs`; `os/windows.rs` exists with the std-expressible parts filled in (`name`, `data_dir` = `SKIFF_HOME` or `%LOCALAPPDATA%\skiff`, `config_dir` = `%APPDATA%\skiff`, `browser`, `session_env_gaps` empty, `shutdown_signal` via `tokio::signal::ctrl_c`, `spawn_detached`/`spawn_detached_session` via `creation_flags`). `terminate`, `pid_alive`, `cmdline`, `lock_path` carry the API each wants in comments and return `Unsupported`/`None`.
- **Build** — `crates/skiffd/build.rs` compiles the `cef_api_version()` C shim and passes `-Wl,--export-dynamic` **only when the target OS is Linux**; on other targets it prints a warning and returns. `seal_store_fds` in `main.rs` is `#[cfg(unix)]` (no-op elsewhere — Windows has no fork/exec descriptor inheritance; verify CEF child handles instead).
- **Already portable, untouched** — every JS/TS file (console + injected chrome), store/keys/tag-forest, the CEF Views window code (dist_dir already looks for `cef_windows_x86_64` and `libcef.dll`), `wm.rs` (niri is cfg linux; on Windows `wm::detect` degrades to no WM backend and CEF's own activate is the raise fallback; sidecar windows are plain windows).

## Build on Windows — prerequisites and expected failures

1. Rust stable (workspace edition 2024), MSVC Build Tools, `cmake` + `ninja` (the `cef` crate builds `libcef_dll_wrapper` on Windows; on Linux it does not and only links the distribution).
2. CEF 158.0.7 distribution: `cef-dll-sys` downloads it into `CEF_PATH/<version>/cef_windows_x86_64` (set `CEF_PATH`, e.g. `%LOCALAPPDATA%\cef`). `skiff-window::dist_dir` and `build.rs::dist_dir` both already accept the `cef_windows_x86_64` layout and `libcef.dll`.
3. Node + TypeScript + esbuild for `crates/skiff-panel/ui/build.sh` (a bash script: run under Git Bash/MSYS, or replicate its three steps — `tsc -p tsconfig.json`, `esbuild page-widgets.ts --bundle --format=iife --outfile=../dist/skiff-widgets.js`, copy `index.html`/`styles.css`/`solid.js`/`about.generated` — without editing the script). Do this before `cargo build -p skiffd --features window`: `panel.rs`/`ipc.rs` embed `crates/skiff-panel/dist` at compile time.
4. `webp` crate vendors C sources through `cc` — MSVC must be on PATH.
5. Build order: `cargo test -p skiff-ipc -p skiff-keys -p skiff-store` → `cargo build -p skiffd` (no window) → build UI → `cargo build -p skiffd --features window`.

## Debugging checklist, in the order things will fail

1. **`skiff-ipc` Windows tests** (`cargo test -p skiff-ipc`): bind/connect/timeouts/try_clone/framing. `try_clone` on `TcpStream` works; `Listener::bind` maps a held port to `AddrInUse`. If Windows Firewall prompts on first listen, decide between allowing it or switching `windows.rs` to a named pipe (`\\.\pipe\skiff-<name>`) — callers are unaffected either way. Port collisions: different `--socket` paths hash to different ports; two paths that collide are possible (1/10000) — note it if you see it.
2. **`lock_path` in `os/windows.rs`** — first real blocker: `skiffd run` takes the singleton lock before anything else and the stub returns an error. Implement `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)` on a read/write `File`; return `Err(what)` when held (that exact sentence is printed by the second daemon) and keep the `File` alive (drop releases the lock). Same call is used for `browser.lock`. Test: two `skiffd run` processes on one `SKIFF_HOME`.
3. **Remaining `Os` hooks**: `terminate` (`OpenProcess(PROCESS_TERMINATE)` + `TerminateProcess`), `pid_alive` (`OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetExitCodeProcess == STILL_ACTIVE`, `None` on access denied), `cmdline` (WMI or PEB read), `spawn_detached` Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (children die with the daemon; `CREATE_NEW_PROCESS_GROUP` is already set). Each has a unit-testable surface: add Windows tests inside `os/windows.rs` (allowed file).
4. **Daemon smoke**: `skiffd run --socket <path>` + `skiffd check` + `skiffd call '{"verb":"status"}'` (the `call` subcommand parses argv; quote JSON for cmd.exe/PowerShell). Check `store: <path>` line, data dir layout, config layers (`config::user_config_path` is derived from `os::config_dir`).
5. **Control plane**: `skiffd window <url>` starts `skiffd browse` when nothing answers on the window endpoint; `host::alive`/`request` use the same transport. Errors say "no browser process is listening on <path>" — that path is a key on Windows, not a file; don't be surprised it does not exist.
6. **CEF boot**: `skiffd browse` / `skiffd window <url>`. Watch for:
   - `cef_api_version()` — since the Linux shim is skipped on Windows the symbol must come from `libcef_dll_wrapper`. If libcef reports `called with invalid version -1`, confirm the wrapper is built and linked (`cef` crate feature defaults) before suspecting the code.
   - `execute_process` at the top of `main` — CEF re-executes `skiffd.exe` for renderer/GPU/utility children (`--type=…`); children must exit there, before any store or socket.
   - Resources (`locales/`, `icudtl.dat`, `*.pak`, `v8_context_snapshot.bin`) must sit beside `libcef.dll` as CEF expects; `Settings` paths come from `dist_dir()`.
   - `--force-device-scale-factor=1` in `on_before_command_line_processing` was a Linux X11 fallback; on Windows check the actual `devicePixelRatio`/window size and adjust only inside `#[cfg(windows)]` if it is wrong.
   - `SKIFF_PROXY` → `--proxy-server=` still applies (chromium ignores `http_proxy` on every OS); `XDG_SESSION_TYPE` is Linux-only and harmless.
7. **Keys**: the Linux `RAWKEYDOWN` Shift quirk (uppercasing ASCII lowercase when `SHIFT_DOWN` is set in `app.rs`) is harmless on Windows if CEF already reports the shifted glyph — verify `Z`, `S`, `O`, `D`, `E`, `G`, `?` with real keystrokes; Alt handling on Windows may raise a menu-bar state instead of reaching `on_pre_key_event` — test `Alt+o/j/k/a` and `Alt+digit` (page move to a window instance).
8. **Windows**: CEF Views windows are frameless (`is_frameless=1`); verify `can_resize`/`can_maximize=1` (floating/tiling quirks differ), window title `skiff — <page>` for main / `skiff N — <page>` for sidecar N (`app::window_title`), focus/raise (`bring_to_top`/`activate`) for `/focus_page` and cross-window moves (`Alt+digit`, `<digit>s`). `wm.rs` has no Windows backend by design — the raise seam falls back to CEF's own activate. There is no niri launcher: `skiffd window` (or a shortcut running it) is the entry point; the single-browser-process rule is enforced by the control endpoint + `browser.lock`, not by niri.
9. **Chrome scripts / console**: everything is injected JS and should run; verify hint/omnibar/rail/statusbar in a real window, clipboard copy (`yy`/`yt` go through `skiffd::os::set_clipboard` → `clip.exe`; the index title right-click menu still uses `execCommand('copy')`), and that the `skiff://panel/` scheme serves `dist/console/*.js` (CORS_ENABLED is required for module scripts — already set).
10. **OSR/collect**: `skiffd collect <file-url> --out out.webp --scripts`; WebP encode is pure Rust; hidden windowless browser path uses the same profile root.
11. **Tests**: `cargo test --workspace` (without `--features window` first, then `cargo test -p skiffd --features window`). Known platform gaps in shared tests: `window_link.rs::the_cli_path_fails_loudly_and_leaves_no_store_behind` pins `XDG_RUNTIME_DIR` — on Windows the default endpoint comes from `LOCALAPPDATA`/`TEMP`, so set those for the child and compute the expected path accordingly (report it as a portable change if you change the test); `skiff-window/tests/host.rs` uses `host::socket_path` on arbitrary paths — works with the hashed-port mapping; `/tmp` and `/bin/true` appear in `os.rs` unit tests only as never-executed placeholder values.

## Packaging / runtime shape (later, not first)

- A Windows distribution bundles `skiffd.exe`, `libcef.dll`, `libcef_dll_wrapper`'s runtime needs, `chrome_elf.dll` (if produced), `locales/`, `icudtl.dat`, `*.pak`, `v8_context_snapshot.bin` and the embedded console (`dist` is compiled into the exe). `CEF_PATH` must point at the `cef_windows_x86_64` directory or the wrapper sets it.
- There is no systemd user unit / niri bind on Windows: provide a shortcut or a small launcher script that runs `skiffd run` (detached, hidden console) if the daemon endpoint does not answer, then `skiffd window`. Keep `skiffd`'s "window is a verb, not a boot" rule.
- Data lives under `%LOCALAPPDATA%\skiff` (`SKIFF_HOME` overrides, tests rely on it); config under `%APPDATA%\skiff`.

## Known open points (verify and update here)

- `skiff-ipc/windows.rs` loopback-TCP mapping and its `default_endpoint` were written on Linux and never compiled on Windows.
- `os/windows.rs` stubs listed above; `lock_path` blocks startup until implemented.
- `cef_api_version()` on Windows must resolve from `libcef_dll_wrapper` without the Linux shim.
- `crates/skiff-window/src/lib.rs`/`app.rs` may need small `#[cfg(windows)]` additions (DPI switch, key normalization, window identity) — allowed only in cfg'd blocks.
- Extension host (`skiffd/src/host.rs`, `induction-host` dependency) is `#[cfg(unix)]`: `induction-host`'s process adapter uses `std::os::unix::process::CommandExt`/`prctl`. Windows needs an upstream Windows-safe process adapter (Job Object for the PDEATHSIG role) or a host stub in `os/windows.rs`; until then `skiffd run` simply starts without guests on Windows.
- Test `window_link.rs` default-endpoint env assumption (see §Tests).

## Portable changes requested (Linux side acts on these)

_(empty — add entries here instead of editing shared files)_
