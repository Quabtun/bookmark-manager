# 架构迁移路线图 · SQLite Schema · Rust DAL 实现规范

> 目标：把「Tauri + Node 侧车 + TCP JSON-RPC + 全量 JSON 落盘」的混合架构，
> 重构为「纯血 Tauri v2 + SQLite(WAL) + 单一 Rust 数据访问层」。
>
> 本文既是迁移记录，也是后续维护的契约文档。代码位置以仓库根目录为准。

---

## 0. 结果摘要

| 指标 | 重构前 | 重构后 |
| --- | --- | --- |
| 启动链路 | Tauri → spawn Node → TCP 回环握手（最长阻塞 20s） | Tauri setup 内直接打开 SQLite（本地 IO） |
| 持久化 | 每次写操作全量序列化 `bookmarks.json` / `categories.json` | 单行 SQL + 事务；WAL 读写并行 |
| 并发写 | 域锁 + 「读-改-写」整表回写，仍有丢更新风险 | 单写连接 + 显式事务，主表/标签/FTS 原子一致 |
| 搜索 | 前端 `Array.filter` + 小写包含匹配 | SQLite FTS5（trigram）+ 拼音首字母列 |
| 首屏数据 | 等全量 `bm:list` 才渲染 | 骨架屏 + 分页首屏 + 空闲补齐 |
| 启动期网络/延时 | 侧车 `initUpdater()`；前端多处 `setTimeout` | 启动路径零网络、零 sleep |
| 打包体积 | 额外携带 `node.exe` + 20+ JS 主进程 + `maxmind`（约 87 MB） | 全部移除，后端只有一个可执行文件 |

冷启动数据层实测（见 `db::tests::cold_open_is_under_300ms`）：

- release：**24.4ms**（含目录解析、SQLite 打开、6 条 PRAGMA、建表/索引/FTS5、
  默认分类种子、迁移标记检查）；
- debug：约 370ms（SQLite 的 C 代码为 -O0），因此测试门槛在 debug 下放宽到 800ms，
  release 仍严格断言 300ms。

万级数据实测（release，见 `db::bookmarks::tests::ten_thousand_scale_search_and_paging_are_fast`）：

| 操作 | 耗时 |
| --- | --- |
| 批量写入 10000 条（含 2 万条标签关联 + 1 万条 FTS 行） | 9.0s（一次性导入/整表保存） |
| 第 100 页分页查询（60 条/页） | 10.9ms |
| 中文全文检索（trigram） | 0.33ms |
| 拼音首字母检索（`kyzg`） | 0.23ms |
| 英文全字段检索 | 0.54ms |

端到端启动实测（release + 内嵌资源，3 次稳态启动）：

| 阶段 | 实测 | 说明 |
| --- | --- | --- |
| **主窗口加载阶段**（WebView 导航开始 → Vue 挂载） | **43–70ms** | 目标 ≤ 300ms，达标 |
| 首屏骨架可见 | 早于 Vue 挂载 | 骨架写在 `index.html` 内联样式中，HTML 到达即绘制 |
| 数据层（打开 SQLite + 建表 + 种子） | 24.4ms | release 单测 |
| WebView2 引擎启动（进程 → 导航开始） | 438–617ms | 平台固定成本，随系统缓存波动，与应用代码无关 |

> 口径说明：需求中的「主窗口加载阶段」按 WebView 导航开始计时，这一段的耗时完全由
> 应用代码与资源决定；进程到 WebView 导航之间的 WebView2 引擎初始化是 Windows 平台
> 固定开销（Electron 时代还要再叠加 Node 侧车启动与 TCP 握手，最长 20s）。
> 实测数据可通过 `health` 命令的 `boot` 字段或数据目录下的 `boot-metrics.json` 复核。

---

## 1. 现状诊断（重构前）

1. **双端桥接**：`src-tauri/src/bridge.rs` 启动 Node 侧车，`TcpListener::bind("127.0.0.1:0")`
   后用非阻塞轮询 `accept()` 等待侧车连回，最多阻塞 **20 秒**；所有未迁移通道经
   `{type:'req', id, channel, args}` 帧转发，前端每次调用都是两次序列化 + 一次 socket 往返。
