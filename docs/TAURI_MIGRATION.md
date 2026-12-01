# Tauri 2.0 迁移说明（阶段一：Tauri 壳 + Node 侧车）

> **⚠️ 已废弃（历史文档）**
> 本文描述的是「Tauri + Node 侧车 + TCP 回环桥接」的过渡架构。
> 项目已完成纯 Tauri v2 + SQLite 重构：侧车、TCP 桥接、Electron 构建链路均已删除。
> 当前架构、Schema 与 DAL 规范见 [ARCHITECTURE-MIGRATION.md](./ARCHITECTURE-MIGRATION.md)。

> 目标：把桌面外壳从 Electron 30 换成 Tauri 2.0，**业务代码零改动**。
> 采用分阶段策略，先保证 106 个 IPC 通道与真实数据全线可用，再逐步把高频模块 Rust 化。

## 1. 架构

```
Vue 3 前端（未改动）
   │  window.api.invoke(channel, ...args) / window.api.on(channel, cb)
   ▼
src/utils/tauriApi.js        ← 与 Electron preload 完全同构的适配层
   │  invoke('bm_ipc', {channel, args})     listen('bm:event')
   ▼
Rust（src-tauri）
   │  命令 bm_ipc / bm_host_result / bm_status
   │  TCP 回环（127.0.0.1:随机端口），换行分隔 JSON
   ▼
sidecar/node-host.mjs        ← Node 侧车，承载原 Electron 主进程
   │  sidecar/electron-shim.mjs 提供 Electron API 垫片
   ▼
electron/main/*.js           ← 原封不动的 30 个模块、106 个 safeHandle 处理器
   ▼
真实用户数据 %APPDATA%\bookmark-manager\
```

### 为什么能零改动复用主进程

1. `electron/main/*.js` 只依赖 `electron` 与 Node 内置模块（**无第三方 npm 依赖**）。
2. 100 个通道全部通过 `safeHandle(channel, handler)` 注册，而它内部就是 `ipcMain.handle`。
3. 因此只要把 `ipcMain.handle` 垫片成"收集进 Map"，再用 Node 的 ESM 解析钩子
   （`module.register`）把 `import ... from 'electron'` 指向垫片，整个主进程即可在纯 Node 里跑起来。

## 2. 新增文件

| 文件 | 作用 |
|---|---|
| `src-tauri/Cargo.toml` | Tauri 2 + dialog 插件；含 `indexmap` 依赖收敛 |
| `src-tauri/tauri.conf.json` | v2 配置：窗口、CSP、`beforeDev/BuildCommand`、bundle |
| `src-tauri/capabilities/default.json` | 权限：`core:default`、`dialog:default` |
| `src-tauri/src/lib.rs` | 侧车生命周期管理 + `bm_ipc` / `bm_host_result` / `bm_status` |
| `src-tauri/src/main.rs` | 入口（release 隐藏控制台） |
| `src-tauri/icons/*` | 从 `build/icon.ico` 提取的图标集 |
| `src-tauri/resources/README.md` | 打包资源目录占位 |
| `sidecar/electron-shim.mjs` | Electron API 垫片（app/ipcMain/BrowserWindow/dialog/shell/session/safeStorage…） |
| `sidecar/loader.mjs` | ESM resolve 钩子：`electron` → 垫片 |
| `sidecar/hooks.mjs` | `--import` 用入口（命令行调试） |
| `sidecar/electron-updater-stub.mjs` | `electron-updater` 空实现，自动退回手动更新 |
| `sidecar/node-host.mjs` | 侧车宿主：协议分发、事件回推、宿主反向 RPC |
| `src/utils/tauriApi.js` | 前端 `window.api` 适配层（含文件对话框反向 RPC） |
| `scripts/prepare-tauri.mjs` | 打包前把侧车 + 主进程 + 依赖 + Node 运行时复制到 `src-tauri/resources/backend` |
| `scripts/test-sidecar.mjs` | 无 GUI 环境下验证「宿主↔侧车」链路 |

### 修改的文件

- `src/main.js`：首行引入 `./utils/tauriApi.js`（必须早于 `apiFallback.js`）
- `vite.config.js`：`--mode tauri` 时不加载 Electron 插件；`clearScreen:false`、`strictPort`
- `package.json`：新增 `dev:tauri-fe` / `build:tauri-fe` / `tauri:dev` / `tauri:build` / `tauri:prepare` / `test:sidecar`

## 3. 使用

