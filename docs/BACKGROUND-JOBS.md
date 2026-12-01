# 后台作业流水线：调度引擎 · 状态机 · 事件协议

> 目标：Favicon、OG 预览、健康体检、IP 归属地四类网络/IO 密集型任务
> 全部在 Rust 侧异步执行，UI 线程零阻塞；支持并发上限、暂停、取消、断点续传，
> 并用窗口底部状态栏替代旧的右下角 Emoji 浮窗。
>
> 实现：`src-tauri/src/jobs/`、`src/stores/jobs.js`、`src/components/shell/JobStatusBar.vue`。

---

## 1. 总体架构

```
前端（Vue）                                Rust（tokio 工作线程）
┌──────────────────────┐                  ┌─────────────────────────────────────┐
│ WorkbenchToolbar     │  job:create      │ JobManager                          │
│  ├ 刷新图标           │ ───────────────▶ │  ├ runtimes: HashMap<id, JobRuntime>│
│  ├ 抓取预览           │                  │  ├ global Semaphore(8)              │
│  ├ 批量体检           │ ◀─── job:update ─│  └ 每个任务：per-job concurrency    │
│  └ 解析位置           │ ◀─── job:log ────│                                     │
│                      │ ◀── job:finished │ JobRuntime                          │
│ JobStatusBar         │                  │  ├ status / pause / cancel          │
│  ├ 细进度线           │  job:pause       │  ├ done/failed/skipped 原子计数      │
│  ├ 状态 + 计数        │  job:resume      │  ├ 日志环形缓冲（200 条）            │
│  ├ 暂停/继续/取消     │  job:cancel      │  └ Notify 唤醒暂停中的监督协程       │
│  └ 日志抽屉           │ ───────────────▶ │                                     │
└──────────────────────┘                  │ run_job（监督协程）                  │
                                          │  └ JoinSet 派生 item 任务            │
                                          │     ├ favicon 处理器                 │
                                          │     ├ preview 处理器                 │
                                          │     ├ validate 处理器                │
                                          │     └ geo 处理器                     │
                                          └──────────────┬──────────────────────┘
                                                         ▼
                                   SQLite（jobs / job_items）+ 本地缓存目录
                                   （favicons/、previews/、previews/images/）
```

隔离原则：

- 前端只发命令、收事件，**不在渲染线程发任何网络请求**；
- Rust 侧全部是 `tokio` 异步任务，网络请求有 8–20s 超时；
- 数据库写入串行经过 `Db` 的写连接，读走 WAL 读连接，互不阻塞。

---

## 2. Worker Pool 与限流

| 层级 | 机制 | 取值 |
| --- | --- | --- |
| 全局并发 | `tokio::sync::Semaphore` | 8（所有任务合计） |
| 单任务并发 | 监督协程内 `JoinSet.len() < concurrency` | 1–10，默认 6 |
| 单请求超时 | reqwest timeout | 8–20s（按处理器） |
| 条目上限 | `collect_items` | 50000 |
| 进度事件节流 | `last_emit.elapsed() >= 120ms` | 约 8 次/秒 |
| 日志缓冲 | `VecDeque` | 200 条/任务 |
| 结果写入 | 每条完成即写 `job_items` | 断点续传的基础 |

调度伪代码：

```text
run_job(runtime, items):
  status = running; emit
  queue = items
  join = JoinSet
  loop:
    if cancel: break
    if pause:
      status = paused; emit
      await notify          # resume 时被唤醒
      status = running; emit
      continue
    while join.len < concurrency and queue not empty:
      item = queue.pop()
      join.spawn:
        permit = global.acquire()
        outcome = process_item(ctx, item)
        release permit
        return (item.key, item.url, outcome)
    if join.empty:
      if queue.empty: break
      sleep(20ms); continue
    if let (key, url, outcome) = join.join_next():
      finish_item(key, url, outcome)
      # 计数 +1、写 job_items、写 jobs 计数、节流 emit

  drain join
  if cancel:
    mark queue canceled in DB
    status = canceled
  else:
    status = completed
  save_counts; emit job:update; emit job:finished
```

---

## 3. 状态机

### 3.1 任务状态

```
                ┌──────────── pause ────────────┐
                ▼                               │
pending ──start──▶ running ──all done──▶ completed
                │  │
                │  └──cancel──▶ canceled
                │
                └──pause──▶ paused ──resume──▶ running
                                   │
                                   └──cancel──▶ canceled
```

| 状态 | 含义 | 允许动作 |
| --- | --- | --- |
| `pending` | 已建任务，尚未调度 | pause / cancel |
| `running` | 监督协程正在派生/等待 item | pause / cancel |
| `paused` | 停止派发新 item，等待 `Notify` | resume / cancel |
| `completed` | 所有 item 处理完毕 | clear |
| `canceled` | 用户取消，剩余 item 标记 canceled | clear |
| `failed` | 任务级失败（保留给致命错误） | clear |

进程重启时，`job:list` 会把遗留的 `running` 收敛为 `paused`，前端可直接续传。

### 3.2 条目状态

```
pending ──dispatch──▶ running ──┬─ success ─▶ done
                                ├─ skipped ─▶ skipped
                                └─ error ───▶ failed
pending ──cancel────▶ canceled
```

条目状态逐条落库；续传时只加载 `status = 'pending'` 的行，`done/failed/skipped`
不会重复调度。

---

## 4. 持久化

