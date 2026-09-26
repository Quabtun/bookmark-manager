# 阶段二增量架构设计：数据层 Rust 化（store / settings / categories / bookmarks）

> 版本：v1.0 ｜ 作者：高见远（架构师） ｜ 状态：待评审
> 前置：阶段一（Tauri 壳 + Node 侧车）已验证可用，**本设计不推翻阶段一**，只在其上做增量。
> 本文所有结论均基于对真实代码与真实数据（`%APPDATA%\bookmark-manager\`，996 条书签 / 27 个分类 / 18 项设置）的逐行核对，不做猜测。

---

## 0. 结论摘要（TL;DR）

| 问题 | 结论 |
|---|---|
| 双写风险怎么解 | **方案 E：Rust 单一写入者 + Node 只读镜像**（下文 §3 论证）。Rust 独占写盘并保持内存缓存 = 磁盘内容；Node 侧 `loadXxx()` **保持 fs 读、一行不改**，因磁盘永远是 Rust 刚写完的最新快照，语义等价、零缓存不一致。 |
| 交接边界在哪 | **`electron/main/store.js` 一个文件**。已核实：全仓 30 个模块里，除 store.js 外**没有任何一处**写 `bookmarks.json` / `categories.json` / `settings.json`（其它 `writeFileSync` 全部落在 previews/favicons/backups/plugin-store/导出目标）。 |
| 需要改多少 Node 代码 | 只改 `saveBookmarks/saveCategories/saveSettings` 三个函数为「双模 async」，并在 36 个调用点加 `await`。**业务语义一行不改**。 |
| 前端改什么 | `src/utils/tauriApi.js` 一行：`invoke('bm_ipc', …)` → `invoke('bm_call', …)`。路由决策下沉到 Rust，前端彻底无感。 |
| 新增 Rust 依赖 | **0 个必需**。仅用已有的 serde / serde_json / tokio(sync) + 标准库 `OnceLock`。可选 1 个 feature：`serde_json/preserve_order`。 |
| 回滚 | 环境变量 `BM_RUST_DOMAINS=none` 重启即回到阶段一行为；Rust 与侧车的交接范围由**同一个环境变量**统一驱动，天然不会各说各话。 |

---

## 1. 现状盘点（核对结果，非推测）

### 1.1 数据文件与真实结构

| 文件 | 形态 | 真实规模 | 键集合（union，实测） |
|---|---|---|---|
| `bookmarks.json` | 顶层数组 | 996 条 / 901 KB | `id, url, title, description, categoryId, manualCategoryId, manualSet, autoCategorySuggested, tags, notes, favicon, previewHash, status, statusCheckedAt, geo, createdAt, addedAt, _isManual, updatedAt, whois, openCount, lastOpenedAt, screenshot, recycled, recycledAt, readStatus, archived, pinned` |
| `categories.json` | 顶层数组 | 27 条 | `id, name, icon, color, order, tags, parentId, manual, origin` |
| `settings.json` | 顶层对象 | 18 个键 | `autoCheckUpdate, autoValidate, backup, currentWorkspace, customAccentColor, dataDir, defaultBrowser, geoip, lockEnabled, lockPassword, organizer, previewCacheLimitMB, proxy, silentDownload, smartFolders, theme, whois, workspaces` |

> ⚠️ **头号兼容性事实**：`settings.json` 里有 **7 个键不在 `DEFAULT_SETTINGS` 中**（`lockEnabled`、`lockPassword`、`organizer`、`workspaces`、`smartFolders`、`currentWorkspace`、`customAccentColor`）；分类里也有 `manual`、`origin` 两个 `DEFAULT_CATEGORIES` 之外的键。
> 因此 Rust 侧**绝对不能**用「强类型 struct 反序列化 → 重新序列化」，否则首次保存就会静默抹掉用户的锁屏密码与布局状态。
> **强制约定：三域一律以 `serde_json::Value` 透传，只做「缺键补默认」，不做「删未知键」。**

### 1.2 写入者清单（已穷举）

```
唯一写入点：electron/main/store.js  （writeFileAtomic / writeJSON）
  ├─ saveBookmarks  ← ipc.js ×24、category-env.js ×1、index.js ×1
  ├─ saveCategories ← ipc.js ×3、category-env.js ×1、index.js ×1
  └─ saveSettings   ← ipc.js ×4、index.js ×1、store.js 内部 saveDataDirPreference
旁路写入（不同文件，不在本批次）：crypto.js(.enc)、crawler.js(preview meta)、
  favicon.js(png)、screenshot.js(png)、backup.js(zip/json)、plugins.js(插件私有 store)、
  ipc.js 导出目标、category-env.js(category-environments.json)