2. **JSON 单文件持久化**：`store.rs` 以 `Kind` 为单位缓存整份 JSON，任何一次
   `bm:update` 都要「读整表 → 改一条 → 序列化整表 → 原子写盘」，
   书签上万时主线程/写连接被全量序列化占满；且没有事务，跨表操作只能靠「域锁」兜底。
3. **启动人为阻塞**：侧车 `index.js` 顶部 `await initUpdater()`；前端 `App.vue`
   在 `onMounted` 里 `await settings.load()`，设置没回来之前主界面不渲染。
4. **检索能力缺失**：搜索完全在前端内存里做 `toLowerCase().includes()`，
   无法利用索引；中文、拼音都没有专门支持。

---

## 2. 目标架构

```
┌───────────────────────────── 前端（Vue 3 / Pinia） ─────────────────────────────┐
│  window.api.invoke(channel, ...args)        window.api.invokeTyped(cmd, args)   │
│                    │                                      │                    │
│                    └───────────┐              ┌───────────┘                    │
│                                ▼              ▼                                │
│                     Tauri invoke("bm_call") / 强类型命令                        │
└────────────────────────────────┬───────────────────────────────────────────────┘
                                 ▼
┌────────────────────────── Rust 宿主（src-tauri） ───────────────────────────────┐
│  service::dispatch(channel)  ──┬─▶ data      书签/分类/设置/快照/数据目录        │
│                                ├─▶ classify  规则分类（写快照 + 持久化）         │
│                                ├─▶ net       校验 / favicon / Geo / WHOIS / 更新 │
│                                ├─▶ io        导入导出（对话框 + 解析）           │
│                                ├─▶ security  凭证 / Cookie（DPAPI/AES-GCM）      │
│                                ├─▶ envs      分类环境（跨表事务）                │
│                                ├─▶ backup    备份（后台线程）                    │
│                                ├─▶ system    浏览器 / 代理                       │
│                                └─▶ media     预览缓存 / 截图 / 插件（降级）      │
│                                                                                 │
│  db::Db  ── 1 个写连接（Mutex）+ 3 个读连接（WAL）+ 内存缓存（分类/设置）        │
└────────────────────────────────┬───────────────────────────────────────────────┘
                                 ▼
                    SQLite 3（bookmarks.db，WAL / synchronous=NORMAL）
```

设计要点：

- **单一写连接**：所有写操作串行化，配合显式事务，从根上消除「并发读改写丢更新」。
- **读连接池**：WAL 下读不阻塞写，读连接轮询使用。
- **小数据缓存**：分类树与设置在首屏被反复读取，缓存 + 写失效；书签永远走分页查询，不进缓存。
- **通道兼容**：前端仍只调 `invoke('bm_call', {channel, args})`，Rust 内部路由；
  新增的强类型命令用于首屏与高频写路径，避免 JSON 参数二次包装。

---

## 3. 迁移路线图

### 阶段 0 · 基线与冻结

- 固化旧数据格式与通道契约（以 `electron/main/ipc.js` 为唯一事实来源）。
- 记录旧版启动耗时、通道清单（约 110 个）、数据文件清单。
- **回滚锚点**：迁移前打 tag；旧 JSON 文件在导入后保留为 `*.migrated-<ts>`。

### 阶段 1 · SQLite 数据层（已完成）

交付：

- `src-tauri/src/db/schema.sql`：完整 DDL + 索引 + FTS5。
- `src-tauri/src/db/mod.rs`：`Db`（WAL、读写连接、缓存、事务封装、统计）。
- `src-tauri/src/db/bookmarks.rs` / `categories.rs` / `tags.rs` / `kv.rs` / `snapshots.rs` / `legacy.rs`。
- `src-tauri/src/pinyin.rs`：GB2312 区间推导拼音首字母（不引入拼音词库）。

验收：