```bash
npm run tauri:dev      # 开发（Tauri 窗口 + vite 5174 + Node 侧车）
npm run tauri:build    # 打包（会自动先跑 tauri:prepare 准备侧车资源）
npm run test:sidecar   # 不开 GUI，直接验证侧车 + 真实数据

# 验证「打包后的资源副本」能否独立运行（用副本自带的 node.exe）
node scripts/test-sidecar.mjs src-tauri/resources/backend
```

Electron 路径完全保留，仍可用 `npm run dev` / `npm run build`。

### 侧车资源是怎么进包的

`tauri:prepare` 把下面这些东西同步进 `src-tauri/resources/backend/`：

- `sidecar/`（协议宿主 + Electron 垫片）
- `electron/main/`（原主进程，零改动）
- `package.json`（`type: module`）
- `node_modules/`（运行时依赖，**直接从项目根复制依赖树，不走 npm install**：离线、秒级）
- `node.exe`（便携 Node 运行时，首次从当前 Node 复制）

> ⚠️ **`bundle.resources` 会保留原目录结构**（Tauri 官方「Embedding Additional Files」），
> 所以 `resources` 目录进包后的落位是 `$RESOURCE/resources/backend/...`，
> 而不是 `$RESOURCE/backend/...`。
> `lib.rs` 的 `backend_dir()` 因此按 `backend`、`resources/backend` 两个候选
> （各自再叠加 `resource_dir` 与 exe 所在目录）依次探测，兼容不同打包目标的布局差异。

### 构建产物

```
src-tauri/target/release/bookmark-manager.exe                        # 可执行文件
src-tauri/target/release/bundle/nsis/bookmark-manager_<ver>_x64-setup.exe  # NSIS 安装包
```

## 4. 已验证（真实数据）

- 侧车注册 **109 个** IPC 通道（106 + `lock:check` + `updater:openWindow/closeWindow`）
- `bm:list` → **996 条书签**；`cat:list` → **27 个分类**；`snap:list` → **2 个快照**
- `settings:get` → ocean 主题、`previewCacheLimitMB:200`
- `geoip:getDbInfo` → GeoLite2-City.mmdb 存在（65 MB）
- `preview:cacheSize` → 44.51 MB；`browser:detect` → Chrome / Edge 均识别
- 未知通道正确返回「未注册的 IPC 通道」
- 真实应用启动后前端成功调用后端并落盘：`[settings:save] written to …\settings.json`、
  `[http] 使用用户配置代理: http 127.0.0.1:7890`
- **release 可执行文件**实际启动：走打包资源里的 `resources/backend`，用自带的 `node.exe`，
  109 通道就绪，前端照常读写真实数据
- `npm run tauri:build` 全流程通过，产出 NSIS 安装包
  `src-tauri/target/release/bundle/nsis/bookmark-manager_1.4.31_x64-setup.exe`（约 23 MB）

## 5. 踩过的坑

