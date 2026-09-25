# IPC 通道 ↔ UI 入口 一致性审计

> 目的：找出两类问题
> - **功能在，按键不在**：后端注册了通道，前端却没有任何入口（用户根本用不到）
> - **按键在，功能不在**：UI 有按钮，后端却没有实现（点了报错或静默失败）

## 审计方法

通道清单**必须取自运行时**，静态 grep `safeHandle` 会漏掉动态注册与补齐的通道。

```bash
node scripts/dump-channels.mjs -o /tmp/ch.txt   # 启动侧车，读 ready 帧里的 channels
```

三向对比：

| 集合 | 来源 |
|---|---|
| A 后端实现 | `dump-channels.mjs`（运行时权威，110 个） |
| B 前端引用 | `src/**/*.{vue,js}` 中所有 `'xx:yy'` 形式的字面量 |
| C 独立窗口 | `electron/main/{lockscreen,updater-window}.js` 内联页面里调用的通道（不在 `src/` 下） |

⚠️ **第一版审计踩过的坑**：只匹配 `invoke('字面量')` 会漏判。
`useImport.js` 是通过 `run('io:importCsv', …)` 包装函数间接调用的，
`CategorizeView.vue` 也用了 `channels = { html: 'io:importHtml', … }` 映射表。
所以 B 必须扫**所有通道名字面量**，而不是只看 `invoke(` 的直接参数。

## 结论

- **「按键在，功能不在」：0 个。** 前端引用的通道全部有后端实现。
  唯一命中的 `app:resetData` 只存在于 `utils/apiFallback.js`（浏览器预览模式的 mock 键），不是真实按钮。
- **「功能在，按键不在」：16 个**（已排除 `lock:check` 与 `updater:*` 共 7 个——它们由锁屏窗口与更新窗口的内联页面调用，属正常）。

事件通道（`bm:favicon-updated`、`geoip:downloadProgress`、`preview:progress`、`validate:progress`、`updater:state-changed`）
后端均有对应 `send()`，监听侧无悬空。

## 已补齐的入口（本次修复）

| 通道 | 补上的入口 | 位置 |
|---|---|---|
| `cred:update` | 凭证行内编辑（密码留空 = 不修改） | `components/CredentialPanel.vue` |
| `plugin:scan` | 「🔍 扫描新插件」按钮（不卸载已加载插件） | `components/PluginManager.vue` |
| `plugin:load` | 单个插件「加载」按钮（`!blocked && !enabled` 时显示） | `components/PluginManager.vue` |
| `screenshot:delete` | 截图缩略图右上角「✕」 | `components/BookmarkCard.vue` |
| `previewWindow:list/focus/close/closeAll` | 新增「预览窗口」管理浮层 + 侧栏入口 | `components/dialogs/PreviewWindowsDialog.vue`、`Sidebar.vue` |
| `bm:recycleBatch`（新增通道） | 批量删除/去重改为一次 IPC、一次落盘 | `electron/main/ipc.js`、`stores/bookmarks.js` |

### 关于 `bm:removeDuplicates`（有意未接成按钮）

后端 `bm:removeDuplicates` 是**硬删除**（直接从数组里过滤掉，不进回收站、不可撤销），
而前端去重的既有行为是走 `removeBatch` → 移入回收站（可撤销）。
若在按钮上直接改用前者，等于把「可恢复的操作」变成「不可逆操作」，风险高于收益。

因此保留回收站语义，改为新增 `bm:recycleBatch` 做**批量软删**：
原来 N 条重复 = N 次 `bm:update` = N 次全量写盘，现在一次 IPC、一次写盘。

## 仍未接入口（评估为低价值或内部辅助）

| 通道 | 说明 |
|---|---|
| `classify:suggest` / `classify:suggestBatch` | 分类建议；前端走 `classify:apply`，暂不需要单独入口 |
| `screenshot:batch` | 批量截图；单张已有入口，批量待需求 |
| `env:ensure` | 确保默认环境存在，属内部初始化 |
| `geo:ready` / `whois:ready` | 就绪状态查询，属内部辅助 |

## 回归方式

改动后跑：

```bash
npx vitest run        # 33 passed
npm test              # 87 passed
npx vite build --mode tauri
node scripts/dump-channels.mjs     # 核对通道数（当前 110）
```