- `upsert` 幂等（同批数据重复写，行数不变、标签不重复）。
- 主表 / `bookmark_tags` / `bookmark_fts` 三者在同一事务内一致（删除后三方归零）。
- 旧 JSON 一次性导入，重复启动不重复导入；损坏文件跳过且不阻塞启动。
- 冷启动 release < 300ms。

### 阶段 2 · 去桥接（已完成）

- 删除 `bridge.rs`（Node 进程管理、TCP 监听、帧读写、反向 RPC）。
- 删除 `bm_ipc` / `bm_host_result` / `bm_status` / `bm:sidecar-ready` / `bm:host-request`。
- `lib.rs`：`setup` 内只做 `AppState::new`（打开库），不做任何等待。
- `tauri.conf.json` 移除 `bundle.resources`；删除 `src-tauri/resources/backend`（约 87MB）
  与 `sidecar/`；`scripts/prepare-tauri.mjs` 降级为空操作。

验收：`cargo build` 产物不再包含 `node.exe`；启动日志只有一行 `[boot] 数据层就绪 <耗时>`。

### 阶段 3 · 业务通道原生化（已完成，含降级项）

- 数据/设置/分类/快照/环境/标签/备份/导入导出/校验/favicon/Geo/WHOIS/凭证/Cookie/
  浏览器/代理/版本检查：Rust 原生实现（见第 7 节能力矩阵）。
- 依赖 Electron `BrowserWindow` / `session` 的能力（网页预览渲染、网页截图、
  JS 插件沙箱、独立更新窗口）返回明确错误对象，不再静默失败；缓存读取与清理保留。

验收：前端所有 `invoke` 通道都有响应，无 `未注册通道`；业务错误统一 `{ error }`。

### 阶段 4 · 极速冷启动（已完成）

- 移除启动期 `initUpdater()` 与侧车握手等待。
- `index.html` 内置首屏骨架（HTML 到达即显示，不依赖 JS bundle）。
- `HomeView` 在 `!bm.loaded` 时显示网格骨架。
- `bookmarks.load()` 分层加载：`get_bookmarks_paged` 取首屏 → `requestIdleCallback` 补齐全量。
- `App.vue` 不再 `await settings.load()`（主题异步应用）。
- 更新检查只在设置页用户操作时触发。

### 阶段 5 · 清理与文档（已完成）

- 删除 `src/stores/bookmarks.js` 末尾被外部进程污染的重复 `})`。
- **移除 Electron 构建链路**：`electron/` 主进程源码、`electron-builder.yml`、
  `copy-electron.cjs`、`fix-preload.cjs`、`vite-plugin-electron*` 依赖与
  `dist-electron` 产物全部删除；`vite.config.js` 只保留 Vue 前端构建。
  `package.json` 只保留 `tauri:*` 与 `build:tauri-fe` 脚本。
- 侧车相关 npm script 移除；`prepare-tauri.mjs` 保留为兼容空实现。
- 本文件为架构契约；历史审计文档（`CODE_AUDIT_REPORT.md` 等）保持独立，不随本次重构改写。

### 阶段 6 · 后续待办（未完成，按优先级）

1. **离线 GeoIP**：引入 MMDB 解析（`maxminddb`）替换当前「在线兜底 + 手动导入文件」。
2. **网页预览/截图**：用 Tauri 多 WebView + 平台截图 API 重建；或改为可选插件。
3. **插件体系**：若必须保留 JS 插件，改为前端沙箱（iframe + postMessage），不回到 Node 侧车。
4. **自动更新**：接入 `tauri-plugin-updater` + 签名清单，替换当前「检查 + 打开下载页」。
5. **FTS 排序**：引入 BM25 权重（标题 > URL > 描述）与搜索结果高亮。

每阶段的回滚方式一致：`git revert` 对应提交即可；数据侧因为旧 JSON 已改名保留，
可直接删除 `bookmarks.db` 并把 `*.migrated-*` 改回原名。

---

## 4. SQLite Schema