```

**结论**：`store.js` 是本批次唯一需要交接的咽喉点。

### 1.3 会写这三个域的 IPC 通道（未迁移的都在这里）

| 域 | 通道 |
|---|---|
| bookmarks（写） | `bm:save` `bm:add` `bm:update` `bm:delete` `bm:updateBatch` `bm:reorder` `bm:clearAll` `bm:deleteBatch` `bm:recycleBatch` `bm:removeDuplicates`、`classify:apply`、`snap:restore`、`screenshot:capture`、`io:importFromBrowser` `io:importHtml` `io:importCsv` `io:importPocketCsv` `io:importJson`、`env:switch` `env:mirror` `env:delete` `env:ensure` |
| bookmarks（读） | `bm:list`、`io:export*` ×5、`backup:create`、`plugin:*`（经 `plugins.js` 动态 require）、`classify:suggestBatch` |
| categories | `cat:list` `cat:save`、`env:*` ×7、`classify:suggest`（`classifier.js` 内部）、`io:export*`、`backup:create` |
| settings | `settings:get` `settings:save`、`dataDir:get/set/pick/reset`、`lock:check`、`geoip:*`（写 mmdb 路径）、`crawler.js`（读 `previewCacheLimitMB`） |

→ **必须整体搬走才能避免双写的通道有 30+ 个**，一次性搬完 = 一次性做完阶段二，违背「分批、每批可验证、随时可回滚」。这正是要选方案 E 的根本原因。

### 1.4 可用的双向 RPC（阶段一已具备，只是没人用）

- **Rust → Node**：`bm_ipc` 已经在写 `{type:'req', id, channel, args}` 帧并用 oneshot 等回执。**把这段逻辑抽成 `call_sidecar()`，Rust 就能主动调用侧车任意通道**（例如让 Node 去抓 favicon / 截图 / 校验）。
- **Node → Rust**：`__BM_HOST__(method, params)` 发 `{type:'host', id, method, params}`；目前 Rust 一律 `emit('bm:host-request')` 抛给前端。**只要在 `spawn_reader` 里对 `method` 做一次前缀判定，`store.*` 就地应答、不惊动前端**，Node → Rust 的同步能力就有了。
- 两个方向都是**一行分支**的事，不需要新协议。

---

## 2. 双写风险的候选方案评估

| 方案 | 描述 | 评估 |
|---|---|---|
| **A. 按数据域整体迁移 + Node 反向调用 Rust** | 某域归 Rust 后，Node 侧涉及该域的读与写全部改走反向 RPC | ✅ 方向正确，但按 §1.3 需要同时搬走 30+ 通道才能自洽；且反向 RPC 是 **Promise**，会迫使 `loadXxx()` 全变 async，波及 **66 个读调用点 + 36 个写调用点（实测）**。**风险高于收益**。 |
| **B. Rust 只接管只读高频** | Rust 只服务 `bm:list`/`cat:list`/`settings:get`，写仍归 Node | ❌ **否决**。Rust 一旦带内存缓存，Node 写盘后 Rust 缓存立刻过期，必须引入 invalidation 协议；不缓存则拿不到性能收益。而且它对「移除侧车」这一最终目标**零贡献**，是死胡同。 |
| **C. 单一写入者：Rust 独占，Node 纯客户端** | 一步到位 | ❌ **否决（作为第一批）**。这是阶段二的**终态**而非第一步；一步到位 = 一次性重写 30+ 通道，中间任何时刻都不可运行、不可回滚。 |
| **D. 文件锁（跨进程 flock / 互斥量）** | 两边都写，用锁串行 | ❌ **否决**。① Windows 上 Node 与 Rust 的锁语义不一致；② 只解决「写坏」，**不解决「覆盖丢失」**——两边各自 load→改→save 全量覆盖，锁得再好也会丢数据；③ 每次写都加锁，复杂度与收益不成比例。 |
| **E. Rust 单一写入者 + Node 只读镜像（推荐）** | Rust 独占写盘 + 内存缓存；Node 侧**读保持 fs 不变**，写改道到 Rust | ✅ **推荐**。理由见 §3。 |

---

## 3. 方案 E 详解：Rust 单一写入者 + Node 只读镜像

### 3.1 不变式

> **INV-1（单一写入者）**：任一时刻，`bookmarks.json` / `categories.json` / `settings.json` 只能由 Rust 写。Node 侧对这三个文件的唯一写路径 `saveXxx()` 在 Tauri 模式下被改道成 RPC 调用 Rust。
> **INV-2（磁盘即真相）**：Rust 每次写都在返回前完成「同步落盘 + 更新内存缓存」，因此 `磁盘内容 == Rust 缓存`。
> **INV-3（Node 只读镜像）**：Node 侧 `loadXxx()` 直接 fs 读。由 INV-1+INV-2，读到的必然是 Rust 最后一次写入的完整快照 —— **语义与「问 Rust 要」等价**。
> **INV-4（交接范围同源）**：Rust 启动时读 `BM_RUST_DOMAINS` 决定自己接管哪些域，并把**同一个值**通过 `Command::env()` 传给侧车。侧车的双模 store.js 读同一个变量。双方不可能出现「Rust 接管了但 Node 还在写」或反之。

### 3.2 为什么这是风险最低的

1. **Node 侧读路径零改动**：`loadBookmarks()` 仍是同步 fs 读，66 处读调用点一行不动 → 改动面从「102 处」降到「36 处 `await`」。（数字均为实测：`grep` 全量统计 `electron/main/*.js`，排除 `store.js` 自身。）
2. **业务语义零改动**：id 生成、URL 校验、`bm:save` 的 serverFields 合并、`bm:update` 的字段白名单、`env:switch` 的映射逻辑 —— 全部留在 Node，Rust 只是换个地方存。
3. **每批可独立验证**：T01→T05 每一步结束，应用都能跑；任一时刻 `BM_RUST_DOMAINS=none` 立刻回到阶段一。
4. **lost-update 不劣化**：现状就是「读全量 → 改 → 写全量」的竞态，方案 E 完全保持。同时 Rust 额外提供 `store.patch`（单条字段级原子更新）给 favicon / 截图这类后台富化用，**反而比现状更好**。
5. **天然通向终态**：后续每搬一个通道到 Rust，只是把「Node 读 fs + 改 + RPC 写」换成「Rust 内存读 + 改 + 内存写」，磁盘契约不变。到阶段二结束时，`store.js` 的 RPC 分支自然空掉，删掉即可 —— 就是方案 C。

### 3.3 边界与代价（必须知晓）

| 代价 | 说明 / 缓解 |
|---|---|
| Node 侧每次写多一次 TCP 往返（~1 ms 量级） | 仅在已交接的域；`bm:save` 这类批量写本来就要全量落盘，瓶颈在 JSON 序列化与磁盘而非 RPC。 |
| Node 读要走磁盘 | 与现状完全相同，无回归。 |
| `dataDir` 切换必须两边同步 | `dataDir:set/reset` 本批次即切到 Rust 原生命令（只有 4 个通道），Rust 改路径后 Node 侧 store.js 同步 `reloadPaths`（通过 `store.setDataDir` 回传）。 |
| Rust 内存缓存与 Node fs 读之间存在「读已改未写」窗口 | 与现状同类窗口等价，不新增风险。 |

---

## 4. 架构总览

```
                        ┌──────────────────────── Vue3 前端（零改动）──────────────────────┐
                        │  window.api.invoke(ch, ...args)      window.api.on(ch, cb)      │
                        └───────────────┬──────────────────────────────▲──────────────────┘
                                        │ invoke('bm_call',{channel,args})   emit 'bm:event'
                                        ▼                                    │
┌─────────────────────────────────────────────────────────────────────────────────────────┐
│ Rust（src-tauri）                                                                         │
│                                                                                           │
│  lib.rs ─ 命令注册：bm_call / bm_ipc / bm_host_result / bm_status                          │
│     │                                                                                     │
│     ├─▶ cmds.rs  通道分发表（Rust 原生处理器；未命中返回 None → 转发侧车）                  │
│     │        bm:list  bm:add  bm:update  …  cat:list  cat:save  settings:get/save  dataDir:*│
│     │                              │                                                       │
│     │                              ▼                                                       │
│     │                        ┌───────────┐        ┌──────────────┐                        │
│     │                        │  Store    │───────▶│  jsonio.rs   │ 原子写 / 容错读         │
│     │                        │ (内存缓存 │        └──────┬───────┘                        │
│     │                        │  + Mutex) │               │                                │
│     │                        └─────┬─────┘               ▼                                │
│     │                              │            %APPDATA%\bookmark-manager\               │
│     │                              │            bookmarks.json / categories.json /        │
│     │                       paths.rs（dataDir 解析）      settings.json                    │
│     │                                                                                     │
│     └─▶ bridge.rs  ┌── TCP 回环 ──────────────────────────────────────────┐                │
│          call_sidecar(ch,args) ──▶  {type:'req'}                          │                │
│          handle_host_frame()  ◀──  {type:'host',method:'store.*'} 就地应答 │                │
└──────────────────────────────────────────────────┼────────────────────────┼────────────────┘
                                                   ▼                        │
┌──────────────────────────────────── Node 侧车（sidecar/node-host.mjs）────────────────────┐
│  HANDLERS（110 通道，业务语义零改动）                                                       │
│      │                                                                                     │
│      ▼  electron/main/store.js  ★ 唯一咽喉点，改造为双模                                    │
│   loadXxx()  → fs 读（不变）                                                                │
│   saveXxx()  → Tauri 模式: __BM_HOST__('store.write') ──▶ Rust                             │
│              → Electron 模式: writeFileAtomic（不变）                                       │
└───────────────────────────────────────────────────────────────────────────────────────────┘
```

---

## 5. 文件清单

### 5.1 新增（Rust）

| 路径 | 职责 |
|---|---|
| `src-tauri/src/models.rs` | `Kind` 枚举（Bookmarks/Categories/Settings）、`Json = serde_json::Value` 别名、领域错误类型 `BmError`、`DomainFlags`（域开关解析与判定）。**不含任何强类型业务 struct**（见 §1.1）。 |
| `src-tauri/src/paths.rs` | `DataPaths`：默认目录解析（镜像 `electron-shim.mjs` 的 `userData()`）、读 `settings.dataDir` 覆盖、`file(Kind)`、`set_current/reset`、`ensure_dirs()`（DATA_DIR + previews + images + favicons）。 |
| `src-tauri/src/jsonio.rs` | `read_json`（容错 + `.corrupt-<ts>` 备份）与 `write_json`（临时文件 + fsync + rename，失败回退 copy+unlink；`to_string_pretty` 2 空格缩进）——**逐行镜像 `store.js` 的 `readJSON/writeJSON/writeFileAtomic`**。 |
| `src-tauri/src/store.rs` | `Store`：`Mutex<DataPaths>` + `Mutex<HashMap<Kind, Json>>` 缓存 + `DomainFlags`。提供 `get/set/patch/set_data_dir/data_dir/owns`，以及 `normalize()`（复制 store.js 的默认值合并语义）。**锁内不得 `.await`**。 |
| `src-tauri/src/cmds.rs` | ① `dispatch()` 通道分发表（返回 `Option<Result<Json,String>>`，`None` 表示未接管）；② 各原生通道处理器实现；③ 侧车反向 RPC 的 `store.*` 方法实现。 |
| `src-tauri/src/bridge.rs` | 从 `lib.rs` 抽出的 `Bridge`：`call_sidecar()`（Rust→Node）、`spawn_reader()`（含 `host` 帧前缀拦截）、侧车启动、`BM_RUST_DOMAINS` 环境变量透传。 |

### 5.2 修改

| 路径 | 改动 |
|---|---|
| `src-tauri/src/lib.rs` | 拆出 bridge；`Store` 初始化并 `app.manage()`；新增命令 `bm_call`；`bm_status` 扩展返回 `rustDomains`；`.env("BM_RUST_DOMAINS", …)` 透传给侧车。 |
| `src-tauri/Cargo.toml` | 可选：`serde_json` 打开 `preserve_order`（见 §9）。其余不动。 |
| `src/utils/tauriApi.js` | **仅一行**：`invoke('bm_ipc', …)` → `invoke('bm_call', {channel, args})`。 |
| `electron/main/store.js` | 三域 `saveXxx()` 改双模 async：`Tauri 且域已交接 → __BM_HOST__('store.write')`；否则走原 fs。新增 `store.setDataDir` 桥接。导出不变。 |
| `electron/main/ipc.js` | 31 处 `saveXxx(...)` 前加 `await`；无其它改动。 |
| `electron/main/category-env.js` | `ensureDefaultEnvironment/createEnvironment/switchEnvironment/mirrorEnvironment/deleteEnvironment` 改 async 并 `await saveXxx`。 |
| `electron/main/index.js` | 顶部 bootstrap 三行加 `await`（ESM 顶层 await；仅 Electron 路径生效）。 |

### 5.3 新增（工程/验收）

| 路径 | 职责 |
|---|---|
| `scripts/verify-phase2.mjs` | 一致性验收：Rust 写 → Node 读 → 逐字段 diff；996 条往返无损；未知键保留；开关对照。 |
| `docs/PHASE2_DESIGN.md` | 本文档。 |

---

## 6. 数据结构与接口

### 6.1 类图

> 类型缩写：`CacheMap = HashMap<Kind, Json>`、`SharedConn = Arc<Mutex<TcpStream>>`、
> `ResolverMap = Arc<Mutex<HashMap<u64, Resolver>>>`、`Patched = Option<Json>`、`Outcome = Result<Json, String>`。
> 独立文件：`docs/phase2-class-diagram.mermaid`。

```mermaid
classDiagram
    class Kind {
        <<enumeration>>
        Bookmarks
        Categories
        Settings
        +file_name() str
        +from_domain(s) Option~Kind~
    }

    class DomainFlags {
        -HashSet~String~ owned
        +from_env() DomainFlags
        +owns(k) bool
        +list() Vec~String~
        +is_none() bool
    }

    class DataPaths {
        -PathBuf default_dir
        -PathBuf current_dir
        +resolve() Result~DataPaths~
        +current() PathBuf
        +default() PathBuf
        +file(k) PathBuf
        +set_current(p) Result~()~
        +reset()
        +ensure_dirs() Result~()~
    }

    class JsonIo {
        <<module>>
        +read_json(path, fallback) Json
        +write_json(path, data) Result~()~
        -write_file_atomic(path, text) Result~()~
    }

    class Store {
        -Mutex~DataPaths~ paths
        -Mutex~CacheMap~ cache
        -DomainFlags flags
        +new(flags) Result~Store~
        +owns(k) bool
        +get(k) Result~Json~
        +set(k, data) Result~()~
        +patch(k, id, patch) Result~Patched~
        +set_data_dir(p) Result~PathBuf~
        +data_dir() PathBuf
        -normalize(k, raw) Json
    }

    class Bridge {
        +Arc~SharedConn~ conn
        +Arc~ResolverMap~ req
        +Arc~ResolverMap~ host
        +AtomicU64 seq
        +Arc~Store~ store
        +Arc~DomainFlags~ flags
        +AppHandle app
        +call_sidecar(channel, args) Result~Json~
        +reply_host(id, result, error)
        +host_invoke(id, method, params) Option~Json~
    }

    class Cmds {
        <<module>>
        +dispatch(app, bridge, store, channel, args) Option~Outcome~
        +host_store_read(p) Json
        +host_store_write(p) Json
        +host_store_patch(p) Json
        +host_set_data_dir(p) Json
    }

    class BmError {
        <<enumeration>>
        NotOwned
        InvalidArg
        Io
        +to_value() Json
    }

    Store *-- DataPaths : owns
    Store *-- DomainFlags : owns
    Store ..> JsonIo : uses
    Store ..> Kind : keys by
    Store ..> BmError : returns
    Bridge *-- Store : holds Arc
    Bridge *-- DomainFlags : holds Arc
    Cmds ..> Store : reads/writes
    Cmds ..> Bridge : calls sidecar
    Cmds ..> BmError : maps to {error}
```

### 6.2 Tauri 命令签名（对外）

| 命令 | 入参 | 返回 | 说明 |
|---|---|---|---|
| `bm_call` | `channel: String`, `args: Option<Vec<Value>>` | `Result<Value, String>` | **统一入口**。查 `cmds::dispatch`：命中原生处理器则本地执行；未命中则等价于 `bm_ipc` 转发侧车。 |
| `bm_ipc` | 同 `bm_call` | `Result<Value, String>` | 保留：纯转发，用于诊断与兜底回滚。 |
| `bm_host_result` | `id: u64`, `result: Option<Value>`, `error: Option<String>` | `Result<(), String>` | 不变。 |
| `bm_status` | — | `Value` | 扩展为 `{channels, pending, rustDomains, dataDir, defaultDataDir, ownedKinds}`。 |

**前端映射规则（共享约定）**：命令名 = 通道名，`:` → `_`。前端只需一个统一入口 `bm_call`，不需要为每个通道写路由分支。

### 6.3 侧车反向 RPC 方法（Node → Rust，`host` 帧就地应答）

| method | params | 返回 |
|---|---|---|
| `store.read` | `{kind}` | `{owned: bool, data: <Json>}` |
| `store.write` | `{kind, data}` | `{owned: bool, ok: bool}` |
| `store.patch` | `{kind, id, patch}` | `{owned: bool, ok: bool, item: <Json>\|null}` |
| `store.setDataDir` | `{path}` | `{ok: bool, current: string}` |
| `store.getDataDir` | `{}` | `{current: string, default: string}` |

> `owned:false` 时 Node 侧 store.js **回退到 fs 写**（而不是报错）；`owned:true` 但执行失败则抛错，由外层 `safeHandle` 转成 `{error}` —— 与现状一致。

### 6.4 Rust 原生通道处理器（第一批，按任务分两拨）

**T04 只读高频**：`bm:list`、`cat:list`、`settings:get`、`dataDir:get`
**T05 写通道**：`bm:save`、`bm:add`、`bm:update`、`bm:delete`、`bm:updateBatch`、`bm:reorder`、`bm:clearAll`、`bm:deleteBatch`、`bm:recycleBatch`、`bm:removeDuplicates`、`cat:save`、`settings:save`

> **实际落地 11 个**：`settings:save` 刻意不迁（除写盘外还要调 `clearProxyCache()`，迁它需新造反向通道，
> 收益不抵复杂度）。它留在侧车后写仍经双模 `store.js` 落到 Rust，单一写入者契约不受影响。详见 §8 T05 落地记录。

### 6.5 返回值契约（必须与 Node 完全一致）

| 通道 | 返回 | 关键细节 |
|---|---|---|
| `bm:list` | `Array` | 文件不存在 → `[]` |
| `bm:save` | `true` \| `{error}` | 需复制 serverFields 合并：`['favicon','screenshot','previewHash','geo','whois']`，existing 非 null 且 incoming 不同 → 保留 existing |
| `bm:add` | `Bookmark` \| `{error}` | id = `bm-<Date.now()>-<rand5>`；默认值见 ipc.js:137-163；**后台富化**见 §7.3 |
| `bm:update` | `Bookmark` \| `null` \| `{error}` | 字段白名单 **25** 项（ipc.js:113 的 `BM_UPDATE_ALLOWED_FIELDS`）；`_isManual` 触发 `manualCategoryId/manualSet`（注意 `categoryId: null` 也算「显式改动」）；写 `updatedAt`；URL 变化触发重新富化 |
| `bm:delete` | `true` | |
| `bm:updateBatch` | `{count}` \| `{error,count:0}` | 上限 5000 |
| `bm:removeDuplicates` | `{removed, kept}` | 按 `url.trim().toLowerCase()` 去重 |
| `bm:reorder` | `{changed}` | |
| `bm:clearAll` | `{ok:true}` | |
| `bm:deleteBatch` | `true` \| `{error}` | |
| `bm:recycleBatch` | `{count}` \| `{error}` | `recycledAt` = ISO 字符串 |
| `cat:list` | `Array` | 文件不存在/非法 → 9 个 `DEFAULT_CATEGORIES`；否则 `{...c, tags: c.tags \|\| (预设 tags)}` |
| `cat:save` | `true` \| `{error}` | 校验 ≤1000 条、`id`/`name` 合法 |
| `settings:get` | `Object` | `{...DEFAULT, ...file}` + 对 `defaultBrowser/geoip/autoValidate/proxy` 做**两层深合并**；未知键原样保留 |
| `settings:save` | `true` \| `{error}` | 写入前强制 `settings.dataDir = 当前数据目录` |
| `dataDir:get` | `{current, default}` | |

### 6.6 错误处理约定（**与现状对齐，极易踩坑**）

Node 的 `safeHandle` 是 `try/catch → return {error: e.message}`，即**业务/校验失败不抛异常，而是返回带 `error` 字段的对象**，前端用 `if (r && r.error)` 判断。

> **强制约定**：Rust 原生处理器内部任何失败（参数非法、IO 失败、找不到记录）都转成 `Ok(json!({"error": msg}))` 返回；**只有「通道未接管 / 侧车不可用」才允许返回 `Err(String)`**。
> 否则前端 `invoke` 会直接 reject，而现有业务代码没有 catch，会造成静默功能失效。

---

## 7. 调用流程

### 7.1 主流程：前端读（Rust 原生，`bm:list`）

```mermaid
sequenceDiagram
    autonumber
    participant FE as Vue 前端
    participant TA as tauriApi.js
    participant RS as Rust cmds::dispatch
    participant ST as Rust Store
    participant IO as jsonio / 磁盘
    participant SC as Node 侧车

    FE->>TA: window.api.invoke('bm:list')
    TA->>RS: invoke('bm_call', {channel:'bm:list', args:[]})
    RS->>RS: dispatch 查表
    alt 命中 Rust 原生（域已接管）
        RS->>ST: store.get(Bookmarks)
        alt 缓存命中
            ST-->>RS: 缓存 Json（克隆）
        else 缓存未命中
            ST->>IO: read_json(bookmarks.json, [])
            IO-->>ST: Json
            ST->>ST: normalize + 写缓存
            ST-->>RS: Json
        end
        RS-->>TA: Ok(Array)
    else 未命中
        RS->>SC: call_sidecar('bm:list', [])
        SC-->>RS: {ok, result}
        RS-->>TA: 原样返回
    end
    TA-->>FE: Array
```

### 7.2 主流程：前端写（Rust 原生，`bm:add` + 后台富化）

```mermaid
sequenceDiagram
    autonumber
    participant FE as Vue 前端
    participant TA as tauriApi.js
    participant RS as Rust cmds
    participant ST as Rust Store
    participant IO as 磁盘
    participant SC as Node 侧车（favicon/screenshot）

    FE->>TA: invoke('bm:add', {url, title, ...})
    TA->>RS: bm_call('bm:add', [input])
    RS->>RS: isValidHttpUrl(input.url) → 否则 {error}
    RS->>RS: 生成 id `bm-<ms>-<rand>`，填默认值
    RS->>ST: get(Bookmarks) → push → set(Bookmarks)
    ST->>IO: write_json 原子写（tmp+fsync+rename）
    IO-->>ST: ok
    ST->>ST: 更新内存缓存
    RS-->>TA: Ok(Bookmark)
    TA-->>FE: Bookmark

    Note over RS,SC: 后台富化（tauri::async_runtime::spawn，不阻塞返回）
    RS->>SC: call_sidecar('favicon:fetch', [url])
    SC-->>RS: "ffcb2117bb18a9e8.png"
    RS->>ST: patch(Bookmarks, id, {favicon})
    ST->>IO: 原子写
    RS->>FE: emit 'bm:event' {channel:'bm:favicon-updated', payload:{id,favicon}}
    RS->>SC: call_sidecar('screenshot:capture', [url])
    SC-->>RS: {ok:true, file}
    RS->>ST: patch(Bookmarks, id, {screenshot})
    RS->>FE: emit 'bm:event' {channel:'bm:screenshot-updated', payload:{id,screenshot}}
```

> 富化用 `store.patch`（单条字段级、在 Rust 写锁内完成），比现状「load 全量 → 改 → save 全量」更不容易丢更新。

### 7.3 共存流程：Node 未迁移通道写（`io:importHtml` 为例）

```mermaid
sequenceDiagram
    autonumber
    participant FE as Vue 前端
    participant RS as Rust
    participant SC as Node 侧车 / ipc.js
    participant SJS as electron/main/store.js（双模）
    participant IO as 磁盘

    FE->>RS: bm_call('io:importHtml', [])
    RS->>RS: dispatch 未命中（io:* 未迁移）
    RS->>SC: {type:'req', id, channel:'io:importHtml'}
    SC->>SJS: loadBookmarks()
    SJS->>IO: fs.readFileSync（只读镜像，INV-3）
    IO-->>SJS: 996 条
    SC->>SC: 解析 HTML、去重、合并（业务语义零改动）
    SC->>SJS: await saveBookmarks(list)
    alt Tauri 且域已交接
        SJS->>RS: {type:'host', id, method:'store.write', params:{kind:'bookmarks', data}}
        RS->>RS: handle_host_frame 前缀匹配 → 就地应答（不经前端）
        RS->>IO: write_json 原子写
        RS->>RS: 更新内存缓存
        RS-->>SJS: {type:'host-result', id, result:{owned:true, ok:true}}
    else Electron 或未交接
        SJS->>IO: writeFileAtomic（原逻辑）
    end
    SJS-->>SC: resolved
    SC-->>RS: {id, ok:true, result:{imported, parsed, skipped}}
    RS-->>FE: 原样返回
```

### 7.4 启动与交接时序

```mermaid
sequenceDiagram
    autonumber
    participant M as main.rs
    participant L as lib.rs::run
    participant P as paths.rs
    participant S as Store
    participant B as bridge.rs
    participant SC as Node 侧车

    M->>L: run()
    L->>L: 读 BM_RUST_DOMAINS（T05-c 起默认 all，未接管域才转发）
    L->>P: DataPaths::resolve()
    P->>P: APPDATA/bookmark-manager（或 BM_USER_DATA）
    P->>P: 读 default 目录下 settings.json 的 dataDir 覆盖
    P-->>L: DataPaths
    L->>S: Store::new(paths, flags)
    L->>B: start_bridge(app, store, flags)
    B->>SC: Command::new(node).env('BM_PORT',port).env('BM_RUST_DOMAINS', 同一个值)
    Note over B,SC: INV-4：交接范围同源，双方不可能各说各话
    SC->>B: TCP 连回 + {type:'ready', channels:[110]}
    B->>S: 预热三域缓存（owned 域）
    L->>L: app.manage(Bridge{store, flags})
```

---

## 8. 任务列表

> 硬约束：≤5 个任务、按依赖排序、每批结束可运行可回滚。

### T01 — 项目基础设施与数据平面骨架 【P0】

- **目标**：把 `lib.rs` 拆成模块化结构，落地路径解析、原子 IO、域开关，但**不改变任何现有行为**（域开关默认 `none`）。
- **涉及文件**
  - `src-tauri/Cargo.toml`（改：可选打开 `serde_json/preserve_order`）
  - `src-tauri/src/models.rs`（新：`Kind` / `DomainFlags` / `BmError` / `Json`）
  - `src-tauri/src/paths.rs`（新：`DataPaths`，镜像 `electron-shim.mjs` 的 `userData()` 与 `store.js` 的 `dataDir` 恢复逻辑）
  - `src-tauri/src/jsonio.rs`（新：`read_json` / `write_json`，逐行镜像 store.js）
  - `src-tauri/src/lib.rs`（改：`mod` 声明、读 `BM_RUST_DOMAINS`、构造 `Store`、`bm_status` 扩展、env 透传占位）
- **依赖**：无
- **验收**
  - `cargo build` 通过；`npm run tauri:dev` 能起，应用行为与阶段一**逐项一致**（`bm_status.rustDomains == []`）。
  - 单元自测：`DataPaths::resolve()` 在真实机器上解析出 `%APPDATA%\bookmark-manager`；`write_json` 写出的文件 Node 能 `JSON.parse` 且 `JSON.stringify(x,null,2)` 与之逐字节相同（对一份样本数据）。

### T02 — Rust 存储核心与双向 RPC 【P0】

- **目标**：`Store` 落地（缓存 + 锁 + 默认值合并），Bridge 支持 Rust→Node 与 Node→Rust 双向调用。仍未改变任何行为。
- **涉及文件**
  - `src-tauri/src/store.rs`（新）
  - `src-tauri/src/bridge.rs`（新：从 lib.rs 抽出 `Bridge`；新增 `call_sidecar`；`spawn_reader` 增加 `host` 帧前缀拦截与就地应答）
  - `src-tauri/src/cmds.rs`（新：先只放 `dispatch()` 空表 + `store.*` 五个 host 方法）
- **依赖**：T01
- **验收**
  - `npm run test:sidecar` 仍全绿（110 通道）。
  - 用一个临时诊断命令/日志验证：`store.read/ write` 往返一份 996 条书签，`owned` 标志正确；`call_sidecar('bm:list')` 能取到 996 条。
  - `store.write` 落盘后，Node 侧 `readJSON` 读到的内容与写入内容**深度相等**（含未知键、含大整数）。

### T03 — Node 侧交接：单一写入者落地 【P0 · 本批次核心】

- **目标**：把 `saveBookmarks/saveCategories/saveSettings` 改为双模 async；36 个调用点加 `await`。**到此，双写风险被彻底消除**（即便前端通道一个都没切到 Rust）。
- **涉及文件**
  - `electron/main/store.js`（改：三函数双模 async；新增 `setDataDirHost` 桥接；Electron 分支保持逐字不变）
  - `electron/main/ipc.js`（改：31 处 `await`）
  - `electron/main/category-env.js`（改：5 个函数改 async + 2 处 `await`）
  - `electron/main/index.js`（改：顶部 bootstrap 3 处 `await`）
- **依赖**：T02
- **验收**
  - **`npm run dev` / `npm run build`（Electron 路径）功能完全不变** —— 因为 `BM_RUST_DOMAINS` 未设置，双模 store 走 fs 分支。
  - `BM_RUST_DOMAINS=bookmarks,categories,settings npm run tauri:dev`：`bm:add` → 立刻 `%APPDATA%\bookmark-manager\bookmarks.json` 出现新记录，且文件仍由 Rust 原子写产生（`.tmp-*` 不残留）。
  - `io:importHtml` 导入 100 条 → Rust 落盘 → `bm:list` 读到 1096 条，无丢失。
  - `BM_RUST_DOMAINS=none` 重启 → 行为回到阶段一（回滚验证）。

### T04 — 前端路由下沉 + 只读高频通道直连 Rust 【P0】

- **目标**：前端一行改动；`bm:list` / `cat:list` / `settings:get` / `dataDir:get` 由 Rust 直接从内存缓存返回，省掉一次 TCP 往返 + 一次全量 JSON 解析。
- **涉及文件**
  - `src/utils/tauriApi.js`（改：`invoke('bm_call', {channel, args})`，单行）
  - `src-tauri/src/cmds.rs`（改：加入 4 个只读处理器）
  - `src-tauri/src/lib.rs`（改：注册/接线 `dispatch` 到 `bm_call`）
- **依赖**：T02（与 T03 可并行，但联调需 T03 完成）
- **验收**
  - `npx vite build --mode tauri` 通过。
  - 前端列表加载 996 条、分类 27 个、设置项完整（含 `organizer` / `lockPassword` / `workspaces` 等未知键）。
  - `bm_status.rustDomains` 非空；DevTools 里看不到这几条通道的 `req` 帧。

### T05 — 写通道直连 Rust + 一致性验收与开关收敛 【P0】

- **目标**：把 §6.4 的 12 个写通道搬到 Rust；交付自动验收脚本；把默认域开关从 `none` 切成 `all`。
- **现状（重要）**：**通道已搬完 11 个，默认开关已于 T05-c 从 `none` 翻到 `all`。**
  三域（bookmarks / categories / settings）写盘权默认全归 Rust；设 `BM_RUST_DOMAINS=none`
  仍可整体退回侧车写盘，**这条回滚路径由 `cmds::tests::t05c_default_switch_is_all` 断言保活**。
  以及「翻转后仍留在 Node 侧的批量读-改-写（`io:import*` / 快照恢复）会不会与 Rust 原生通道互相覆盖」的清单并定夺。
  因此本节「目标」里的第三项（切 `all`）**当前是未完成项**，不要照着它理解现状。
- **涉及文件**
  - `src-tauri/src/cmds.rs`（改：11 个写处理器 + 后台富化编排）
  - `scripts/verify-phase2.mjs`（T02/T03 的一致性验收，宿主侧是 Node 模拟）
  - `scripts/verify-t05c.mjs`（新：T05-c 真实数据端到端验收，**宿主侧必须是真实 Rust**；已写好待执行）
  - `src/utils/tauriApi.js`（改：如需，补充诊断字段）
  - `docs/PHASE2_DESIGN.md`（改：记录验收结果与已知偏差）
- **依赖**：T03、T04
- **验收**（✅ 已完成 / ⬜ 未完成）
  - ⬜ `node scripts/verify-t05c.mjs` 全绿（**T05-c 翻转前的准出条件**，脚本已就绪，未执行）：
    1. **往返无损**：`bm:list` 996 条 → `bm:save` 全量回写 → 重新 `bm:list`，逐条逐字段深度相等（含 `geo`/`whois` 嵌套对象、含 `13216312592000000` 这类大整数不被写成 `…0.0`）。
    2. **未知键保留**：`settings:get` → `settings:save` → 重读，`lockPassword` / `organizer` / `workspaces` / `smartFolders` 原样存在。
    3. **默认值语义**：删掉 `settings.json` 后 `settings:get` 返回完整 `DEFAULT_SETTINGS`；删掉 `categories.json` 后 `cat:list` 返回 9 个默认分类。
    4. **开关对照**：`none` 与 `all` 两种模式下，同一操作序列产生的最终文件**字节级一致**（不启用 `preserve_order`，故脚本按「JSON 深度相等」比对，并抹平 `id`/`createdAt`/`updatedAt` 这类每次运行必然不同的字段）。
  - ✅ **11 个写通道 + 4 个只读通道与真实侧车逐通道差分一致**（T05-a 8 个 / T05-b 3 个，共 26 个用例；`cargo test` 内用真实侧车 `qa_e2e::start` 比对返回值 + 落盘 + 磁盘==缓存）。
  - ⬜ **默认开关翻转**（`none` → `all`）—— T05-c，未执行。
  - ⬜ **真实数据端到端**（996 书签 / 27 分类 / 设置，在临时副本上跑）—— 脚本已就绪，未执行。
  - ⬜ **回滚验证**：`BM_RUST_DOMAINS=none` 重启后行为回到阶段一 —— 脚本已就绪，未执行。
  - ⬜ **安装包验证**：`npm run tauri:build` 产出 NSIS 安装包；安装包启动后读写真实数据正常。
  - ✅ `npm run dev`（Electron）与 `npm run build` 仍然可用（87 个 `node --test` 用例 + 两个 vite 构建均通过）。

#### T05 落地记录（分 a/b 两拨）

| 拨次 | 通道 | 状态 |
|---|---|---|
| T05-a | `bm:save`、`bm:delete`、`bm:deleteBatch`、`bm:recycleBatch`、`bm:clearAll`、`bm:reorder`、`bm:removeDuplicates`、`cat:save` | ✅ 已由 Rust 接管（8 个纯写，无异步副作用） |
| T05-b | `bm:add`、`bm:update`、`bm:updateBatch` | ✅ 已由 Rust 接管（3 个，写盘后投递 `bm:enrich` 富化） |
| — | `settings:save` | ❌ **刻意不迁**（见下） |

**一处刻意的缩范围：12 → 11。** `settings:save`（ipc.js:1050）除了写盘还要调一行 `clearProxyCache()`。
迁它就得凭空发明一个 `settings:afterSave` 反向通道去清 Node 侧的代理缓存 —— 收益不抵复杂度。
它留在侧车后，写仍然经双模 `store.js` 落到 Rust，**单一写入者契约不受影响**。
同理，T05 **不改默认开关**（仍为 `none`）：开关翻转是独立的发布动作，不在本批范围。

**富化编排**（`bm:add` / `bm:update` / `bm:updateBatch`）：Rust 写盘并**释放域事务锁之后**，
`tauri::async_runtime::spawn` 一个 fire-and-forget 的 `bm:enrich` 交给侧车（要用 Node 的网络能力）。
侧车落盘用字段级 `store.patch`，**不**走「读全量 → 改 → 写全量」—— 后者会与 Rust 的整域回写互相覆盖。

---

## 9. 依赖包清单

| 类别 | 名称 | 版本 | 必要性 |
|---|---|---|---|
| **必需** | — | — | **0 个新增**。全部用已有的 `serde`、`serde_json`、`tokio(sync)`、`tauri`、`tauri-plugin-dialog` 与标准库（默认常量用 `std::sync::OnceLock`，Rust 1.77.2 已稳定；异步编排用 `tauri::async_runtime::spawn`，不额外开 tokio 的 `rt`）。 |
| 可选 | `serde_json` feature `preserve_order` | 1 | **建议尝试**：让 Rust 写出的 JSON **保持键的插入顺序**，与 Node `JSON.stringify` 输出逐字节一致，验收脚本可直接做字节对比，排查问题时 diff 干净。代价是引入 `indexmap 2.x`（与为 schemars 收敛而固定的 `indexmap 1.x` **并存，不冲突**，Cargo 允许不同大版本共存）。若实测出现解析冲突，**直接放弃**，改用「JSON 深度相等」验收，功能不受影响。 |
| 后续批次（本批**不引入**） | `reqwest` / `maxminddb` / `zip` / `sha2` | — | 分别是批 3（validator/crawler/favicon）、批 4（geoip/whois）、批 2（backup 打包）的事。提前引入会拖长编译、增加体积。 |

---

## 10. 共享约定（跨文件强制）

1. **透传优先**：三域数据一律 `serde_json::Value`。**禁止**为 bookmarks/categories/settings 定义强类型 struct 后重新序列化（会抹掉未知键）。只在需要时读字段、写字段。
2. **整数精度**：**禁止**把整数字段建模为 `f64`。`serde_json::Value` 默认区分 `u64/i64/f64`，可无损往返；一旦转成 `f64` 会写出 `13216312592000000.0`。
3. **写盘格式**：`serde_json::to_string_pretty`（2 空格缩进）→ 临时文件 `<file>.tmp-<pid>-<ts>-<rand>` → `fsync` → `rename`；`rename` 失败回退 `copy + unlink`。与 `store.js::writeFileAtomic` 逐行等价。
4. **目录**：`ensure_dirs()` 创建 `DATA_DIR`、`previews`、`previews/images`、`favicons`（与现状一致，写任意文件前调用）。
5. **读容错**：解析失败 → 复制为 `<file>.corrupt-<ts>` → 返回 fallback；空文件/空内容同样返回 fallback。绝不因单文件损坏导致启动失败。
6. **锁策略**：`Store` 用 `std::sync::Mutex`；**临界区内不得出现 `.await`**。`call_sidecar`（异步）必须在取锁之前或释放锁之后调用。`normalize/get/set` 全部为同步函数。
7. **错误语义对齐**：原生处理器内部失败一律返回 `Ok(json!({"error": msg}))`；只有「通道未接管 / 侧车不可用」才 `Err(String)`。（见 §6.6）
8. **通道命名**：Rust 处理器按 `channel` 查表；前端命令名 `bm_call` + `channel`，未来若需要独立命令，命令名 = 通道名 `:` → `_`。
9. **域开关唯一来源**：`BM_RUST_DOMAINS`（取值 `all` / `none` / 逗号列表 `bookmarks,categories,settings`）。Rust 读取后**必须**用同一个值 `Command::env()` 传给侧车。开发期默认 `none`，T05 验收通过后改 `all`。
10. **双模 store.js 铁律**：`saveXxx()` 只在「`__BM_HOST__` 可用 **且** `store.write` 返回 `owned:true`」时走 RPC；`owned:false` 静默回退 fs；RPC 抛错则向上抛（由 `safeHandle` 捕获）。**任何情况下不得两边都写。**
11. **事件推送**：Rust 侧产生的事件一律 `app.emit("bm:event", {"channel": ch, "payload": p})`，与侧车事件帧格式完全相同，`tauriApi.js` 无需区分来源。
12. **Electron 路径**：`electron/main/*.js` 的任何改动，在 `BM_RUST_DOMAINS` 未设置时必须**行为逐字不变**。所有新增分支都写在 `if (hostRpcAvailable && domainOwned)` 里。

---

## 11. 任务依赖图

```mermaid
graph LR
    T01["T01 基础设施与数据平面骨架<br/>Cargo.toml / lib.rs / models.rs<br/>paths.rs / jsonio.rs"]
    T02["T02 Rust 存储核心与双向 RPC<br/>store.rs / bridge.rs / cmds.rs(骨架)"]
    T03["T03 Node 侧交接·单一写入者<br/>store.js / ipc.js<br/>category-env.js / index.js"]
    T04["T04 前端路由下沉 + 只读直连<br/>tauriApi.js / cmds.rs / lib.rs"]
    T05["T05 写通道直连 + 验收与开关收敛<br/>cmds.rs / verify-phase2.mjs / docs"]

    T01 --> T02
    T02 --> T03
    T02 --> T04
    T03 --> T05
    T04 --> T05

    style T01 fill:#e8f0ff,stroke:#3563ff
    style T02 fill:#e8f0ff,stroke:#3563ff
    style T03 fill:#fff4e5,stroke:#f59e0b
    style T04 fill:#e8fff0,stroke:#10b981
    style T05 fill:#ffe8ec,stroke:#f43f5e
```

> T03 是本批次的**风险清零点**：做完 T03，即便一个前端通道都没切到 Rust，双写风险也已经消失，可以随时停手发布。
> T04 与 T03 可并行开发，联调需等 T03。

---

## 12. 后续批次接口预留

| 批次 | 范围 | 预留接口 / 说明 |
|---|---|---|
| 批 2 | `snapshot` / `backup` / `io:*` | `Store` 增加 `Kind::Snapshots`；`snapshots.json` 交接方式与本批完全一致（写走 `store.write`）。`backup` 需要 `zip` crate（打包时才引入）。`io:import*` 需要 HTML/CSV 解析，建议保留在 Node 直到最后一批（或引入 `scraper`，需评估体积）。 |
| 批 3 | `validator` / `crawler` / `favicon` | 新增 `reqwest` + tokio 并发。**关键预留**：本批已让 Rust 能用 `call_sidecar()` 调 Node，反向也一样——届时只需把 `cmds.rs` 里对 `favicon:fetch` / `screenshot:capture` 的 `call_sidecar` 换成本地实现，**前端与其它模块零感知**。 |
| 批 4 | `geoip` / `whois` | `maxminddb` crate。注意 `geoip:*` 会写 `settings.json` 的 `geoip.*MmdbPath` —— 本批交接后它自动走 Rust，无需额外处理。 |
| 批 5 | 移除 sidecar 与 Node 运行时 | 此时 `store.js` 的 RPC 分支自然空掉；删掉 `sidecar/`、`scripts/prepare-tauri.mjs` 的 node 复制、`tauri.conf.json` 的 `resources`。体积从 ~84 MB 降到 ~10 MB 量级。前置条件：`env:*`、`plugin:*`、`updater:*`、`cred:*`、`cookie:*` 全部有 Rust 或 WebviewWindow 实现。 |

**贯穿所有批次的接口不变式**：`bm_call(channel, args)` 的契约恒定 —— 前端永远只调这一个命令，Rust 内部查表决定「本地执行 / 转发侧车」。因此**后续每一批都只改 Rust 分发表，前端一行都不用动**。

---

## 13. 待明确事项（需主理人 / 用户拍板）

| # | 问题 | 影响 | 我的建议 |
|---|---|---|---|
| 1 | **`settings.json` 键顺序**是否允许变化？ | 决定要不要开 `serde_json/preserve_order`。不开 → 文件 diff 很大但功能正常；开 → 多一个 `indexmap 2.x` 传递依赖。 | 先开着试；有冲突就放弃，改用「JSON 深度相等」验收。 |
| 2 | **`bm:add` / `bm:update` 的后台 favicon+截图富化**归谁编排？ | 归 Rust（本设计默认）：Rust 拿 `call_sidecar` 调 Node 抓图，再 `store.patch` 落盘并发事件 —— 更少的丢更新。归 Node：改动更小但仍是「读全量→写全量」。 | **归 Rust**（T05）。若时间紧，可降级为「保留 Node 编排」，此时 Node 的富化写入自动经双模 store.js 落到 Rust，仍然安全。 |
| 3 | **`category-environments.json`（`env:*` ×7）是否本批次一并接管？** | `env:switch` 会整批替换 categories + bookmarks。它写的是**另一个文件**，但会触发对已交接域的写。 | **不接管 env 文件**，但 `env:*` 对 categories/bookmarks 的写经双模 store.js 自动改道到 Rust —— 已安全。env 文件留到批 2。 |
| 4 | **`snapshots.json` 是否本批次接管？** | `snap:restore` 会整批写 bookmarks。 | 同 #3：不接管快照文件本身，写自动改道。留到批 2。 |
| 5 | **`dataDir` 自定义目录**是否必须继续支持？ | 影响 `paths.rs` 复杂度。真实数据里 `settings.dataDir = "C:\Users\...\Roaming\bookmark-manager"`，用户确实在用这个功能。 | **必须支持**，且 `dataDir:set/reset` 在 T04 就切到 Rust 原生，避免 Node 侧路径失效。 |
| 6 | **T05 之后默认开关是否切成 `all`？** | 决定发布形态。 | 切成 `all`，但保留 `BM_RUST_DOMAINS=none` 作为现场应急回滚手段，并在 `docs/TAURI_MIGRATION.md` 显著位置记录。 |
| 7 | **验收脚本是否纳入 CI？** | `scripts/verify-phase2.mjs` 需要真实数据目录。 | 建议做成「可指向临时目录」的模式（复制一份样本数据到 temp 再验），这样才能进 CI。需要确认能否提供一份脱敏样本数据。 |

---

## 附：关键代码位置速查

| 关注点 | 位置 |
|---|---|
| 数据读写咽喉点 | `electron/main/store.js:73-113`（`writeFileAtomic`/`readJSON`/`writeJSON`）、`:165-209`（三域 load/save） |
| 默认值定义 | `electron/main/store.js:118-162`（`DEFAULT_SETTINGS` / `DEFAULT_CATEGORIES`） |
| `dataDir` 恢复逻辑 | `electron/main/store.js:26-41` |
| 写调用点 | `electron/main/ipc.js`（31 处）、`category-env.js:118,142`、`index.js:14-16` |
| 前端唯一路由点 | `src/utils/tauriApi.js:85` |
| 侧车反向 RPC | `sidecar/electron-shim.mjs:32-37`（`hostCall`）、`sidecar/node-host.mjs:73-79`（`__BM_HOST__`） |
| Rust 转发侧车 | `src-tauri/src/lib.rs:339-367`（`bm_ipc`）、`:305-307`（`host` 帧 emit） |
| 侧车启动 / env | `src-tauri/src/lib.rs:153-256` |