| 现象 | 根因 | 处理 |
|---|---|---|
| `schemars 0.8.22` 报 E0107（IndexMap 缺第三个泛型） | `indexmap 1.9.3` 没有 `default` 特性，`std`/`has_std` 未开 | `Cargo.toml` 里显式 `indexmap = { version = "1", features = ["std"] }`（dependencies 与 build-dependencies 都要加） |
| `unknown field 'label'` | v2 的 `label` 只能写在 `app.windows[]` 里 | 删掉 `app.label` |
| 侧车一启动就「连接已断开」 | Windows 上 `accept()` 出来的 socket **继承监听套接字的非阻塞模式**，`read_line` 立刻返回 `WouldBlock` 被当成 EOF | accept 后 `conn.set_nonblocking(false)`，读取循环里显式处理 `WouldBlock` |
| `启动侧车失败：所有的管道范例都在使用中 (os error 231)` | 该环境 CreatePipe 受限（已用最小 Rust 程序复现，属环境限制） | 传输层改用 **TCP 回环**，`Stdio::null()/inherit()` |
| `ERR_UNSUPPORTED_ESM_URL_SCHEME … Received protocol 'd:'` | Windows 上 `node --import <绝对路径>` 需要 `file://` URL | 去掉 `--import`，改为 `node-host.mjs` 内部自行 `register('./loader.mjs', import.meta.url)` |
| 侧车找不到（`EISDIR: illegal operation on a directory, lstat 'D:'`） | ① `bundle.resources` **保留原目录结构**，实际在 `$RESOURCE/resources/backend/`；② `current_exe()` 返回 `\\?\` 前缀路径，Node 无法解析 | `backend_dir()` 多候选探测 + `simplify()` 去掉 `\\?\` 前缀 |
| `npm.cmd` 在子进程里 `EINVAL` | 环境限制 | `tauri:prepare` **直接从项目根复制依赖树**（maxmind → mmdb-lib + tiny-lru），不走 npm install |
| 构建时清空 `dist` 被环境批量删除保护拦截 | 保护策略限制 | `vite.config.js` 加 `safeEmptyOutDir()` 插件：**尽力而为**清理，失败只告警不阻断构建 |

## 6. 已知限制（阶段二解决）

| 限制 | 说明 |
|---|---|
| Cookie 捕获 / 登录窗口 | `session.cookies` 为只读空实现，需改用 Tauri WebviewWindow |
| 多窗口预览、锁屏窗口 | `BrowserWindow` 垫片为空壳，阶段二用 `WebviewWindow` 实现 |
| 自动更新 | `electron-updater` 不可用，已退回手动下载模式 |
| 凭证 / Cookie 加密 | Electron DPAPI 加密的旧数据无法用垫片密钥解密，首次会走 fallback |
| 打包体积 | 需随包携带 Node 运行时（`tauri:prepare` 自动复制，约 100 MB），Rust 化后可移除 |
| 原生另存对话框 | 走 Tauri dialog 插件（前端 JS API），已实现 |
| **截图（screenshot）不可用** | Tauri 侧车里没有 Electron 的 `BrowserWindow` / CDP，`captureScreenshot` 无法工作。`screenshot.js` 已加止损：检测到宿主可用时立刻返回 `{ok:false, error:'截图功能在当前运行时（Tauri 侧车）不可用'}`，不再空等 2 秒再失败。**根因修复（用 Tauri WebviewWindow 或 CDP 替代）排在第 3 批**。 |
| **`settings:save` 未迁到 Rust** | 设计文档列了 12 个写通道，实际迁 11 个。`settings:save` 额外要调 `clearProxyCache()`，迁它需要新造一个反向通道，收益不抵复杂度。该通道留在侧车，写仍然经双模 `store.js` 落到 Rust，单一写入者契约不受影响。 |
| **默认开关已翻转为 `all`** | T05-c 起默认接管 bookmarks / categories / settings 三域（`models.rs` 默认值 `none` → `all`）。回滚：设 `BM_RUST_DOMAINS=none` 重启即回阶段一行为，`bm_status` 可查当前接管清单。 |
| ~~**侧车复合通道的读-改-写与 Rust 的域事务锁不相交（已实测确认）**~~ → **已根治（批 2 / T06）** | 当年确认：`snap:restore` / `io:import*` 等 Node 复合通道持 `withDomainTx`（Node 锁）末端经 `store.write` 落盘，与 Rust `Store::lock_domain` **两把锁互不相交**，并发互相覆盖（tripwire `qa_e2e::t05b_host_path_fork_is_real` 确定性复现）。**根治方式**：① `cmds.rs` 新增三个复合 RPC `io.importBatch` / `io.importReplace` / `snap.restoreCategories`，把「读 → 改 → 写」整体移入 Rust 域锁；侧车只保留对话框 / GBK 解码 / HTML·CSV 解析 / suggestCategory（纯计算或只读），解析器语义零复刻；② `store.write` RPC 本身进域锁（classify:apply / settings:save 等「整域替换」调用方随之安全）；③ Node 侧五通道双模改造（域接管走 RPC、未接管回退旧路径）。tripwire 已反转为回归用例：`qa_batch2::t06_composite_writers_share_one_domain_lock`（双写者并发零丢失）+ `t06_snap_restore_routes_through_rust_rpc`（真实侧车路径证据）+ `t06_none_mode_snap_restore_still_node_path`（none 回退）。**有意收紧**：导入入口拒绝非 http/https 新条目（计入 skipped），与 `bm:save` 对新增条目的协议校验自洽（旧路径会把 `javascript:` 一并写盘，随后 persistAll 整批失败）。 |

## 6.1 开发链路的已知坑（不是代码 bug，是流程缺口）

| 现象 | 说明 |
|---|---|
| **`tauri dev` 跑的是侧车副本，不是源码 —— 已加 `pretauri:dev` 缓解（当前状态）** | `bridge.rs::backend_dir()` 的候选顺序是 `resource_dir()/backend` → `.../resources/backend` → exe 同级 → **最后**才回退到仓库根的 `sidecar/`。而 `bundle.resources` 在 dev 下也会把 `src-tauri/resources` 拷进 `target/debug/`，所以 dev 启动的是**那份副本**。`beforeBuildCommand` 挂了 `prepare-tauri.mjs`，但 `beforeDevCommand` **没挂** —— 只改 JS 后端源码时，dev 里跑的仍是旧副本，表现为「改了不生效」。<br>**当前采用 ①**：`package.json` 已加 `"pretauri:dev": "node scripts/prepare-tauri.mjs"`。npm 的 pre 钩子保证 `npm run tauri:dev` 前必然同步三份副本。**注意覆盖面**：只对 `npm run tauri:dev` 生效，`npx tauri dev` / `cargo tauri dev` 仍会跑旧副本 —— 走这两条路要手动 `npm run tauri:prepare`。<br>已实测覆盖到：`prepare-tauri.mjs` 第 6 步会镜像 `target/<profile>/resources/backend/`（含 debug **与** release），所以 `tauri dev` 实际加载的那份也在射程内。
| **修法候选与取舍（实际采用 ①）** | ① `package.json` 加 `pretauri:dev`：**只对 `npm run tauri:dev` 生效**，`npx tauri dev` / `cargo tauri dev` 照样跑副本，覆盖面窄 —— **但已足够覆盖团队当前工作流，故采用**。② 把 prepare 塞进 `beforeDevCommand`：Tauri CLI 必然执行，但本质仍是「靠记得同步」。③（**推荐**）改 `backend_dir()`：debug 构建下**优先**回仓库根 `sidecar/` —— dev 永远跑源码，「副本过期」这个状态根本不存在，也不再需要 dev 侧 prepare。已确认 `frontend_root()` 是编译期常量 `env!("CARGO_MANIFEST_DIR")/..`（不依赖 cwd）、`resolve_cwd()` 对仓库内脚本本来就返回 `frontend_root()`（`node_modules` 从仓库解析）。 |
| **采用 ③ 后的残留盲区（必须知道）** | 本项目里 `cfg!(dev)` 与 `cfg!(debug_assertions)` **等价** —— `tauri_build::build()` 会输出 `cargo:rustc-cfg=dev`（tauri-build-2.6.3/src/lib.rs:206-212），而 `cargo test --lib` 也是 dev profile，所以两种写法都无法区分「`tauri dev`」与「`tauri build --debug`」。后果：**`tauri build --debug` 产出的包也会优先用仓库根 `sidecar/`**，等于打包态的后端副本在这一档下永远不被执行验证。<br>· 不是正确性问题：用户机器上没有仓库时 `locate_script()` 返回 `None`，会正确回落 `resources/backend`。<br>· **但是验证盲区**：本地 `tauri build --debug` 悄悄测的是源码树而不是打包产物。要验打包产物必须走 release 构建。 |
| **③ 未被采用（`pretauri:dev` 已加）** | 结论变更：最终采用 ① 加 `pretauri:dev`，**没有**改 `backend_dir()`。因此下面几条关于 ③ 的连带影响均为**未落地的推演**，保留仅作后续若重启 ③ 时的参考，**不描述当前代码状态**： |
| **改 `backend_dir()` 的连带影响** | `resolve_node()` 与 `resolve_cwd()` 都调 `backend_dir()`。③ 落地后 dev 下 `resolve_node()` 在仓库根找不到 `node.exe`，会落到**系统 `node`** —— 这是期望行为（dev 本来就该用系统 Node，不该用副本里的便携 Node）。改完必须确认这三处行为一致。 |
| **③ 落地后 `resolve_script()` 的兜底分支在 debug 下不可达** | `resolve_script()` 末尾有一条兜底：直接用 `frontend_root()/sidecar/node-host.mjs`。③ 落地后 debug 下候选 1 就是 `frontend_root()/sidecar`，**它若落空，兜底查的是同一个文件、必然也落空** → 这条兜底在 debug 下是死代码（release 与「所有候选都不存在」的场景仍靠它兜）。**原因**：`backend_dir()` 用的是 `find(\|p\| locate_script(p).is_some())`，候选 1 落空会自动**滑到下一个候选**而不是返回 `None`，所以 `resolve_script()` 在第一个分支就 return 了，根本到不了兜底。<br>⚠️ 别对着这条兜底写断言/用例 —— 测的是死代码。落地时会在它上方加注释标明。 |

## 7. 阶段二建议顺序

1. `store` / `bookmarks` / `categories` / `settings` → Rust（高频、无外部依赖）
2. `snapshot` / `backup` / `io:*` 导入导出 → Rust
3. `validator` / `crawler` / `favicon` → Rust（可上 reqwest + tokio 并发）
4. `geoip` / `whois` → Rust（maxmind 有 Rust crate）
5. 移除 sidecar，删除 Node 运行时依赖

每迁移一批，只需在 `src/utils/tauriApi.js` 里把这些通道从 `bm_ipc` 转发改为直接 `invoke('<rust_command>')`，前端无感。
