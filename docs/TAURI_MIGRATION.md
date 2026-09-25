# Tauri 2.0 迁移说明（阶段一：Tauri 壳 + Node 侧车）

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

## 7. 阶段二建议顺序

1. `store` / `bookmarks` / `categories` / `settings` → Rust（高频、无外部依赖）
2. `snapshot` / `backup` / `io:*` 导入导出 → Rust
3. `validator` / `crawler` / `favicon` → Rust（可上 reqwest + tokio 并发）
4. `geoip` / `whois` → Rust（maxmind 有 Rust crate）
5. 移除 sidecar，删除 Node 运行时依赖

每迁移一批，只需在 `src/utils/tauriApi.js` 里把这些通道从 `bm_ipc` 转发改为直接 `invoke('<rust_command>')`，前端无感。