```sql
CREATE TABLE jobs (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, status TEXT NOT NULL,
  total INTEGER, done INTEGER, failed INTEGER, skipped INTEGER,
  concurrency INTEGER, error TEXT, created_at INTEGER, updated_at INTEGER
);
CREATE TABLE job_items (
  job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
  item_key TEXT NOT NULL, bookmark_id TEXT, url TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending',
  result TEXT, attempts INTEGER DEFAULT 0, updated_at INTEGER,
  PRIMARY KEY (job_id, item_key)
);
```

- 创建任务：一个事务插入 `jobs` + 所有 `job_items`；
- 每条完成：`UPDATE job_items` + `UPDATE jobs` 计数；
- 取消：`UPDATE job_items SET status='canceled' WHERE status IN ('pending','running')`；
- 清理：删除 `completed/canceled/failed` 任务，级联删除条目；
- 日志不落库，避免数据库膨胀（需要留存时看 `job:log` 事件或前端抽屉）。

---

## 5. 四类处理器与缓存

### 5.1 Favicon

```text
本地 favicons/<hash>.<ext> 已存在 → 直接返回文件名
否则：
  1) GET 页面 HTML，解析 <link rel="icon|shortcut icon|apple-touch-icon">
  2) 站点 /favicon.ico
  3) https://www.google.com/s2/favicons?sz=64&domain=<host>
  4) https://icons.duckduckgo.com/ip3/<host>.ico
下载上限 512KB，按 content-type 决定扩展名，写 favicons/<hash>.<ext>
```

前端通过 `favicon:path` 读取为 Base64 data URL，`ui.getFavicon` 内存缓存，
滚动时不会重复 IPC。

### 5.2 OG / 元数据预览

```text
GET 页面（HTML 上限 500KB）→ 解析
  og:title / twitter:title / <title>
  og:description / twitter:description / meta description
  og:image / twitter:image（相对路径转绝对）
下载图片（上限 3MB）→ previews/images/<hash>.<ext>
写 previews/<hash>.json
  { hash, url, title, description, imageUrl, image, fetchedAt }
```

只写入 `previewHash`；`description` 仅在书签原本为空时补充，避免覆盖用户编辑。
前端 `preview:get` / `preview:image` 读缓存（后者返回 data URL），
`preview:generate` 可用于单条即时抓取，`preview:batch` 会创建后台任务。

### 5.3 健康体检

调用 `validate_one`（DNS 预检 → GET → HEAD 兜底），把 `status`、
`statusCheckedAt`、`statusCode` 写回书签。404/5xx 仍算「已处理」，
计入 `done` 而不是 `failed`。

### 5.4 IP 归属地

复用 `lookup_geo_with(client, allow_online, url)`：DNS 解析 → ip-api；
离线库命中时来源为 `offline`。结果写入书签 `geo` 字段。

---

## 6. 前后端事件协议

所有事件统一走 `bm:event`，`channel` 为事件名，`payload` 为负载。

### 6.1 `job:update`

```json
{
  "id": "job-1794329000000-a1b2c",
  "kind": "favicon",
  "status": "running",
  "total": 512,
  "done": 128,
  "failed": 3,
  "skipped": 1,
  "concurrency": 6,
  "percent": 25,
  "currentUrl": "https://example.com/",
  "createdAt": 1794329000000,
  "updatedAt": 1794329012000
}
```

节流：最多约 8 次/秒；状态切换（开始/暂停/完成/取消）立即发送。

### 6.2 `job:log`

```json
{
  "jobId": "job-1794329000000-a1b2c",
  "ts": 1794329012000,
  "level": "error",
  "message": "https://bad.example 失败：HTTP 404"
}
```

只记录状态变化与失败，逐条成功不刷日志；内存最多 200 条。

### 6.3 `job:finished`

负载与 `job:update` 相同，状态为 `completed` / `canceled`。前端用于 toast 与清理提示。

### 6.4 控制通道（`bm_call`）

| 通道 | 参数 | 返回 |
| --- | --- | --- |
| `job:create` | `{ kind, all?, bookmarkIds?, urls?, concurrency? }` | 任务快照 |
| `job:pause` | `jobId` | 任务快照 |
| `job:resume` | `jobId` | 任务快照 |
| `job:cancel` | `jobId` | 任务快照 |
| `job:list` | – | 最近 30 个任务快照 |
| `job:get` | `jobId` | `{ job, logs }` |
| `job:clear` | – | `{ removed }` |

`kind` ∈ `favicon | preview | validate | geo`。
`all: true` 表示全部活跃书签；`bookmarkIds` 用于选中项；`urls` 用于临时 URL。

---

## 7. UI：底部状态栏

- 位于窗口最底部（`App.vue` 的 flex 列末尾），不再使用右下角浮动 Emoji 卡片；
- 顶部 2px 进度线 + 任务名 + 状态文字（运行中/已暂停/已完成/已取消）+ 计数 + 百分比；
- 操作：暂停/继续、取消、日志、清理、隐藏；
- 日志抽屉：180px 高，等宽字体，自动滚到底部，可随时收起；
- 隐藏：状态栏收缩为 6px 强调线，点击恢复；
- 无任务时不渲染，保持界面干净。

---

## 8. 验证

- Rust 单测：`jobs::store` 覆盖创建→逐条断点→恢复只调度 pending→暂停收敛→取消→清理（18 项全部通过）。
- 浏览器实测（演示模式模拟任务）：
  - 创建「抓取预览」→ 底部状态栏出现，计数递增到 100%；
  - 暂停 → 按钮变为「继续」且计数停止；继续 → 计数恢复增长；
  - 日志 → 抽屉打开并显示任务 ID/日志区；
  - 取消 → 状态栏显示「已取消」。
- `npm run build:tauri-fe` 通过；Rust `cargo test --lib` 全部通过。