完整可执行 DDL 见 `src-tauri/src/db/schema.sql`（幂等，可重复执行）。核心定义：

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA temp_store = MEMORY;
PRAGMA cache_size = -20000;      -- 约 20MB
PRAGMA mmap_size = 134217728;    -- 128MB
PRAGMA busy_timeout = 5000;

CREATE TABLE categories (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL DEFAULT '',
    icon        TEXT NOT NULL DEFAULT '',
    color       TEXT NOT NULL DEFAULT '',
    parent_id   TEXT REFERENCES categories(id) ON DELETE SET NULL,  -- 树状层级
    sort_order  INTEGER NOT NULL DEFAULT 0,
    tags        TEXT NOT NULL DEFAULT '[]',   -- JSON 数组：分类预设标签
    manual      INTEGER NOT NULL DEFAULT 0,
    origin      TEXT,
    created_at  INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0,
    extra       TEXT NOT NULL DEFAULT '{}'    -- 未知字段透传，保证无损
);
CREATE INDEX idx_categories_parent ON categories(parent_id);
CREATE INDEX idx_categories_order  ON categories(sort_order);

CREATE TABLE bookmarks (
    id                      TEXT PRIMARY KEY,
    url                     TEXT NOT NULL,
    title                   TEXT NOT NULL DEFAULT '',
    description             TEXT NOT NULL DEFAULT '',
    icon                    TEXT,
    category_id             TEXT REFERENCES categories(id) ON DELETE SET NULL,
    manual_category_id      TEXT,
    manual_set              INTEGER NOT NULL DEFAULT 0,
    auto_category_suggested TEXT,
    notes                   TEXT NOT NULL DEFAULT '',
    preview_hash            TEXT,
    status                  TEXT NOT NULL DEFAULT 'unknown',
    status_checked_at       INTEGER,
    geo                     TEXT,             -- JSON
    whois                   TEXT,             -- JSON
    open_count              INTEGER NOT NULL DEFAULT 0,
    last_opened_at          INTEGER,
    screenshot              TEXT,
    recycled                INTEGER NOT NULL DEFAULT 0,
    recycled_at             TEXT,             -- ISO 字符串（与前端语义一致）
    read_status             TEXT,
    archived                INTEGER NOT NULL DEFAULT 0,
    pinned                  INTEGER NOT NULL DEFAULT 0,
    sort_order              INTEGER NOT NULL DEFAULT 0,
    created_at              INTEGER NOT NULL DEFAULT 0,
    added_at                INTEGER NOT NULL DEFAULT 0,
    updated_at              INTEGER NOT NULL DEFAULT 0,
    extra                   TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX idx_bookmarks_category ON bookmarks(category_id);
CREATE INDEX idx_bookmarks_status   ON bookmarks(status);
CREATE INDEX idx_bookmarks_flags    ON bookmarks(recycled, archived);
CREATE INDEX idx_bookmarks_added    ON bookmarks(added_at DESC);
CREATE INDEX idx_bookmarks_pinned   ON bookmarks(pinned DESC, sort_order ASC, added_at DESC);
CREATE INDEX idx_bookmarks_url      ON bookmarks(url);

CREATE TABLE tags (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE bookmark_tags (
    bookmark_id TEXT NOT NULL REFERENCES bookmarks(id) ON DELETE CASCADE,
    tag_id      INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (bookmark_id, tag_id)
);
CREATE INDEX idx_bookmark_tags_tag ON bookmark_tags(tag_id);

-- FTS5：trigram 分词器，天然支持中文子串检索
CREATE VIRTUAL TABLE bookmark_fts USING fts5(
    bookmark_id UNINDEXED,
    title, url, description, notes, tags, pinyin,
    tokenize = 'trigram'
);

-- 文档型数据：settings / 凭证 / Cookie / 分类环境
CREATE TABLE kv (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE snapshots (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL DEFAULT '',
    kind       TEXT NOT NULL DEFAULT 'manual',
    count      INTEGER NOT NULL DEFAULT 0,
    mapping    TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_snapshots_created ON snapshots(created_at DESC);
```

### 4.1 设计决策

| 决策 | 原因 |
| --- | --- |
| `extra` JSON 列保存未知字段 | 真实数据里有 `lockPassword` / `organizer` / `manual` / `origin` 等旧键，强类型列会静默丢键。读取时先展开 `extra` 再用已知列覆盖，保证往返无损。 |
| FTS5 用独立表而非 external content | `tags` 是聚合列、`pinyin` 是派生列，触发器无法维护；统一由 DAL 在同一事务内维护。 |
| FTS 使用 `trigram` 分词 | `unicode61` 会把整段中文当成一个 token，无法子串匹配；trigram 对中英文子串都有效。1–2 字查询自动退化为 `LIKE`。 |
| `pinyin` 列由 Rust 生成 | 不引入拼音词库：用 GB2312 一级汉字「按拼音排序」的特性，从 GBK 编码区间推导 23 个声母边界（`pinyin.rs`），覆盖 3755 个常用字。 |
| `recycled_at` 用 TEXT | 前端一直传 ISO 字符串，用 INTEGER 会破坏既有数据。 |
| `bookmarks.category_id` 用 `ON DELETE SET NULL` | 删除分类不应连带删除书签；旧 JSON 时代会留下悬空 id，现在由外键收敛。 |
| 分类整表保存用「增量 upsert + 删除缺失」 | 先 `DELETE` 再 `INSERT` 会触发 `ON DELETE SET NULL`，把所有书签分类清空。 |

### 4.2 JSON ⇄ 列 映射（兼容层）

| 前端字段 | 列 | 说明 |
| --- | --- | --- |
| `favicon` | `icon` | 对外仍叫 `favicon` |
| `order` | `sort_order` | 自定义排序 |
| `addedAt` / `createdAt` / `updatedAt` | 同名 snake_case | Unix 毫秒 |
| `manualSet` / `archived` / `pinned` / `recycled` | INTEGER 0/1 | 读出时转 bool |
| `geo` / `whois` | TEXT(JSON) | 空值为 NULL |
| `tags` | `bookmark_tags` + `tags` | 读出时按插入顺序回填 |
| 其它未知键 | `extra` | 原样保留 |

---

## 5. Rust DAL 实现规范

### 5.1 模块与职责

```
src-tauri/src/
├── lib.rs              # Tauri Builder、命令注册、setup
├── state.rs            # AppState：Db 句柄、数据目录、HTTP 客户端、备份任务
├── paths.rs            # 数据目录解析（datadir.txt 指针 + 旧 settings.json 兼容）
├── pinyin.rs           # 汉字 → 拼音首字母
├── db/
│   ├── mod.rs          # Db：连接、PRAGMA、事务、缓存、统计
│   ├── schema.sql      # DDL
│   ├── bookmarks.rs    # 书签 DAL（分页/upsert/批量/检索）
│   ├── categories.rs   # 分类树 DAL
│   ├── tags.rs         # 标签关系 DAL
│   ├── kv.rs           # KV + 设置合并
│   ├── snapshots.rs    # 分类快照
│   ├── defaults.rs     # 默认设置 / 默认分类 / JS 展开语义
│   └── legacy.rs       # 旧 JSON 一次性迁移
└── service/            # 通道路由（不直接拼 SQL，只调用 DAL）
```

**硬性约束**：`service/` 不出现 SQL 字符串；`db/` 不依赖 Tauri 类型。

### 5.2 连接与事务

- 连接建立即执行 6 条 PRAGMA（见上），`busy_timeout=5s`。
- 写：`Db::write()` 返回 `MutexGuard<Connection>`；复合写必须走 `Db::with_tx`。
- 读：`Db::read()` 从 3 个只读连接轮询；读连接不参与事务。
- **禁止嵌套事务**：DAL 内部需要跨表事务时，提供 `*_tx(&Transaction)` 变体
  （例如 `categories::replace_all_tx`），由最外层 `with_tx` 统一提交。
- 锁顺序固定：`写连接 → 缓存`；临界区内不得出现 `.await`。

### 5.3 幂等 upsert

```rust
pub fn upsert_tx(tx: &Transaction<'_>, item: &Value) -> Result<String, String>;
pub fn upsert(db: &Db, item: &Value) -> Result<Value, String>;
```

语义：

1. `id` 必填；`url` 必须是 http/https（用 `url::Url` 校验，与前端 `new URL()` 同源）。
2. 使用 `INSERT ... ON CONFLICT(id) DO UPDATE SET`，所有业务列以 `excluded` 覆盖
   （显式 `null` 可以清空字段；`created_at` 为 0 时保留旧值）。
3. 同一事务内：`tags::sync_for_bookmark` + `sync_fts`。
4. 未知字段写入 `extra`；返回落库后回读的完整对象。

幂等性判据：同一 `item` 连续写入 N 次，主表行数、`bookmark_tags` 行数、
FTS 行数均不变，且回读结果深度相等。

### 5.4 分页查询

```rust
pub fn list_paged(db: &Db, params: &Value) -> Result<Value, String>;
// params: { page, pageSize, scope: active|recycled|archived|all,
//           categoryId, includeDescendants, status, tag, query,
//           sortBy: addedAt|title|url|status|frequency|custom, sortOrder }
```

- `COUNT(*)` 与 `SELECT` 使用同一 `WHERE`，保证 total 与 items 一致。
- 分类子树用递归 CTE 在库内展开，前端不再拉全量分类计算 id 集合。
- 排序固定前置 `pinned DESC`，再按字段 + `id ASC` 保证稳定分页。
- `pageSize` 上限 500，避免单次 IPC 传输过大。

### 5.5 批量移动

```rust
pub fn batch_move_category(db: &Db, ids: &[String], category_id: Option<&str>) -> Result<usize, String>;
```

单条 `UPDATE ... WHERE id IN (...)`，同一事务内完成；同时写
`manual_category_id` 与 `manual_set=1`，与前端「手动移动」语义一致。
空集合直接返回 0，不做无意义写。

### 5.6 全文检索

```rust
pub fn query_fts(db: &Db, params: &Value) -> Result<Value, String>;
// params: { query, limit, offset }
// 返回 { items, total, query, mode: fts|like|none }
```

- 查询长度 ≥ 3：`bookmark_fts MATCH "..."`，`ORDER BY rank`。
- 查询长度 < 3：trigram 无法建 token，退化为 `LIKE`（标题/URL/描述/备注/标签）。
- FTS 查询串按 `"` 转义，防止语法错误。
- `tags` / `pinyin` 在写入时同步，`rebuild_fts()` 可在迁移或修复后全量重建。

### 5.7 设置与默认值

- 设置整体以 JSON 文档存在 `kv('settings')`，避免为每个键建列。
- 读取时合并默认值：整体浅合并，仅 `defaultBrowser / geoip / autoValidate / proxy`
  四个键再做一层深合并 —— 与旧 `loadSettings()` 逐字一致，避免行为漂移。
- 写入保持原样（不注入默认值），与旧 `saveSettings()` 一致；`patch` 单独走合并写。

### 5.8 错误契约

- 业务失败返回 `Ok(json!({ "error": "..." }))`，不让 `invoke` reject
  （旧 `safeHandle` 语义，前端大量调用点没有 try/catch）。
- 仅基础设施错误（锁失败、连接失败）返回 `Err(String)`。
- 所有错误文案为中文，且包含可定位的对象（如 `写入书签 bm-3 失败: ...`）。

### 5.9 旧数据迁移

1. 在数据目录检查 `bookmarks.json / categories.json / settings.json / snapshots.json /
   category-environments.json`。
2. 分类先导入（书签外键依赖），悬空 `parentId` 降级为根节点。
3. 书签逐条 `upsert_tx`，悬空 `categoryId` 置空，单条失败只跳过该条。
4. 导入成功后把原文件改名为 `*.migrated-<ts>`；写入 `.sqlite-migrated` 标记。
5. `settings.dataDir` 非空时，把自定义目录写入 `<默认目录>/datadir.txt`，
   避免原文件改名后丢失数据目录配置。
6. 凭证 / Cookie 的 `.enc` 文件在首次访问对应通道时用 DPAPI 解密后迁移。

### 5.10 测试规范

`cargo test --lib` 必须覆盖：

- `upsert` 幂等 + 未知字段无损 + 标签顺序；
- 分页 total/items/页数；
- FTS 中文子串、拼音首字母、短查询退化；
- 批量移动 + 整表保存后 FTS 同步；
- 删除级联（标签关联、FTS）；
- 旧 JSON 迁移一次性与幂等；
- 冷启动耗时门槛（release ≤ 300ms）。

---

## 6. 接口契约

### 6.1 强类型命令

> Tauri v2 默认把 Rust 的 snake_case 参数名映射为前端 camelCase：
> `category_id` → `categoryId`，`nav_start_ms` → `navStartMs`。

| 命令 | 参数 | 返回 |
| --- | --- | --- |
| `get_bookmarks_paged` | `{ params: PageQuery }` | `{ items, total, page, pageSize, totalPages, hasMore }` |
| `upsert_bookmark` | `{ bookmark: object }` | 落库后的完整书签对象 |
| `batch_move_category` | `{ ids: string[], categoryId?: string }` | `{ changed: number }` |
| `query_fts` | `{ query: string, limit?: number, offset?: number }` | `{ items, total, query, mode }` |
| `get_categories` | – | `Category[]` |
| `boot_report` | `{ navStartMs: number, mountMs: number, firstPaintMs?: number }` | 端到端启动指标（并落盘 `boot-metrics.json`） |
| `health` | – | `{ ok, boot, dataDir, defaultDataDir, db, stats, counts }` |

### 6.2 兼容通道（`bm_call`）

前端仍使用 `window.api.invoke(channel, ...args)`。已实现通道按模块分组：

- 数据：`bm:list/save/add/update/updateBatch/delete/deleteBatch/recycleBatch/clearAll/reorder/removeDuplicates/enrich`、
  `cat:list/save`、`settings:get/save`、`dataDir:get/set/reset/pick`、`app:openDataDir`、
  `snap:list/create/delete/restore`、`tags:list/prune`、`db:stats/optimize`
- 分类：`classify:suggest`、`classify:suggestBatch`、`classify:apply`
- 网络：`validate:one/batch`、`favicon:fetch/path`、`geo:lookup`、`whois:lookup`、
  `geoip:getDbInfo/deleteDb/importMmdb/checkUpdate`、`updater:version/check/openReleases`
- 环境：`env:ensure/list/create/switch/mirror/delete/rename`
- 备份：`backup:create/list/start/stop`
- 导入导出：`io:exportJson/Html/StyledHtml/Markdown/Category`、
  `io:importHtml/Json/Csv/PocketCsv/FromBrowser`、`io:detectBrowsers`
- 安全：`cred:list/add/update/delete/reveal`、`cookie:list/reveal/delete/clear`
- 系统：`browser:open/detect`、`proxy:detect`
- 媒体：`preview:cacheSize/enforceLimit/get/image`、`screenshot:get/delete`、`plugin:list/scan`

事件仍通过 `bm:event` 广播：`validate:progress`、`bm:favicon-updated`、`preview:progress`（保留订阅）。

---

## 7. 能力矩阵

| 能力 | 状态 | 说明 |
| --- | --- | --- |
| 书签/分类/标签/设置/快照 CRUD | 原生 | SQLite 事务 |
| 分页、FTS、拼音 | 原生 | FTS5 trigram + 拼音首字母列 |
| 数据目录切换 | 原生 | `datadir.txt` 指针，新目录独立建库 |
| 自动分类 | 原生 | 规则/权重与旧 `classifier.js` 对齐，自动建快照 |
| 链接校验 | 原生 | reqwest + DNS 预检 + HEAD/HTTP 兜底，并发 3 |
| favicon | 原生 | HTML link 解析 + `/favicon.ico` + Google S2 兜底 |
| Geo | 在线兜底 | DNS 解析 + ip-api；离线 MMDB 仅支持导入/删除/信息，**不做解析** |
| WHOIS | 原生 | TCP 43 + 字段解析 |
| 备份 | 原生 | 独立线程 + 可中断，保留 30 份 |
| 导入导出 | 原生 | Netscape HTML / JSON / CSV / Chrome 原生书签 |
| 凭证 / Cookie | 原生 | Windows DPAPI；其它平台 AES-256-GCM + 本地密钥 |
| Cookie 抓取 / 登录窗口 | **降级** | 无内置浏览器 session，返回明确错误 |
| 网页预览渲染 / 截图 | **降级** | 缓存统计、清理、读取保留；生成/抓取返回错误 |
| JS 插件沙箱 | **降级** | 可扫描清单；运行返回错误 |
| 独立预览窗口 | **降级** | 返回错误 |
| 应用内更新窗口 | **降级** | 保留版本检查与打开下载页 |
| `bm:qrcode` | 未实现 | 前端未调用 |

降级能力全部返回 `{ error: "..." }`，不会静默失败或阻塞 UI。

---

## 8. 冷启动预算

| 阶段 | 预算 | 实测/说明 |
| --- | --- | --- |
| HTML 骨架 | 导航开始即绘制 | 内联在 `index.html`，不依赖 JS bundle |
| Vue 挂载 | < 150ms | 43–70ms（release） |
| Rust setup（打开 SQLite + 建表） | < 50ms | 24.4ms（release） |
| 首屏分页查询（120 条） | < 20ms | 主键/`added_at` 索引 |
| 设置加载 | < 10ms | KV + 内存缓存 |
| 全量补齐 | 空闲时 | `requestIdleCallback`，不占首屏 |
| 启动期网络请求 | 0 | 更新检查只在设置页空闲期触发 |
| WebView2 引擎启动 | 平台固定成本 | 438–617ms（不计入主窗口加载阶段） |

**主窗口加载阶段（导航开始 → Vue 挂载）：43–70ms，满足 ≤ 300ms 指标。**

禁止事项（回归红线）：

- 启动路径出现 `sleep` / 固定 `setTimeout` / 轮询等待；
- setup 内发起任何网络请求；
- 前端 `onMounted` 里 `await` 数据加载后才渲染主界面。

> 生产构建必须启用 Tauri 的 `custom-protocol` 特性（CLI 会自动处理）。
> 直接 `cargo build --release` 会得到仍指向 devUrl 的调试产物，不能用于分发。

---

## 9. 验收命令

```powershell
# 1) 数据层与迁移测试（含冷启动与万级检索门槛）
cd src-tauri
cargo test --offline --lib

# 2) release 性能实测（断言 < 300ms）
cargo test --release --offline --lib ten_thousand -- --nocapture

# 3) 前端单测与构建
cd ..
npm run test:unit
npm run build:tauri-fe

# 4) 生产构建（CLI 会自动启用 custom-protocol）
npm run tauri:build                 # 完整安装包
npx tauri build --no-bundle         # 仅二进制（CI 冒烟用）
```

冒烟检查：启动应用后，数据目录应出现 `bookmarks.db / -wal / -shm`；
首次启动若发现旧 JSON，会生成 `*.migrated-<ts>` 备份并写入 `.sqlite-migrated`。

---

## 10. 已知取舍与风险

1. **未知字段走 `extra`**：读路径需要一次 JSON 解析；换来的是对历史数据 100% 兼容。
   若后续字段稳定，可逐步提升为真实列并迁移。
2. **FTS5 trigram 索引体积**：约为原文的 3–4 倍；万级书签仍在几十 MB 量级。
   如需压缩可改为「标题+URL+标签」三列索引。
3. **拼音仅首字母**：覆盖 GB2312 一级字库；二级字库与生僻字退化为汉字检索。
4. **单写连接**：写吞吐受限于串行化；桌面端写操作频率极低，收益（无丢更新）远大于代价。
5. **降级能力**：预览/截图/插件/更新窗口需要重新设计（见阶段 6），当前以明确错误提示。
