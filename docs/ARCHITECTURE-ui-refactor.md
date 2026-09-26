# 书签管理器 UI 深度重构 — 系统架构设计与任务分解

| 项目信息 | 内容 |
| --- | --- |
| 文档版本 | v1.0（基线 1.4.31 → 目标 1.5.0） |
| 架构师 | 高见远（Gao） |
| 上游输入 | `docs/PRD-ui-refactor.md`（产品经理 许清楚） |
| 项目路径 | `D:/code/Trae/书签管理器/bookmark-manager` |
| 技术栈 | Vue 3.5 + vue-router 4 + Pinia 2 + Tailwind 3 + Electron 30 + Vite 5（**保持不变**） |
| 构建基线 | `npx vite build` 通过，主包 301.75 KB / gzip 97.28 KB |
| 当前主题 | light（回归必测 light / dark / forest / sakura） |
| 硬约束 | 不引入新框架、新 UI 库；`npx vite build` 必须仍通过 |

---

## 1. 实现方案与框架选型

### 1.1 核心技术挑战与对策

| # | 挑战 | 对策 |
| --- | --- | --- |
| C1 | **分栏状态双链路**：`stores/bookmarks.js` 的 `filtered` 只认全局 `searchQuery/statusFilter/readFilter/sortBy`；`OrganizerPane.vue` 内部又自算了一份 `filteredBookmarks`（读 `pane.*`）。渲染走窗内链路、全选/键盘导航/批量条走全局链路，两套结果不一致 | **单一数据源**：删除 OrganizerPane 内 `filteredBookmarks`，两窗统一消费 store 的 `filteredFor(side)`；全选、键盘导航、批量条全部改为按窗取值 |
| C2 | **排序复合值污染**：`<select v-model="pane.sortBy">` 的 option 值是 `manual/title-desc/addedAt-asc` 等复合值，`v-model` 先写入 `pane.sortBy='title-desc'`，随后 `@change` 触发 `setPaneSort('title-desc')` 只翻转 order。store 排序分支只认 `title/addedAt/status/url/frequency/custom`，全部落到 `addedAt` 兜底 | 排序 UI 改为「**字段下拉 + 方向切换按钮**」；`setPaneSort(side, field, order?)` 增加 `order` 显式参数与字段白名单校验；UI 值 `manual` → 内部值 `custom` 由工具栏做一次映射 |
| C3 | **浮层散落**：HomeView 有 10+ 个内联 `<teleport to="body">`，OrganizerPane 另有 3 个（导入/导出/分类切换菜单）+ 1 个重命名弹窗；z-index 硬编码 `z-[300]/z-[400]/z-[500]`；ESC 关闭逻辑分散在 `onKeydown` 里逐个 ref 判断 | 统一 `useOverlay` 栈 + `OverlayHost.vue` **单一 teleport**；z-index 由栈深计算；ESC 由 OverlayHost 统一处理栈顶 |
| C4 | **半成品功能无调用点**：`openDetail()`、`smartFolderDialog`、`SnapshotPanel/CookiePanel/PluginManager` 的入口全是 toast 或缺失 | 所有入口收敛到两条通道：① `useOverlay().open(name)` ② `viewState.selectRight('smart:'+id)`；`filteredFor` 感知 `smart:` 前缀 |
| C5 | **巨型组件**：HomeView 2047 行 / OrganizerPane 1279 行；OrganizerPane 里 `BookmarkCard` 按显示方式重复渲染 4 遍、每遍重复绑定 10+ 个 `@emit` | 编排层 + 子组件 + composables 三层拆分；`BookmarkGrid.vue` 作为**唯一渲染器**，布局只影响容器 class，`cardHandlers` 对象 `v-on` 一次性绑定 |
| C6 | **视觉令牌割裂**：裸 Tailwind 色阶类（`bg-slate-*`、`dark:bg-slate-*`）与设计令牌并存；`theme-*` 只覆盖 accent 四色，surface/text/stroke 仍走 `dark:` 分支 | 禁用清单落地（4 个重点文件 0 残留）；补充 `--status-*` 与 `.chip-*`、`.badge-*`；`html.focus-mode` 用 CSS 控制隐藏而非 `v-if` |
| C7 | **键盘导航索引错位**：`focusedIndex` 索引 `flatFiltered`（全量），回收站/归档视图渲染 `paginatedFiltered`（当页）；分栏视图渲染窗内列表 | `useGridNavigation` 索引**当前页数组**；翻页重置为 0；边界自动翻页 |
| C8 | **Electron 不支持 `window.prompt`**：`mergeTag()` 用了 `prompt()`；多处 `window.confirm` 样式与主题不一致 | 新增 `PromptDialog.vue` / `ConfirmDialog.vue` 并由 overlay 打开；代码库 `window.prompt` 出现次数归零 |

### 1.2 为何不引入新库

| 候选能力 | 现状是否够用 | 结论 |
| --- | --- | --- |
| 浮层/模态管理（headlessui / vue-final-modal） | Vue 3.5 内置 `<Teleport>` + `<Transition>` + `reactive` 已足够实现栈式浮层；项目已有 `.glass` / `.animate-pop` / `shadow-glass` 视觉基座 | **不引入**，自研 `useOverlay`（约 60 行） |
| 下拉菜单（floating-ui / tippy） | 项目只需「相对按钮定位的下拉面板」，现有 `getBoundingClientRect` + `teleport` 方案已在 OrganizerPane 跑通 | **不引入**，抽成 `ToolbarMenuButton.vue` 复用 |
| 图标库 | 全项目用 emoji + 文本字符，无图标依赖 | **不引入** |
| 状态机 / 事件总线 | Pinia 2 已提供跨组件状态；`window.api.on` 提供主进程事件 | **不引入** |
| 拖拽排序（vuedraggable / sortablejs） | 拖拽已用原生 HTML5 DnD 实现（`text/bookmark-id`、`text/category-id`） | **不引入**，抽成 `useDragDrop.js` |
| 日期/字符串工具 | `formatTime` 等仅 10 行 | **不引入** |
| 单元测试 | P2-05 需补 Vitest 用例 | **仅 devDependency** 新增 `vitest`（不参与 `vite build`，不影响产物） |

**结论**：生产依赖 **0 新增**；devDependencies 仅 `vitest`（P2-05），且不进入打包产物。

### 1.3 OverlayHost / 浮层栈设计

#### 设计要点

1. **模块级单例状态**：`useOverlay` 的 `stack` 定义在**模块作用域**（不是 composable 函数体内），保证任意组件 `useOverlay()` 拿到的是同一个栈。这是整个方案能否工作的关键，工程师必须照做。

2. **栈元素结构**：`{ id, name, props, closable }`，`id` 自增。

3. **z-index 由栈深计算**：`400 + index * 10`，杜绝硬编码 `z-[400]`。

4. **ESC 统一处理**：`OverlayHost.vue` 在 `onMounted` 注册 `window.addEventListener('keydown', onEsc, true)`（capture 阶段），仅当栈非空时 `closeTop()` 并 `stopPropagation()`。这样 HomeView 的 `onKeydown` 里那一长串 `if (editVisible || qrDialog.visible || ...) return` 可以整体删除。

5. **不改造存量面板组件**：`CredentialPanel / CookiePanel / PluginManager / SnapshotPanel / GeoInfoPanel / CategoryManager` 都是 `v-model` 组件。OverlayHost 统一以 `:model-value="true"` + `@update:model-value="close(item.id)"` 挂载，**无需修改这些组件一行代码**。

6. **详情面板特殊处理**：`DetailPanel` 是右滑面板（360px，非居中模态），在注册表里用 `type: 'drawer'` 标记，OverlayHost 据此决定是否加遮罩。

#### 注册表（`src/composables/overlayRegistry.js`）

| name | 组件 | type | 来源 |
| --- | --- | --- | --- |
| `credential` | `CredentialPanel.vue` | modal | 存量 |
| `cookie` | `CookiePanel.vue` | modal | 存量 |
| `plugin` | `PluginManager.vue` | modal | 存量 |
| `snapshot` | `SnapshotPanel.vue` | modal | 存量 |
| `geo` | `GeoInfoPanel.vue` | modal | 存量 |
| `categoryManager` | `CategoryManager.vue` | modal | 存量 |
| `detail` | `home/DetailPanel.vue` | drawer | 新增（从 HomeView 抽取） |
| `qr` | `dialogs/QrDialog.vue` | modal | 新增（从 HomeView 抽取） |
| `spotlight` | 见注 | modal | Spotlight 保留在 `useSpotlight` 内自管，本期**不**入栈（它是全屏命令面板，语义不同） |
| `tagManager` | `dialogs/TagManagerDialog.vue` | modal | 新增 |
| `newFolder` | `dialogs/FolderNameDialog.vue` | modal | 新增 |
| `dedupe` | `dialogs/DedupePreviewDialog.vue` | modal | 新增 |
| `importResult` | `dialogs/ImportResultDialog.vue` | modal | 新增 |
| `quickAdd` | `dialogs/QuickAddDialog.vue` | modal | 新增 |
| `smartFolder` | `dialogs/SmartFolderDialog.vue` | modal | 新增 |
| `result` | `ResultDialog.vue` | modal | 存量 |
| `confirm` | `dialogs/ConfirmDialog.vue` | modal | 新增（替代 `window.confirm`） |
| `prompt` | `dialogs/PromptDialog.vue` | modal | 新增（替代 `window.prompt`） |
| `shortcutHelp` | `dialogs/ShortcutHelpDialog.vue` | modal | P2-04 可选 |

> 注：`Spotlight` 与 `App.vue` 的全局 toast、批处理进度卡**不**入 overlay 栈，保持现状（它们不属于"模态对话框"语义，且已有独立 `z-index` 层级）。

### 1.4 `filteredFor(side)` 实现策略（含方案取舍）

#### 三个候选方案

| 方案 | 描述 | 优点 | 缺点 |
| --- | --- | --- | --- |
| **A. 工厂 computed** | `function filteredFor(side){ return computed(() => ...) }`，调用方在 setup 里 `const f = bm.filteredFor(props.side)()` | 语义上是"每窗一个独立 computed"，依赖追踪精确 | 每次调用 `filteredFor()` 都会**新建**一个 computed；若调用方写在 computed/render 里（而非 setup 顶层），会每次渲染新建并丢弃缓存 → **必须约定只能在 setup 顶层调用**，约束脆弱；且 Pinia store 返回非响应式 API 对象容易被误用 |
| **B. computed map** | `const filteredByPane = computed(() => ({ left: calc('left'), right: calc('right') }))`，`filteredFor(side)` 返回 `filteredByPane.value[side]` | 单个 computed，实现简单 | 左右窗共用**一个** computed：左窗敲一个字符 → `filteredByPane` 重算 → 右窗拿到**新的数组引用**（内容可能完全相同）→ `BookmarkGrid` 的 `v-for` 全量 diff。数据量大（数千条）时有可感知开销 |
| **C. 两个独立 computed + 分发 getter**（**选用**） | 模块内声明 `filteredLeft` / `filteredRight` 两个独立 computed；`filteredFor(side)` 只是 `side==='left' ? filteredLeft.value : filteredRight.value` 的**同步取值函数** | ① 依赖追踪精确到单窗，**左窗输入不会让右窗重算**；② `side` 是封闭枚举（只有 left/right），无需"工厂"的扩展性；③ 对外仍是 `filteredFor(side)` 单一入口，调用方无需知道内部实现；④ 两个 computed 都调用同一个纯函数 `computePane()`，逻辑只有一份，可单测 | 若将来要支持 N 个窗需要改成方案 A（本期无此需求） |

**选用方案 C。**

#### 逻辑复用：`src/utils/paneFilter.js`（纯函数，无 Pinia 依赖 → 可单测）

```
computePane({ bookmarks, pane, baseList })  → Bookmark[]
  baseList: 分类范围过滤后的基础集合（由 store 按 selectedKey 计算，smart: 前缀时用 smartFolderResults）
  pane:     { searchQuery, statusFilter, readFilter, tagFilter, sortBy, sortOrder }
  步骤：status → read → tag → searchQuery → sort(pinned 置顶前置)
```

`paneFilter.js` 同时导出 `SORT_FIELDS`、`DEFAULT_SORT_ORDER`、`STATUS_ORDER`，供 `PaneToolbar` 渲染排序下拉与 store 校验共用，**避免 UI 与 store 各写一份枚举**（这正是 C2 的根因）。

#### 返回结构设计（`{ grouped, groups }` 的取舍）

现有 `filtered` 会返回**两种形态**：`Array` 或 `{ grouped: true, groups }`，导致全代码库到处是 `if (f && f.grouped) return Object.values(f.groups).flat()`（HomeView 605 行、OrganizerPane 744 行、store 152/192 行）。这是历史包袱，也是缺陷 G 的温床。

**决策：彻底拆成两个纯数组返回值，消灭 `f.grouped` 分支。**

| API | 返回 | 说明 |
| --- | --- | --- |
| `filteredFor(side)` | `Bookmark[]` | 筛选 + 排序后的**扁平数组**（永远返回数组） |
| `groupsFor(side)` | `Array<{ key, label, items }>` | 分组视图（左窗按子分类分组 / 右窗单组），由 `BookmarkGrid` 消费 |
| `pagedFor(side)` | `Bookmark[]` | 当前页切片 |
| `pageInfoFor(side)` | `{ page, totalPages, total, pageSize }` | 分页元信息，供 `PaneStatusBar` |
| `filtered` / `flatFiltered` / `paginatedFiltered`（**保留**） | 原样 | 仅供回收站/归档旧视图、Spotlight、StatsView 使用，不参与分栏渲染 |

**顺带完成 P2-01（分页按窗隔离）**：把 `currentPage` 拆为 `leftPage/rightPage`。成本 ≈ 0（只是把 `paginatedFiltered` 换成按窗切片），收益是消除"左窗翻到第 3 页、右窗跟着跳"的跨窗串扰——这本来就是 B 类缺陷的症状之一。

### 1.5 对缺陷 B 的精确诊断（对交付总监勘察结论的一处勘误）

勘察结论写的是「分栏筛选/排序/搜索**全部不生效**」。实测源码后精确结论如下：

| 控件 | 真实状态 | 根因 |
| --- | --- | --- |
| 搜索框 | **生效**（但脆弱） | `paneSearch` 读写 `pane.value.search`，而 store 的 `leftPane/rightPane` **声明里没有 `search` 字段**，靠 Vue 3 `reactive` 的动态属性补上。能工作，但字段未声明、无初始值 |
| 状态筛选 | **生效** | `v-model="pane.statusFilter"` 直写 reactive，`filteredBookmarks` 会重算 |
| 阅读筛选 | **生效** | 同上 |
| 排序 | **失效** | `v-model` 把复合值（`title-desc` / `manual` / `addedAt-asc`）写入 `pane.sortBy`，store 排序分支全不匹配 → 永远落到 `addedAt` 兜底 |
| 全选（左窗 ☑️） | **错位** | `togglePaneSelectAll` 读 `bm.filtered`（全局），渲染用的是窗内 `filteredBookmarks` → 全选的是"另一套数据" |
| 键盘导航 | **错位** | `focusedIndex` 索引 `flatFiltered`（全局），分栏视图渲染窗内列表 → 高亮落在不存在的卡片上 |
| 批量操作条 | **串窗** | 读 `bm.selected`（activeSide 的视图），左窗选完点右窗会串 |
| `statusFilterChanged` / `readFilterChanged` emit | **空转** | HomeView 未监听，Vue 会在 dev 下告警，无功能影响 |

**因此本次重构的真正目标不是"让筛选生效"，而是"消灭双链路"**：把渲染、全选、键盘导航、批量条**全部**切换到 `filteredFor(side)` 这一条链路上，并修复排序复合值。工程师请以这一表述为准，否则容易误判工作量或漏改。

---

## 2. 完整文件列表

> 图例：【新】新建　【改】修改　【拆】从巨型组件抽取后重写
> 行数 = 预估（含模板 + script + style），用于校验 PRD 的硬上限

### 2.1 新增文件（37 个）

#### shell 层（2）

| 路径 | 职责 | 行数 |
| --- | --- | --- |
| `src/components/shell/TopNavBar.vue` | 【新】全站导航条（h=44px `.glass`）：品牌区 + 4 个 `router-link`（主页/分类整理/统计/设置）+ 右侧 Spotlight 入口（Ctrl+Shift+K）+ 专注模式退出按钮 | ~95 |
| `src/components/shell/OverlayHost.vue` | 【新】**唯一** `<teleport to="body">` 出口：遍历 overlay 栈动态渲染、按栈深算 z-index、统一 ESC 关闭栈顶 | ~75 |

#### home 层（4）

| 路径 | 职责 | 行数 |
| --- | --- | --- |
| `src/components/home/PaneContainer.vue` | 【新】双窗布局容器：`grid-template-columns: var(--pane-left) 6px 1fr` + 启用后的 `PaneSplitter`，持有拖拽比例 | ~90 |
| `src/components/home/BulkActionBar.vue` | 【新】批量操作条（按窗选择模型）：计数、移动分类、加标签、刷新图标、删除、取消 | ~115 |
| `src/components/home/DetailPanel.vue` | 【拆】360px 右滑详情面板：favicon/标题/URL/描述/备注/分类/标签/状态/地理位置/统计 + 打开/编辑/复制/删除（UI 现成，从 HomeView 177-281 行搬移） | ~195 |
| `src/components/home/SmartFolderMenu.vue` | 【新】右窗「📌 智能夹▾」下拉：列出 `settings.smartFolders`、应用（`smart:` 前缀）、删除、保存为智能文件夹入口 | ~110 |

#### pane 层（5）

| 路径 | 职责 | 行数 |
| --- | --- | --- |
| `src/components/pane/PaneToolbar.vue` | 【拆】分栏顶栏两行：第一行窗标题 + 窗口级操作（导入/导出/新建/校验/预览/自动分类/刷新/去重/清空/环境/智能夹），第二行筛选行（搜索 + 状态 + 阅读 + 排序字段下拉 + 方向按钮 + 显示方式） | ~235 |
| `src/components/pane/ToolbarMenuButton.vue` | 【新】可复用下拉按钮（导入▾/导出▾/显示方式▾/智能夹▾）：定位、外部点击关闭、`@select` 抛出 id | ~90 |
| `src/components/pane/BookmarkGrid.vue` | 【新】★ 唯一渲染器：7 种布局只影响容器 class，`BookmarkCard` **只写 1 次**，`v-on="cardHandlers"` 一次性绑定；管理 `focusedIndex` 展示 | ~125 |
| `src/components/pane/PaneStatusBar.vue` | 【新】底栏计数 + 分页（`共 N 条 · 第 x/y 页` + 翻页按钮） | ~70 |
| `src/components/pane/PaneEmptyState.vue` | 【新】空状态：区分「无数据 / 筛选无结果 / 加载中」三种文案与引导（P2-03） | ~60 |

#### dialogs 层（9 + 1 可选）

| 路径 | 职责 | 行数 |
| --- | --- | --- |
| `src/components/dialogs/PromptDialog.vue` | 【新】应用内输入弹窗，替代 `window.prompt`（Electron 不支持）；供 `mergeTag()` 使用 | ~60 |
| `src/components/dialogs/ConfirmDialog.vue` | 【新】应用内确认弹窗，替代 `window.confirm`（清空/删除/自动分类等 6 处）；支持 `danger` 变体 | ~65 |
| `src/components/dialogs/QuickAddDialog.vue` | 【拆】快速添加书签弹窗（URL + 标题，自动读剪贴板） | ~60 |
| `src/components/dialogs/SmartFolderDialog.vue` | 【改/拆】保存为智能文件夹弹窗：名称 + **当前窗**筛选条件摘要（原读全局 `bm.searchQuery`，改为读 `pane`） | ~90 |
| `src/components/dialogs/QrDialog.vue` | 【拆】书签二维码弹窗（生成中 / 错误 / 图片 + 复制图片） | ~80 |
| `src/components/dialogs/TagManagerDialog.vue` | 【拆】标签管理弹窗：重命名 / 合并到…（走 overlay `prompt`）/ 删除 | ~110 |
| `src/components/dialogs/FolderNameDialog.vue` | 【拆】新建文件夹名称弹窗（带父文件夹提示） | ~60 |
| `src/components/dialogs/DedupePreviewDialog.vue` | 【拆】去重预览弹窗：重复分组 + 确认删除 | ~90 |
| `src/components/dialogs/ImportResultDialog.vue` | 【拆】导入结果摘要 + 导入中 loading | ~70 |
| `src/components/dialogs/ShortcutHelpDialog.vue` | 【新·P2-04 可选】快捷键速查浮层，内容由 `useKeyboardShortcuts` 注册表生成 | ~70 |

#### composables（15）

| 路径 | 职责 | 行数 |
| --- | --- | --- |
| `src/composables/useOverlay.js` | 【新】浮层栈：`open(name, props)` / `close(id)` / `closeTop()` / `closeByName(name)` / `isOpen(name)` / `stack` / `top` | ~60 |
| `src/composables/overlayRegistry.js` | 【新】name → 组件映射表 + `type`（modal/drawer） | ~45 |
| `src/composables/useSmartFolder.js` | 【新】智能文件夹：保存（读当前窗 pane）/ 应用（`viewState.selectRight('smart:'+id)`）/ 删除 / 结果计数 | ~80 |
| `src/composables/useImport.js` | 【拆】5 个导入：HTML / CSV / Pocket / JSON / 浏览器（+ `fetchMissingMetadata`、`runConcurrent`） | ~145 |
| `src/composables/useExport.js` | 【拆】5 个导出：HTML / 网页 / JSON / Markdown / **导出当前分类**（`io:exportCategory`） | ~90 |
| `src/composables/useValidation.js` | 【拆】`validateAll()` + 单卡 `validateOne()` | ~75 |
| `src/composables/useAutoCategorize.js` | 【拆】`autoClassify()`（含 `classify:apply` + 快照保护） | ~45 |
| `src/composables/useDedupe.js` | 【拆】`scanDuplicates()` + `confirmDedup()`（去重计算 + 预览弹窗） | ~70 |
| `src/composables/useKeyboardShortcuts.js` | 【拆】快捷键**注册表** + 单一 `onKeydown` 分发（含 F11/Ctrl+Shift+F、Ctrl+Shift+K、Ctrl+Z、Ctrl+B、删除键、数字键分类） | ~110 |
| `src/composables/useGridNavigation.js` | 【新】方向键导航：索引**当前页数组**、翻页重置 0、边界自动翻页（P0-12） | ~70 |
| `src/composables/useSpotlight.js` | 【拆】Spotlight 搜索评分 + 打开/关闭/键盘（保留独立全屏面板，不入 overlay 栈） | ~95 |
| `src/composables/useHoverPreview.js` | 【拆】悬停预览 + WebPreview 面板 + 多标签预览 Tab | ~105 |
| `src/composables/useDragDrop.js` | 【拆】书签/分类拖拽：列表 dragover/drop/dragleave + 落到分类树 + URL 拖入新增 | ~115 |
| `src/composables/useContextMenu.js` | 【拆】书签右键菜单 + 空白右键菜单：状态、菜单项构造、快速分类 | ~120 |
| `src/composables/useBookmarkActions.js` | 【新】复制 URL/标题/Markdown、新窗口打开、二维码、快速备注（供菜单与卡片共用） | ~85 |

> **偏离 PRD 的两处调整（需知会产品经理）**
> 1. PRD 4.2 建议 `useImportExport.js` 单文件。实测 5 个 import（各 ~25 行）+ 5 个 export（各 ~12 行）≈ 230 行，**必然突破「每个 composable ≤150 行」上限**。故拆为 `useImport.js` / `useExport.js`。
> 2. PRD 未列 `useGridNavigation` / `useBookmarkActions` / `useSmartFolder`。前两者是为满足 P0-12 与「composable ≤150 行」而新增；`useSmartFolder` 是 P0-10 的必然产物。

#### utils（1）

| 路径 | 职责 | 行数 |
| --- | --- | --- |
| `src/utils/paneFilter.js` | 【新】纯函数：`SORT_FIELDS` / `DEFAULT_SORT_ORDER` / `STATUS_ORDER` / `matchesQuery()` / `sortBookmarks()` / `computePane()`。**无 Pinia 依赖，可单测** | ~120 |

### 2.2 修改文件（12 个）

| 路径 | 改动要点 | 行数（改后） |
| --- | --- | --- |
| `src/App.vue` | 挂载 `TopNavBar`（44px，`shrink-0`）；根容器改 `h-screen flex flex-col`；`router-view` 包一层 `flex-1 min-h-0`；保留 toast 与批处理进度卡 | ~130 |
| `src/style.css` | 新增 `--status-*` 四组 + `.chip-ok/.chip-warn/.chip-danger/.chip-info` + `.badge`；新增 `html.focus-mode` 规则（隐藏 sidebar 与 `.pane-toolbar-secondary`、放大 `--card-min-w`）；新增 `--pane-left` 兜底 | ~200 |
| `src/stores/bookmarks.js` | ① `leftPane/rightPane` 增加 `searchQuery`；② 新增 `filteredLeft/filteredRight` 双 computed + `filteredFor/groupsFor/pagedFor/pageInfoFor`；③ `setPaneSort(side, field, order?)` 改签名 + 白名单；④ `leftPage/rightPage` 分页；⑤ 新增 `paneToggle(side,id)`；⑥ `filteredFor` 感知 `smart:` 前缀 | ~700 |
| `src/stores/viewState.js` | `setLeftPaneWidth` clamp 改 `0.25~0.75`；新增 `paneLayout:{left,right}`（显示方式持久化）+ `setPaneLayout()`；新增 `focusMode` 持久化（可选） | ~180 |
| `src/components/OrganizerPane.vue` | **重写**：容器 + 状态装配（删除自算 `filteredBookmarks`），把顶栏/列表/底栏拆给子组件 | ≤300 |
| `src/components/BookmarkCard.vue` | 新增 `layout` prop（信息密度）；新增 `click/toggle/pin` emit；`emit('quickNote')` → `emit('quick-note')`；令牌化（0 色阶类） | ~420 |
| `src/components/Sidebar.vue` | 改为 `SIDEBAR_ITEMS` 配置数组驱动（消除 6 段重复模板）；6 入口全部接线；回收站/归档加数量徽章；`.glass` + `.menu-item` | ~95 |
| `src/components/PaneSplitter.vue` | 启用（替换 HomeView 里写死的 `1fr 6px 1fr`）；clamp `0.25~0.75`；令牌化（去 `bg-slate-*`） | ~55 |
| `src/components/ContextMenu.vue` | 令牌化（去 `bg-white/dark:bg-slate-800` 等）；支持 `danger` 项样式用 `.menu-item-danger` | ~110 |
| `src/views/HomeView.vue` | **重写**：仅保留布局编排 + 事件接线 + composables 装配 | ≤400 |
| `src/views/CategorizeView.vue` | 根容器 `h-screen` → `h-full`（为 TopNavBar 让位）；Sidebar 事件对齐新契约 | ~850 |
| `src/views/StatsView.vue` | 根容器 `h-screen` → `h-full`；令牌化 | ~295 |

### 2.3 测试（P2-05，2 个）

| 路径 | 职责 |
| --- | --- |
| `test/paneFilter.spec.js` | `computePane` 的筛选/搜索/排序/置顶；`SORT_FIELDS` 全覆盖 |
| `test/bookmarksPane.spec.js` | `filteredFor(side)` 左右窗互不干扰、`setPaneSort` 方向翻转与白名单、`smartFolderResults` |

### 2.4 行数硬约束校验表

| 约束 | 目标 | 设计值 | 结论 |
| --- | --- | --- | --- |
| `views/HomeView.vue` | ≤ 400 | ~360（模板 ~90 + script ~230 + style ~40） | ✅ |
| `components/OrganizerPane.vue` | ≤ 300 | ~270（模板 ~95 + script ~175） | ✅ |
| 每个 composable | ≤ 150 | 最大 `useImport.js` 145 | ✅ |
| `BookmarkCard` 模板出现次数 | 1 | 1（在 `BookmarkGrid.vue` 内） | ✅ |
| HomeView 模板 `<teleport>` 数量 | ≤ 1 | 0（全部收敛到 `OverlayHost`） | ✅ |
| 主包体积 | ≤ 320 KB | 预估 ~305 KB（新增约 15 KB 组件代码，删除重复渲染） | ✅ |

---

## 3. 数据结构与接口

### 3.1 核心类型定义（TS-like）

```ts
// ---------- 书签（存量，不改） ----------
interface Bookmark {
  id: string
  url: string
  title?: string
  description?: string
  notes?: string
  favicon?: string
  categoryId?: string | null
  manualCategoryId?: string | null
  manualSet?: boolean
  tags?: string[]
  status?: 'ok' | 'warn' | 'dead' | 'redirect' | 'unknown'
  statusCheckedAt?: number
  readStatus?: 'unread' | 'reading' | 'done'
  geo?: { country?, region?, city?, isp?, error? }
  pinned?: boolean
  order?: number
  openCount?: number
  lastOpenedAt?: number
  addedAt?: number
  updatedAt?: number
  recycled?: boolean
  archived?: boolean
}

// ---------- 分栏状态（★ 本次核心变更） ----------
interface PaneState {
  searchQuery: string      // 【新增】原 OrganizerPane 用未声明的 pane.search，本次正式声明
  statusFilter: 'all' | 'ok' | 'warn' | 'dead' | 'redirect' | 'unknown'
  readFilter: '' | 'unread' | 'reading' | 'done'
  tagFilter: string        // 【新增】原在 OrganizerPane 里 if(undefined) 动态补，本次正式声明
  sortBy: 'title' | 'addedAt' | 'status' | 'url' | 'frequency' | 'custom'
  sortOrder: 'asc' | 'desc'
  page: number             // 【新增】P2-01 分页按窗隔离（提前完成）
}
type Side = 'left' | 'right'

// ---------- 分组视图 ----------
interface PaneGroup { key: string; label: string; items: Bookmark[] }
interface PageInfo { page: number; totalPages: number; total: number; pageSize: number }

// ---------- 浮层栈 ----------
interface OverlayItem { id: number; name: string; props: Record<string, any>; closable: boolean }
type OverlayName =
  | 'credential' | 'cookie' | 'plugin' | 'snapshot' | 'geo' | 'categoryManager'
  | 'detail' | 'qr' | 'tagManager' | 'newFolder' | 'dedupe' | 'importResult'
  | 'quickAdd' | 'smartFolder' | 'result' | 'confirm' | 'prompt' | 'shortcutHelp'
```

### 3.2 `stores/bookmarks.js` 增量 API

```ts
// ---- 状态 ----
leftPane: PaneState    // 含 searchQuery / tagFilter / page
rightPane: PaneState
leftPage: number       // 也可直接放进 pane.page；此处 pane.page 为唯一来源
rightPage: number
// 保留（不删除）：searchQuery / statusFilter / tagFilter / readFilter / sortBy / sortOrder
//   → 仅供 Spotlight、StatsView、回收站/归档旧视图使用，禁止在分栏渲染链路读取

// ---- 计算属性 ----
filtered: ComputedRef<Bookmark[] | { grouped: true; groups }>   // 保留，分栏不再使用
filteredFor(side: Side): Bookmark[]                             // ★ 筛选+排序后的扁平数组
groupsFor(side: Side): PaneGroup[]                              // ★ 分组视图
pagedFor(side: Side): Bookmark[]                                // ★ 当前页切片
pageInfoFor(side: Side): PageInfo                               // ★ { page, totalPages, total, pageSize }
filteredLeft: ComputedRef<Bookmark[]>                           // 内部实现（不导出到模板也可）
filteredRight: ComputedRef<Bookmark[]>

// ---- 动作 ----
getPane(side: Side): PaneState
setPaneSort(side: Side, field: string, order?: 'asc' | 'desc'): void   // ★ 签名变更
setPanePage(side: Side, page: number): void                            // ★ 新增
resetPaneFilters(side: Side): void                                     // ★ 新增（P2-02 预留）
// 复用存量（不重写）：
paneSize(side) / paneHas(side,id) / paneAdd(side,id) / paneDelete(side,id)
paneClear(side) / paneSelectAll(side, ids) / paneSet(side)
paneToggle(side, id): void                                             // ★ 新增薄封装（toggleSelect 的按窗版）
smartFolderResults(folderId): Bookmark[]                               // 存量，不动
```

#### `setPaneSort(side, field, order?)` 最终签名与语义

```js
const SORT_FIELDS = ['title', 'addedAt', 'status', 'url', 'frequency', 'custom']
const DEFAULT_SORT_ORDER = { title: 'asc', url: 'asc', custom: 'asc', addedAt: 'desc', status: 'desc', frequency: 'desc' }

function setPaneSort(side, field, order) {
  const pane = getPane(side)
  if (!SORT_FIELDS.includes(field)) field = 'addedAt'          // 白名单校验，杜绝 'title-desc' / 'manual' 污染
  if (order === 'asc' || order === 'desc') {                    // 显式指定方向：直接写入，不翻转
    pane.sortBy = field
    pane.sortOrder = order
    return
  }
  if (pane.sortBy === field) {                                  // 同字段：翻转
    pane.sortOrder = pane.sortOrder === 'asc' ? 'desc' : 'asc'
  } else {                                                      // 换字段：用该字段的默认方向
    pane.sortBy = field
    pane.sortOrder = DEFAULT_SORT_ORDER[field] || 'desc'
  }
}
```

> **UI 值映射（写在 `PaneToolbar.vue`）**：下拉 option 值一律用 `SORT_FIELDS`；原「📌 手动」的 `manual` 映射为内部值 `custom`。**代码库中不得再出现字符串 `manual` 作为排序值。**

### 3.3 `useOverlay` API

```ts
// src/composables/useOverlay.js —— stack 定义在模块作用域（单例）
export function useOverlay() {
  return {
    stack: Ref<OverlayItem[]>,        // 只读消费（OverlayHost 用）
    top: ComputedRef<OverlayItem | null>,

    /** 打开浮层；返回本次打开的 id（可用于精确关闭） */
    open(name: OverlayName, props?: Record<string, any>, opts?: { closable?: boolean }): number

    /** 按 id 关闭 */
    close(id: number): void

    /** 关闭栈顶（ESC / 遮罩点击） */
    closeTop(): void

    /** 按 name 关闭（存在多个时关最上层那个） */
    closeByName(name: OverlayName): void

    /** 是否有该 name 的浮层打开 */
    isOpen(name: OverlayName): boolean

    /** 关闭全部 */
    closeAll(): void
  }
}
```

**使用约定**

```js
const overlay = useOverlay()
overlay.open('snapshot')                      // 侧栏「快照」
overlay.open('detail', { bookmarkId: b.id })  // 详情面板
overlay.open('confirm', {
  title: '清空回收站', message: '...', danger: true,
  onConfirm: () => doEmpty()                  // 通过 props 传回调，避免全局事件总线
})
const id = overlay.open('prompt', { title: '合并标签', label: '目标标签名', onSubmit: (v) => mergeTo(v) })
```

> `onConfirm` / `onSubmit` / `onCancel` 作为 **props 传入**，组件 `emit('confirm')` 时由 `OverlayHost` 统一调用 `props.onConfirm?.()` 后再关闭。这样无需事件总线，`useContextMenu` / `useDedupe` 等 composable 可直接开弹窗。

### 3.4 `cardHandlers` 事件对象契约

**绑定方式**（`BookmarkGrid.vue`，全项目唯一一处）：

```html
<div :class="LAYOUT[layout]">
  <BookmarkCard
    v-for="b in items" :key="b.id"
    :bm="b"
    :layout="layout"
    :selected="selectedIds.has(b.id)"
    :focused="focusedIndex === idx"
    v-on="cardHandlers"
  />
</div>
```

**契约（key 用 camelCase，emit 名统一 kebab-case）**

| handler key | 触发的 emit | 载荷 | 处理 |
| --- | --- | --- | --- |
| `open` | `open` | `Bookmark` | 打开详情面板 `overlay.open('detail', {bookmarkId})` |
| `click` | `click` | `{ bm, ctrl, shift, meta }` | **P1-06 新增**：Ctrl 加选 / Shift 范围选 / 普通点击打开详情 |
| `toggle` | `toggle` | `id` | **P1-06 新增**：卡片勾选框，`bm.paneToggle(side, id)` |
| `pin` | `pin` | `id` | **新增**：置顶（原 BookmarkCard 内部直调 `bmStore.togglePin`，改为 emit 由父层处理） |
| `context` | `context` | `(Bookmark, MouseEvent)` | 打开书签右键菜单 |
| `hover` / `leave` | `hover` / `leave` | `Bookmark` | 悬停预览 |
| `edit` | `edit` | `Bookmark` | 打开 `EditModal` |
| `validate` | `validate` | `Bookmark` | 单卡校验 |
| `geo` | `geo` | `Bookmark` | `overlay.open('geo', {bookmark})` |
| `archive` / `unarchive` / `restore` | 同名 | `Bookmark` | 归档 / 取消归档 / 还原 |
| `delete` | `delete` | `Bookmark` | `overlay.open('confirm')` 后删除 |
| `quickNote` | `quick-note` | `{ id, notes }` | `bm.update(id, { notes })` |
| `reorder` | `reorder` | `{ dragId, dropId, position }` | 窗内重排 → `bm.reorder()` |

> **⚠ emit 命名红线（务必遵守）**
> Vue 3 的 `emit(name)` 查找 handler 时会同时尝试 `on<Name>` 与 `on<Camelize(Name)>`。因此：
> - **emit 名统一 kebab-case**（如 `'quick-note'`）—— 这样 `@quick-note`、`@quickNote`、`v-on="{'quick-note'}"`、`v-on="{quickNote}"` **四种写法都能匹配**。
> - **cardHandlers 的 key 用 camelCase**（`{ quickNote: fn }` → 生成 `onQuickNote` → 被 `emit('quick-note')` 的 camelize 分支命中）✅
> - 反过来若 emit 用 `quickNote` 而 key 用 `'quick-note'`，则生成 `onQuick-note` **匹配失败**。
>
> 唯一需要改动的历史代码：`BookmarkCard.vue` 的 `emit('quickNote', ...)` → `emit('quick-note', ...)`，以及 `defineEmits` 数组内 `'quickNote'` → `'quick-note'`。

### 3.5 各新组件 props / emits 契约

```ts
// ---- shell/TopNavBar.vue ----
// props: 无 | emits: 无（内部 useRouter/useRoute/useOverlay）
// 内部：NAV_ITEMS = [{ to:'/', label:'主页', icon:'🏠' }, {to:'/categorize',...}, {to:'/stats',...}, {to:'/settings',...}]
// 激活态：:class="{ 'chip-accent': route.name === item.name }"

// ---- shell/OverlayHost.vue ----
// props: 无 | emits: 无（内部 useOverlay + overlayRegistry）

// ---- home/PaneContainer.vue ----
props: { validateRunning: Boolean, previewRunning: Boolean, previewCacheMb: Number, searchHistory: Array }
emits: ['card', 'pane-action', 'export-action', 'manage-categories', 'open-env-manager', 'surface-menu']
// 内部：grid-template-columns = `calc(var(--pane-left) * 100%) 6px 1fr`；<PaneSplitter v-model="ratio">

// ---- home/BulkActionBar.vue ----
props: { side: String, count: Number, categories: Array }
emits: ['action', 'clear']     // action: 'move'|'tag'|'refresh-favicon'|'delete'|'select-all'

// ---- home/DetailPanel.vue ----
props: { bookmarkId: String }
emits: ['close', 'edit', 'open', 'copy-url', 'delete']
// 内部：computed(() => bm.getById(props.bookmarkId))

// ---- home/SmartFolderMenu.vue ----
props: { side: String }
emits: ['apply', 'remove', 'save']   // apply(id) → viewState.selectRight('smart:'+id)

// ---- pane/PaneToolbar.vue ----
props: { side: String, categoryNode: Object|null, running: Object, previewCacheMb: Number|null, searchHistory: Array }
emits: ['action', 'export', 'manage-categories', 'open-env-manager', 'new-folder', 'save-smart-folder', 'apply-smart-folder']
// 内部直接 useBookmarksStore().getPane(side)，不通过 props 传 pane（减少 plumbing）

// ---- pane/ToolbarMenuButton.vue ----
props: { label: String, icon: String, items: Array<{id,icon,label,danger?,disabled?}>, align: 'left'|'right' }
emits: ['select']

// ---- pane/BookmarkGrid.vue ----
props: { items: Array, layout: String, selectedIds: Set, focusedIndex: Number, side: String }
emits: ['open','click','toggle','pin','context','hover','leave','edit','validate','geo',
        'archive','unarchive','restore','delete','reorder','quick-note']

// ---- pane/PaneStatusBar.vue ----
props: { total: Number, page: Number, totalPages: Number }
emits: ['update:page']

// ---- pane/PaneEmptyState.vue ----
props: { state: 'empty'|'no-result'|'loading', side: String }
emits: ['action']     // 'import' | 'clear-filters' | 'add'

// ---- components/Sidebar.vue（改造后）----
props: { collapsed: Boolean, counts: { recycled: Number, archived: Number } }
emits: ['update:collapsed', 'action']   // action(key): 'credentials'|'cookies'|'plugins'|'snapshots'|'recycle'|'archive'|'new-folder'

// ---- dialogs/ConfirmDialog.vue ----
props: { title: String, message: String, confirmText: String, cancelText: String, danger: Boolean }
emits: ['confirm', 'cancel']

// ---- dialogs/PromptDialog.vue ----
props: { title: String, label: String, placeholder: String, defaultValue: String }
emits: ['submit', 'cancel']
```

### 3.6 Mermaid 类图

```mermaid
classDiagram
    class Bookmark {
        +string id
        +string url
        +string title
        +string categoryId
        +string[] tags
        +string status
        +boolean pinned
    }

    class PaneState {
        +string searchQuery
        +string statusFilter
        +string readFilter
        +string tagFilter
        +string sortBy
        +string sortOrder
        +number page
    }

    class paneFilter {
        <<utility>>
        +SORT_FIELDS string[]
        +DEFAULT_SORT_ORDER map
        +STATUS_ORDER map
        +matchesQuery(b, q) boolean
        +sortBookmarks(list, sortBy, sortOrder) Bookmark[]
        +computePane(ctx) Bookmark[]
    }

    class useBookmarksStore {
        +Bookmark[] bookmarks
        +PaneState leftPane
        +PaneState rightPane
        +filteredFor(side) Bookmark[]
        +groupsFor(side) PaneGroup[]
        +pagedFor(side) Bookmark[]
        +pageInfoFor(side) PageInfo
        +getPane(side) PaneState
        +setPaneSort(side, field, order) void
        +setPanePage(side, page) void
        +paneToggle(side, id) void
        +paneSize(side) number
        +paneAdd(side, id) void
        +paneClear(side) void
        +paneSelectAll(side, ids) void
        +smartFolderResults(id) Bookmark[]
    }

    class useViewStateStore {
        +organizer ref
        +selectLeft(key) void
        +selectRight(key) void
        +setLeftPaneWidth(ratio) void
        +setPaneLayout(side, mode) void
        +syncToSettings() void
    }

    class useSettingsStore {
        +settings ref
        +smartFolders SmartFolder[]
        +organizer object
        +save(patch) Promise
    }

    class useOverlay {
        <<composable>>
        +OverlayItem[] stack
        +open(name, props) number
        +close(id) void
        +closeTop() void
        +closeByName(name) void
        +isOpen(name) boolean
    }

    class overlayRegistry {
        <<module>>
        +resolve(name) Component
    }

    class OverlayHost {
        +render stack
        +onEsc() void
    }

    class App {
        +TopNavBar
        +router-view
        +toast
    }

    class TopNavBar {
        +NAV_ITEMS
        +openSpotlight() void
    }

    class HomeView {
        +Sidebar
        +PaneContainer
        +BulkActionBar
        +OverlayHost
    }

    class PaneContainer {
        +OrganizerPane left
        +PaneSplitter
        +OrganizerPane right
    }

    class OrganizerPane {
        +string side
        +PaneToolbar
        +CategoryTree
        +BookmarkGrid
        +PaneStatusBar
    }

    class PaneToolbar {
        +string side
        +ToolbarMenuButton x4
    }

    class BookmarkGrid {
        +Bookmark[] items
        +string layout
        +cardHandlers map
    }

    class BookmarkCard {
        +Bookmark bm
        +string layout
        +boolean selected
        +boolean focused
    }

    class SmartFolderMenu {
        +string side
        +apply(id) void
    }

    class useSmartFolder {
        <<composable>>
        +save(side, name) Promise
        +apply(side, id) void
        +remove(id) Promise
    }

    App *-- TopNavBar
    App *-- OverlayHost
    App o-- HomeView : router-view
    HomeView *-- PaneContainer
    HomeView *-- BulkActionBar
    HomeView *-- Sidebar
    HomeView ..> useImport : uses
    HomeView ..> useExport : uses
    HomeView ..> useValidation : uses
    HomeView ..> useAutoCategorize : uses
    HomeView ..> useDedupe : uses
    HomeView ..> useKeyboardShortcuts : uses
    HomeView ..> useGridNavigation : uses
    HomeView ..> useSpotlight : uses
    HomeView ..> useHoverPreview : uses
    HomeView ..> useDragDrop : uses
    HomeView ..> useContextMenu : uses
    HomeView ..> useOverlay : uses
    PaneContainer *-- OrganizerPane : left
    PaneContainer *-- OrganizerPane : right
    OrganizerPane *-- PaneToolbar
    OrganizerPane *-- BookmarkGrid
    OrganizerPane *-- PaneStatusBar
    PaneToolbar *-- ToolbarMenuButton
    PaneToolbar *-- SmartFolderMenu
    BookmarkGrid *-- BookmarkCard : renders once
    BookmarkGrid ..> useBookmarksStore : filteredFor
    BookmarkGrid ..> useBookmarksStore : pagedFor
    useBookmarksStore ..> paneFilter : computePane
    useBookmarksStore ..> useViewStateStore : selectedKey
    useBookmarksStore ..> useSettingsStore : smartFolders
    useViewStateStore ..> useSettingsStore : syncToSettings
    useBookmarksStore *-- PaneState : leftPane
    useBookmarksStore *-- PaneState : rightPane
    useBookmarksStore o-- Bookmark
    useOverlay ..> overlayRegistry : resolve
    OverlayHost ..> useOverlay : stack
    OverlayHost ..> overlayRegistry : resolve
    useSmartFolder ..> useSettingsStore : save
    useSmartFolder ..> useViewStateStore : selectRight
    SmartFolderMenu ..> useSmartFolder : uses
```

---

## 4. 程序调用流程（时序图）

### 4.1 ① 分栏搜索 / 筛选从输入到渲染的完整链路

```mermaid
sequenceDiagram
    actor U as 用户
    participant PT as PaneToolbar(side=left)
    participant OP as OrganizerPane(left)
    participant ST as useBookmarksStore
    participant VS as useViewStateStore
    participant PF as paneFilter.js
    participant BG as BookmarkGrid
    participant BC as BookmarkCard

    U->>PT: 在左窗搜索框输入 "git"
    PT->>ST: getPane('left') → pane (reactive)
    PT->>ST: pane.searchQuery = 'git'  (v-model 直写)
    Note over ST: leftPane 是 reactive，属性写入触发依赖

    ST->>ST: filteredLeft (computed) 失效
    ST->>VS: organizer.leftSelectedKey (读分类范围)
    alt key 以 'smart:' 开头
        ST->>ST: base = smartFolderResults(id)
    else 普通分类
        ST->>ST: base = 分类树 descendantIds 过滤
    end
    ST->>PF: computePane({ bookmarks: base, pane, ... })
    PF->>PF: statusFilter → readFilter → tagFilter → searchQuery
    PF->>PF: sortBookmarks(list, pane.sortBy, pane.sortOrder)
    Note over PF: pinned 书签始终前置；sortBy 走 SORT_FIELDS 白名单
    PF-->>ST: Bookmark[] (已筛选+排序)

    ST->>ST: 按 pane.page 切片 → pagedFor('left')
    OP->>ST: filteredFor('left') / pagedFor('left') / pageInfoFor('left')
    Note over OP: OrganizerPane 不再自算 filteredBookmarks（已删除）
    OP->>BG: :items="pagedFor('left')" :layout="layout" :selected-ids="paneSet('left')"
    BG->>BC: v-for 渲染（全项目唯一渲染点）
    BC-->>U: 左窗列表更新

    Note over ST: rightPane 未被触碰 → filteredRight 命中缓存 → 右窗零重算

    U->>PT: 点击排序下拉选「标题」
    PT->>ST: setPaneSort('left', 'title')
    ST->>ST: 白名单校验 → sortBy='title' sortOrder='asc'(默认方向)
    ST-->>BG: 重新切片 → 左窗重排
    U->>PT: 再次点击「标题」
    PT->>ST: setPaneSort('left', 'title')
    ST->>ST: 同字段 → sortOrder 翻转 asc↔desc
    ST-->>BG: 左窗反向重排（右窗不变）
```

### 4.2 ② 侧边栏入口 → OverlayHost → 面板打开

```mermaid
sequenceDiagram
    actor U as 用户
    participant SB as Sidebar
    participant HV as HomeView
    participant UO as useOverlay (模块单例)
    participant OH as OverlayHost
    participant REG as overlayRegistry
    participant SP as SnapshotPanel

    U->>SB: 点击「📸 快照」
    SB->>HV: emit('action', 'snapshots')
    HV->>HV: onSidebarAction(key) 查 SIDEBAR_ACTIONS 表
    Note over HV: 原 onSidebarOpenSnapshots 的 toast 已删除
    HV->>UO: open('snapshot')
    UO->>UO: stack.push({ id: ++seed, name:'snapshot', props:{}, closable:true })
    UO-->>HV: 返回 id

    UO-->>OH: stack 变更（响应式）
    OH->>REG: resolve('snapshot')
    REG-->>OH: { component: SnapshotPanel, type: 'modal' }
    OH->>OH: zIndex = 400 + index * 10
    OH->>SP: <component :is="SnapshotPanel" :model-value="true" @update:model-value="close(id)">
    Note over OH,SP: 存量 v-model 面板无需改一行代码
    SP-->>U: 快照面板展示（可回滚）

    U->>OH: 按下 ESC
    OH->>UO: closeTop()
    UO->>UO: stack.pop()
    UO-->>OH: stack 变更
    OH->>SP: 卸载（@update:model-value 不需要触发，直接移除）
    OH-->>U: 仅关闭最上层，下层浮层保留

    U->>SB: 点击「🍪 Cookie」→ open('cookie') → CookiePanel
    U->>SB: 点击「🧩 插件」→ open('plugin') → PluginManager
    U->>SB: 点击「🔑 凭证」→ open('credential') → CredentialPanel
    Note over SB,HV: 6 入口全部由 SIDEBAR_ITEMS 配置驱动，无 toast 残留
```

### 4.3 ③ 智能文件夹保存 → 应用

```mermaid
sequenceDiagram
    actor U as 用户
    participant SM as SmartFolderMenu(right)
    participant US as useSmartFolder
    participant ST as useBookmarksStore
    participant SS as useSettingsStore
    participant UO as useOverlay
    participant SD as SmartFolderDialog
    participant VS as useViewStateStore
    participant BG as BookmarkGrid(right)

    rect rgb(240, 248, 255)
    Note over U,SD: 【阶段一】保存
    U->>SM: 点「📌 智能夹▾」→「保存当前筛选为智能文件夹」
    SM->>US: openSaveDialog('right')
    US->>UO: open('smartFolder', { side:'right', summary })
    UO-->>SD: 挂载弹窗（props.side='right'）
    US->>ST: getPane('right') 读取当前窗筛选条件
    ST-->>US: { searchQuery, statusFilter, readFilter, tagFilter }
    US-->>SD: 条件摘要展示（替代原读全局 bm.searchQuery）
    U->>SD: 输入名称「GitHub 相关」→ 点保存
    SD->>US: emit('submit', name)
    US->>SS: save({ smartFolders: [...old, { id:'sf-'+Date.now(), name, ...pane }] })
    SS->>SS: deep watch 防抖 200ms → settings:save 落盘
    US->>UO: close(smartFolderId)
    US-->>U: toast「智能文件夹已保存」
    end

    rect rgb(245, 255, 245)
    Note over U,BG: 【阶段二】应用
    U->>SM: 点「📌 智能夹▾」→ 选中「GitHub 相关」
    SM->>US: apply('right', 'sf-1712...')
    US->>VS: selectRight('smart:sf-1712...')
    VS->>VS: organizer.rightSelectedKey = 'smart:sf-...'
    VS->>SS: syncToSettings() → settings.organizer 落盘（重启保持）

    VS-->>ST: filteredRight (computed) 依赖变更
    ST->>ST: 识别 'smart:' 前缀
    ST->>ST: base = smartFolderResults('sf-1712...')
    ST->>ST: computePane(base, rightPane) → 叠加当前窗筛选
    ST-->>BG: pagedFor('right')
    BG-->>U: 右窗渲染智能文件夹结果集

    Note over US,SS: 在设置页删除 → settings.smartFolders 变更 → SmartFolderMenu 计算属性自动同步消失
    end
```

---

## 5. 任务列表（按实现顺序）

> **执行约定**
> - 严格按 T01 → T05 顺序执行，每个任务完成后必须 `npx vite build` 通过再进入下一个。
> - 所有任务均在本仓库内完成，不新增生产依赖。
> - 「验收标准」是可 grep / 可点击的客观判据，不接受「看起来正常」。

### T01　项目基础设施：设计令牌 + 全站导航 + 浮层调度器

- **依赖**：无
- **优先级**：P0
- **覆盖需求**：P0-01（导航条）、P0-06（面板容器就绪）、P0-07（统一浮层）、P1-09（语义色令牌）、P0-13（令牌基座）
- **文件清单**（16 个）

| 文件 | 类型 | 要点 |
| --- | --- | --- |
| `src/App.vue` | 改 | 根容器 `h-screen flex flex-col`；顶部 `<TopNavBar class="shrink-0">`；`<div class="flex-1 min-h-0"><router-view/></div>`；底部挂 `<OverlayHost/>`；保留 toast 与进度卡 |
| `src/style.css` | 改 | 追加 `--status-ok/warn/dead/unknown` 及 `-bg` 变体；`.chip-ok/.chip-warn/.chip-danger/.chip-info`；`.badge`；`html.focus-mode { --card-min-w: 220px }` + `html.focus-mode .app-sidebar, html.focus-mode .pane-toolbar-secondary { display:none }`；`--pane-left: 0.5` 兜底 |
| `src/components/shell/TopNavBar.vue` | 新 | 4 个 `router-link`，激活态 `.chip-accent`，右侧 Spotlight 按钮（`.icon-button`，Ctrl+Shift+K），专注模式退出按钮（常驻可见 `.btn-ghost`） |
| `src/composables/useOverlay.js` | 新 | **stack 定义在模块作用域**；`open/close/closeTop/closeByName/isOpen/closeAll/top` |
| `src/composables/overlayRegistry.js` | 新 | name → `{ component, type }` 映射（见 1.3 表） |
| `src/components/shell/OverlayHost.vue` | 新 | 单一 `<teleport to="body">`；`<component :is>`；z-index `400+i*10`；capture 阶段 ESC → `closeTop()`；modal 加遮罩、`drawer` 不加 |
| `src/components/dialogs/PromptDialog.vue` | 新 | 替代 `window.prompt` |
| `src/components/dialogs/ConfirmDialog.vue` | 新 | 替代 `window.confirm`，支持 `danger` |
| `src/components/dialogs/QuickAddDialog.vue` | 拆 | 从 HomeView 514-527 行搬移 |
| `src/components/dialogs/SmartFolderDialog.vue` | 拆 | 从 HomeView 529-550 行搬移（条件摘要改为 props 传入） |
| `src/components/dialogs/QrDialog.vue` | 拆 | 从 HomeView 316-331 行搬移 |
| `src/components/dialogs/TagManagerDialog.vue` | 拆 | 从 HomeView 392-416 行搬移 |
| `src/components/dialogs/FolderNameDialog.vue` | 拆 | 从 HomeView 428-440 行搬移 |
| `src/components/dialogs/DedupePreviewDialog.vue` | 拆 | 从 HomeView 454-484 行搬移 |
| `src/components/dialogs/ImportResultDialog.vue` | 拆 | 从 HomeView 489-512 行搬移 |
| `src/components/ResultDialog.vue` | 改 | 令牌化（去 `text-slate-*`）；`v-model` 契约不变 |

- **验收标准**
  1. `npx vite build` 退出码 0。
  2. 冷启动后不修改 URL，仅点击 TopNavBar 即可进入 `/`、`/categorize`、`/stats`、`/settings` 四个页面并能互相跳转返回；当前路由项高亮。
  3. `grep -rn "teleport to=\"body\"" src/` 结果中，`views/` 下为 **0**，`OverlayHost.vue` 为 1（另允许 `ResultDialog.vue` 保留 1 个，视接入方式而定）。
  4. 在任意页面连续 `useOverlay().open('confirm')` 两次 → 两个浮层按栈顺序叠放，按一次 ESC 只关闭最上层。
  5. `src/components/dialogs/` 下 9 个组件均只依赖 props/emits，不直接引用 `useBookmarksStore`（二维码与标签管理除外，允许只读）。

---

### T02　数据层：按窗过滤 / 排序 / 分页重构

- **依赖**：T01
- **优先级**：P0
- **覆盖需求**：P0-02、P0-03、P0-04、P0-05、P0-12（数据侧）、P2-01（提前完成）
- **文件清单**（4 个）

| 文件 | 类型 | 要点 |
| --- | --- | --- |
| `src/utils/paneFilter.js` | 新 | 纯函数：`SORT_FIELDS`、`DEFAULT_SORT_ORDER`、`STATUS_ORDER`、`matchesQuery`、`sortBookmarks`、`computePane`。**零 Pinia 依赖** |
| `src/stores/bookmarks.js` | 改 | ① `leftPane/rightPane` 增 `searchQuery`、`tagFilter`、`page`；② `filteredLeft/filteredRight` 双 computed（方案 C）；③ `filteredFor/groupsFor/pagedFor/pageInfoFor`；④ `setPaneSort(side, field, order?)` 加白名单与显式 order；⑤ `setPanePage/resetPaneFilters`；⑥ `paneToggle`；⑦ `filteredFor` 感知 `smart:` 前缀；⑧ **保留** `filtered/flatFiltered/paginatedFiltered` 供旧视图与 Spotlight |
| `src/stores/viewState.js` | 改 | `setLeftPaneWidth` clamp 改 `0.25~0.75`；新增 `paneLayout:{left:'detail',right:'detail'}` + `setPaneLayout(side, mode)` 走 `syncToSettings()` 落盘 |
| `src/components/PaneSplitter.vue` | 改 | clamp 改 `0.25~0.75`；令牌化（去 `bg-slate-300/40 dark:bg-slate-600/40` → `bg-[var(--stroke-strong)]`） |

- **验收标准**
  1. 左窗输入 `abc`，`filteredFor('left').length` 变化，`filteredFor('right')` **引用与内容均不变**（用 `===` 断言）。
  2. 左右窗分别设 `statusFilter=dead` / `ok`，两窗结果互不干扰。
  3. `setPaneSort('left','title')` 后按 `localeCompare(zh-CN)` 升序；再调一次变降序；`setPaneSort('left','title','desc')` 幂等。
  4. `setPaneSort('left','title-desc')` / `setPaneSort('left','manual')` → 被白名单拦截，`pane.sortBy` 保持合法值；`grep -rn "'manual'" src/` 除 UI 文案外为 0。
  5. 左窗翻到第 3 页，右窗 `pageInfoFor('right').page` 仍为 1（P2-01）。
  6. `viewState.selectRight('smart:'+id)` 后 `filteredFor('right')` 返回 `smartFolderResults(id)` 的子集。
  7. `npx vite build` 通过。

---

### T03　OrganizerPane 拆分 + 唯一渲染器 + 智能文件夹入口

- **依赖**：T01、T02
- **优先级**：P0
- **覆盖需求**：P0-03（UI 接线）、P0-05、P0-10（入口）、P0-11（导出分类）、P1-02、P1-03、P1-04、P1-06、P1-07
- **文件清单**（11 个）

| 文件 | 类型 | 要点 |
| --- | --- | --- |
| `src/components/OrganizerPane.vue` | 改（重写） | 容器 + 状态装配；**删除**自算 `filteredBookmarks`；改为消费 `bm.filteredFor(side)`；保留分类树、拖拽、右键菜单；**文件 ≤300 行** |
| `src/components/pane/PaneToolbar.vue` | 新 | 两行顶栏；排序改为「字段下拉（`SORT_FIELDS`）+ 方向切换按钮」；搜索框 `v-model="pane.searchQuery"`；`manual`→`custom` 映射；令牌化 |
| `src/components/pane/ToolbarMenuButton.vue` | 新 | 导入▾ / 导出▾ / 显示方式▾ / 智能夹▾ 复用；`getBoundingClientRect` 定位 + 外部点击关闭 |
| `src/components/pane/BookmarkGrid.vue` | 新 | ★ 唯一渲染器：`LAYOUT` 映射 7 种布局到容器 class；`BookmarkCard` 只写 1 次；`v-on="cardHandlers"` |
| `src/components/pane/PaneStatusBar.vue` | 新 | `共 N 条 · 第 x/y 页` + 翻页 |
| `src/components/pane/PaneEmptyState.vue` | 新 | 三态空状态 |
| `src/components/BookmarkCard.vue` | 改 | 新增 `layout` prop（信息密度）；新增 `click`/`toggle`/`pin` emit；`quickNote` → `quick-note`；令牌化（0 色阶类）；置顶改为 `emit('pin')` |
| `src/components/ContextMenu.vue` | 改 | 令牌化；danger 项用 `.menu-item-danger` |
| `src/components/home/PaneContainer.vue` | 新 | `grid-template-columns: calc(var(--pane-left)*100%) 6px 1fr` + `<PaneSplitter v-model>` → `viewState.setLeftPaneWidth` |
| `src/components/home/SmartFolderMenu.vue` | 新 | 「📌 智能夹▾」：列出 / 应用 / 删除 / 保存入口 |
| `src/composables/useSmartFolder.js` | 新 | `save(side,name)` / `apply(side,id)` / `remove(id)` / `summary(side)` |

- **验收标准**
  1. `wc -l src/components/OrganizerPane.vue` ≤ 300。
  2. `grep -c "BookmarkCard" src/components/pane/BookmarkGrid.vue` = 2（import + 使用）；`grep -rn "<BookmarkCard" src/` 全项目仅 **1 处**。
  3. `grep -c "@open\|@context\|@hover" src/components/pane/BookmarkGrid.vue` —— 所有卡片事件绑定集中在 `cardHandlers` 对象，模板中 `@open` 等字面量出现 **0 次**（`v-on="cardHandlers"` 一处）。
  4. 7 种显示方式（detail/iconS/iconM/iconL/tile/list/content）逐一渲染正常；10 个卡片交互（打开/右键/悬停/离开/勾选/备注/移动/标签/置顶/预览）在 7 种布局下均可用。
  5. 左窗选中 3 项 → 批量条显示 3；切到右窗显示右窗自己的数量；跨窗不串选（P1-07）。
  6. Ctrl+点击加选、Shift+点击范围选生效（P1-06）。
  7. 右窗导出菜单第一项「导出「xxx」」直接下载文件，不再出现「请使用分类卡片内的导出按钮」toast（P0-11；`grep -rn "请使用分类卡片内的导出按钮" src/` = 0）。
  8. PaneSplitter 可拖拽，宽度实时变化，越界被钳制在 25%~75%，重启后保持（P1-04）。
  9. 智能文件夹：保存后能在下拉中看到 → 点击应用后右窗渲染正确结果集 → 在设置页删除后下拉项同步消失（P0-10）。
  10. `npx vite build` 通过。

---

### T04　HomeView 拆分：composables + 子组件 + 编排层接线

- **依赖**：T01、T02、T03
- **优先级**：P0
- **覆盖需求**：P0-05、P0-06、P0-08、P0-09、P0-12、P1-01、P1-05、P1-07、P1-08
- **文件清单**（16 个）

| 文件 | 类型 | 要点 |
| --- | --- | --- |
| `src/views/HomeView.vue` | 改（重写） | 仅保留布局编排 + 事件接线 + composables 装配；**文件 ≤400 行**；模板中 `<teleport>` 数 = 0 |
| `src/components/Sidebar.vue` | 改 | `SIDEBAR_ITEMS` 配置驱动（消除 6 段重复模板）；6 入口全部接线；回收站/归档数量徽章；`.glass` + `.menu-item` |
| `src/components/home/DetailPanel.vue` | 拆 | 从 HomeView 174-281 行搬移；props `bookmarkId`；操作按钮走 emits |
| `src/components/home/BulkActionBar.vue` | 新 | 按窗选择模型；不再消费 `bm.selected` |
| `src/composables/useImport.js` | 拆 | importHtml/Csv/PocketCsv/Json/FromBrowser + `fetchMissingMetadata` + `runConcurrent` |
| `src/composables/useExport.js` | 拆 | exportHtml/StyledHtml/Json/Markdown + **exportCurrentFolder**（`io:exportCategory`） |
| `src/composables/useValidation.js` | 拆 | `validateAll()` + `validateOne(b)` |
| `src/composables/useAutoCategorize.js` | 拆 | `autoClassify()` |
| `src/composables/useDedupe.js` | 拆 | `scanDuplicates()` + `confirmDedup()` |
| `src/composables/useKeyboardShortcuts.js` | 拆 | 快捷键注册表 + 单一 `onKeydown` 分发；删除逐个 dialog ref 的 ESC 判断（改由 OverlayHost 负责） |
| `src/composables/useGridNavigation.js` | 新 | `focusedIndex` 索引**当前页数组**；翻页重置 0；边界自动翻页（P0-12） |
| `src/composables/useSpotlight.js` | 拆 | 评分 + 打开/关闭/键盘（保留独立全屏面板） |
| `src/composables/useHoverPreview.js` | 拆 | 悬停预览 + WebPreview + 多标签 Tab |
| `src/composables/useDragDrop.js` | 拆 | 列表拖拽 / 分类树拖拽 / URL 拖入新增 |
| `src/composables/useContextMenu.js` | 拆 | 书签菜单 + 空白菜单 + 快速分类 |
| `src/composables/useBookmarkActions.js` | 新 | 复制 URL/标题/Markdown、新窗口、二维码、快速备注 |

- **验收标准**
  1. `wc -l src/views/HomeView.vue` ≤ 400；`wc -l src/composables/*.js` 全部 ≤ 150。
  2. `grep -c "teleport" src/views/HomeView.vue` = 0。
  3. 侧栏 6 入口全部可用；`grep -rn "请使用 OrganizerPane 顶栏入口" src/` = 0（P0-06）。
  4. 单击卡片右侧滑出详情面板；面板内「打开/编辑/复制 URL/删除」均生效；再次点击或 ESC 关闭（P0-08）；`grep -n "openDetail" src/` 至少有 1 处调用点。
  5. F11 后：Sidebar 隐藏、PaneToolbar 次要控件隐藏（仅留搜索与退出）、卡片视觉尺寸变大；退出按钮**任何时候都可见**（不得出现 `opacity-0 hover:opacity-100`）；再按 F11 完全还原（P0-09）；`grep -rn "opacity-0 hover:opacity-100" src/` = 0。
  6. 100 条数据（每页 60）下从第 1 条按 ↓ 到第 60 条高亮不跳空；继续按 ↓ 自动进入第 2 页；翻页后高亮停在第 1 条（P0-12）。
  7. 死代码清零：`collapsedGroups`、`handleBookmarkClick`、`lastClickedIndex`、`onNewFolder()`、`onStatusFilterChanged`、`onReadFilterChanged` 在 `grep -rn` 下结果为空（P1-05）。
  8. `grep -rn "window.prompt" src/` = 0；合并标签弹出应用内 `PromptDialog` 且合并成功（P1-08）。
  9. 导入（HTML/CSV/Pocket/JSON/浏览器）与导出（HTML/网页/JSON/Markdown/分类）逐项回归，行为与重构前一致。
  10. `npx vite build` 通过。

---

### T05　跨视图适配 + 视觉令牌收敛 + 回归与测试

- **依赖**：T03、T04
- **优先级**：P1（含 P2-04 / P2-05）
- **覆盖需求**：P0-13、P0-14、P1-05（跨文件）、P1-09、P1-10、P2-04、P2-05
- **文件清单**（8 个）

| 文件 | 类型 | 要点 |
| --- | --- | --- |
| `src/views/CategorizeView.vue` | 改 | 根容器 `h-screen` → `h-full`（为 TopNavBar 让位）；Sidebar 事件对齐新契约（`@action`） |
| `src/views/StatsView.vue` | 改 | 根容器 `h-screen` → `h-full`；令牌化 |
| `src/views/SettingsView.vue` | 改 | 令牌化（重点：智能文件夹列表区、主题选择区）；删除智能文件夹后与 `SmartFolderMenu` 联动验证 |
| `src/components/dialogs/ShortcutHelpDialog.vue` | 新（P2-04） | 内容由 `useKeyboardShortcuts` 注册表自动生成 |
| `src/components/OrganizerPane.vue` | 改复查 | 令牌禁用清单终检 |
| `src/views/HomeView.vue` | 改复查 | 令牌禁用清单终检 |
| `test/paneFilter.spec.js` | 新（P2-05） | ≥8 用例：搜索/状态/阅读/标签/排序 6 字段/置顶前置/白名单 |
| `test/bookmarksPane.spec.js` | 新（P2-05） | 左右窗互不干扰、`setPaneSort` 翻转与白名单、`smartFolderResults` |

- **验收标准**
  1. `grep -rnE "(bg|text|border|ring|from|to)-(slate|gray|zinc|neutral|stone|white|black|red|amber|green|blue|purple|sky)-" src/views/HomeView.vue src/components/OrganizerPane.vue src/components/BookmarkCard.vue src/components/Sidebar.vue` 结果条数 = **0**（P0-13）。
  2. `grep -rn "dark:" src/views/HomeView.vue src/components/OrganizerPane.vue src/components/BookmarkCard.vue src/components/Sidebar.vue` 结果条数 = 0。
  3. `npx vite build` 退出码 0，主包 ≤ 320 KB（P0-14）。
  4. `npm run dev` 下 4 个路由均可访问、控制台无报错无 Vue 警告。
  5. 主题回归：light（当前）+ dark + forest + sakura 四套下，主界面 / 弹层 / 面板无 `bg-white` / `bg-slate-*` 残留色块；其余 8 套做构建与无报错冒烟（Q7 裁定）。
  6. `npx vitest run` 通过，用例数 ≥ 8（P2-05）。
  7. 全部 P0 需求（P0-01 ~ P0-14）逐条对照 PRD 验收标准打勾。

---

### 5.1 任务依赖图

```mermaid
graph TD
    T01["T01 基础设施<br/>令牌/导航/浮层调度<br/>16 文件 · P0"]
    T02["T02 数据层<br/>filteredFor / setPaneSort / 分页<br/>4 文件 · P0"]
    T03["T03 OrganizerPane 拆分<br/>唯一渲染器 / 智能夹 / 导出<br/>11 文件 · P0"]
    T04["T04 HomeView 拆分<br/>composables / 详情 / 批量 / 专注<br/>16 文件 · P0"]
    T05["T05 跨视图 + 令牌收敛 + 回归<br/>8 文件 · P1/P2"]

    T01 --> T02
    T01 --> T03
    T01 --> T04
    T02 --> T03
    T02 --> T04
    T03 --> T04
    T03 --> T05
    T04 --> T05

    style T01 fill:#e8f3ff,stroke:#0067c0
    style T02 fill:#e8f3ff,stroke:#0067c0
    style T03 fill:#fff4e5,stroke:#c05a00
    style T04 fill:#fff4e5,stroke:#c05a00
    style T05 fill:#e7f8f1,stroke:#07845f
```

**并行提示**：T03 与 T04 在 T02 完成后理论上可并行（契约已在本文 3.5 节锁定），但二者共享 `OrganizerPane ↔ HomeView` 的事件契约且改动面重叠，单人实现时建议严格串行 T03 → T04。

---

## 6. 依赖包列表

### 6.1 生产依赖：**0 新增**

```
（无）
```

理由见 1.2 节。现有 `package.json` 依赖全部保留，版本不动。

### 6.2 devDependencies：**1 新增（可选，仅 P2-05）**

```
- vitest@^1.6.0: 单元测试运行器（仅 P2-05 需要）
```

**说明与约束**

1. `vitest` 是**测试运行器**，不属于"新框架 / 新 UI 库"，不进入 Vite 打包产物，`npx vite build` 完全不受影响。
2. 仅需在 `package.json` 增加 `"devDependencies": { "vitest": "^1.6.0" }` 与 `"scripts": { "test": "vitest run" }`；**不要**修改 `vite.config.js` 的 `build` 配置。
3. 若只需测 `paneFilter.js` 与 Pinia store（用 `setActivePinia(createPinia())`），`environment: 'node'` 即可，**无需**再装 `jsdom` / `happy-dom` / `@vue/test-utils`。
4. 若评审认为本期不引入任何新包，可将 P2-05 整体顺延，T05 的第 6 条验收标准改为"手工回归清单通过"。**此决定不影响 T01-T04 的任何实现。**

### 6.3 现有依赖（保持不变，供工程师核对）

```
vue@^3.5 · vue-router@^4 · pinia@^2 · tailwindcss@^3 · electron@^30 · vite@^5
```

---

## 7. 共享知识（跨文件约定）

### 7.1 命名规范

| 对象 | 规范 | 示例 |
| --- | --- | --- |
| 组件文件 | PascalCase；按域分目录 `shell/` `home/` `pane/` `dialogs/`；存量组件留在 `components/` 根 | `shell/TopNavBar.vue`、`pane/BookmarkGrid.vue` |
| composable | `useXxx.js`，导出**具名函数** `useXxx()` | `useOverlay.js` → `export function useOverlay()` |
| utils | 纯函数小写开头，无副作用、无 Pinia 依赖 | `paneFilter.js` → `computePane()` |
| store | `useXxxStore`，`defineStore('xxx', setupFn)` | `useBookmarksStore` |
| 常量 | 文件内 `UPPER_SNAKE`；跨文件共享常量放 `utils/` 导出 | `SORT_FIELDS`、`STATUS_ORDER` |
| CSS 变量 | `--kebab-case`，语义优先于色值 | `--surface-hover`、`--status-dead-bg` |

### 7.2 事件命名（**红线**）

1. **组件 `emit()` 的事件名一律 kebab-case**：`emit('quick-note')`、`emit('open')`。
2. **模板监听**：优先 `@quick-note`；`@quickNote` 亦可（Vue 会 camelize 兜底）。
3. **`v-on` 对象语法（`cardHandlers`）的 key 用 camelCase**：`{ quickNote: fn, quick-note: undefined }` —— 只写 camelCase 版本。
   > 原理：Vue 3 `emit(name)` 依次查找 `on<Name>` 与 `on<Camelize(Name)>`。emit 用 kebab（`quick-note`）时两种 key 都能命中；emit 用 camel（`quickNote`）时只有 camel key 能命中。**故统一 kebab emit + camel handler key 是最稳组合。**
4. **props 用 camelCase，模板绑定用 kebab-case**：`defineProps({ bookmarkId })` → `<DetailPanel :bookmark-id="id" />`。

### 7.3 Store 访问约定

1. 组件与 composable 内统一用 `const bm = useBookmarksStore()`，**禁止** `import { bookmarks } from '...'` 直接引用内部 ref。
2. 跨 store 访问：在**函数体或 computed 内部**调用 `useXxxStore()`（此时 pinia 已激活）；**禁止**在模块顶层调用除 `categories` 之外的 store（避免初始化顺序问题）。
3. **禁止跨 store 直接写对方 state**：需要写 `settings` 一律走 `settings.save(patch)`；需要写 `viewState` 一律走其 action（action 内部会 `syncToSettings()`）。
4. **分栏渲染链路只读 `filteredFor(side)` / `pagedFor(side)` / `pageInfoFor(side)` / `groupsFor(side)`**，禁止读 `filtered` / `flatFiltered` / `paginatedFiltered`。
5. **禁止 UI 层消费 `bm.selected`**：一律用 `bm.paneSize(side)` / `bm.paneHas(side,id)` / `bm.paneSet(side)`。`bm.selected` 仅作为 `activeSide` 的内部视图存在。
6. **必须复用存量按窗 API，不得重写**：`paneSize` / `paneHas` / `paneAdd` / `paneDelete` / `paneClear` / `paneSelectAll` / `paneSet` / `setActiveSide`。本期只新增 `paneToggle(side,id)` 一个薄封装。

### 7.4 持久化约定

1. **唯一持久化出口是 `settings`**（`settings:save` IPC，deep watch 防抖 200ms 自动落盘）。
2. 新增需要持久化的字段 → 写入 `viewState.organizer` → 由 `syncToSettings()` 落到 `settings.settings.organizer`；**不要**另开 `localStorage` key。
3. 例外：`headerCollapsed` 与搜索历史 `bm-search-history` 维持现有 `localStorage` 方案不动。
4. **每窗筛选态本期不持久化**（Q5 裁定）；`resetPaneFilters(side)` 先预留，P2-02 再接线。
5. `viewState.load()` 对所有新字段要做**缺失兼容**（参考现有 `load()` 里逐字段 `typeof !== 'boolean'` 的写法），避免老配置文件升级后白屏。

### 7.5 CSS 令牌使用约定

| 场景 | 写法 |
| --- | --- |
| 卡片 / 面板容器 | `.win-surface` |
| 分区容器 | `.win-section` |
| 侧栏 / 导航条 / 浮层 | `.glass` |
| 页面背景 | `.bg-theme` |
| 按钮 | `.btn` / `.btn-primary`（=`.btn-accent`） / `.btn-ghost` / `.btn-danger` |
| 输入框 / 下拉 | `.input` |
| 芯片 | `.chip` / `.chip-accent` / `.chip-ok` / `.chip-warn` / `.chip-danger` / `.chip-info` |
| 菜单项 | `.menu-item` / `.menu-heading` / `.menu-separator` / `.menu-item-danger` |
| 图标按钮 | `.icon-button` |
| 阴影 | `.shadow-card`（卡片） / `.shadow-glass`（浮层·菜单） |
| 圆角 | `rounded-[var(--radius-control)]`（控件 5px） / `rounded-[var(--radius-surface)]`（容器 8px） |
| 控件高度 | 用 `.btn` / `.input` 自带 `min-height: var(--control-height)`，不写 `h-8` |

**禁用清单（grep 可验收）**

```
bg-slate-*  text-slate-*  border-slate-*  ring-slate-*   bg-gray-*  text-gray-*
bg-zinc-*   bg-neutral-*  bg-white  text-white(非按钮内)  bg-black(除遮罩 bg-black/40)
shadow-lg / shadow-xl / shadow-2xl
dark:bg-*   dark:text-*   dark:border-*   （新增代码一律禁止）
```

**允许保留**：`flex / grid / gap-* / p-* / m-* / w-* / h-* / text-sm / font-medium / truncate / cursor-pointer / transition / select-none / opacity-*`（非颜色语义）。

### 7.6 `window.$toast` 与 `window.api` 约定

**`window.$toast(msg, type)`**

- 在 `App.vue` 的 `<script setup>` **同步**挂载（`window.$toast = toast`），早于任何异步逻辑。
- `type`：`'info' | 'success' | 'error' | 'warn'`；默认 `'info'`；2.8 秒自动消失。
- 调用一律写成 `window.$toast && window.$toast(msg, type)` 或 `window.$toast?.(msg, type)`，**不要裸调** `window.$toast(msg)`（避免 mock 环境报错）。
- 禁止从组件模板里调 `window.$toast`。

**`window.api`**

- 两个方法：`await window.api.invoke(channel, ...args)`、`const off = window.api.on(channel, cb)`。
- `main.js` 已内置浏览器环境 mock（`bm:list` / `cat:list` / `settings:get` 返回空值），**新增频道无需改 mock**，但要保证 `invoke` 返回值有 `?.` 兜底。
- 需要"桌面能力"的导入类操作统一走 `getDesktopApi()`（不存在 `window.api.invoke` 时抛友好错误），该函数已从 HomeView 抽到 `useImport.js`。

**IPC 频道清单**（从 `electron/` 提取，工程师可直接使用，不要臆造新频道）

| 域 | 频道 |
| --- | --- |
| 书签 | `bm:list` `bm:add` `bm:update` `bm:updateBatch` `bm:delete` `bm:deleteBatch` `bm:save` `bm:clearAll` `bm:removeDuplicates` `bm:reorder` `bm:qrcode` |
| 分类 | `cat:list` `cat:save` |
| 导入导出 | `io:importHtml` `io:importCsv` `io:importPocketCsv` `io:importJson` `io:importFromBrowser` `io:detectBrowsers` `io:exportHtml` `io:exportStyledHtml` `io:exportJson` `io:exportMarkdown` **`io:exportCategory`** |
| 设置 | `settings:get` `settings:save` |
| 校验 | `validate:one` `validate:batch` `validate:progress` |
| 预览/截图 | `preview:generate` `preview:get` `preview:image` `preview:batch` `preview:cacheSize` `preview:enforceLimit` `preview:progress` / `screenshot:capture` `screenshot:get` `screenshot:batch` `screenshot:delete` `screenshot:progress` |
| 图标 | `favicon:fetch` `favicon:path` |
| 地理位置 | `geo:lookup` `geo:ready` `geoip:getDbInfo` `geoip:checkUpdate` `geoip:downloadDb` `geoip:downloadProgress` `geoip:importMmdb` `geoip:deleteDb` |
| 快照 | `snap:create` `snap:list` `snap:restore` `snap:delete` |
| Cookie | `cookie:list` `cookie:capture` `cookie:delete` `cookie:clear` `cookie:openLogin` `cookie:reveal` |
| 凭证 | `cred:list` `cred:add` `cred:update` `cred:delete` `cred:reveal` |
| 插件 | `plugin:list` `plugin:load` `plugin:unload` `plugin:loadAll` `plugin:unloadAll` `plugin:scan` `plugin:getTab` `plugin:getSettings` `plugin:message` |
| 分类引擎 | `classify:apply` `classify:suggest` `classify:suggestBatch` |
| 浏览器/窗口 | `browser:detect` `browser:open` `previewWindow:create` `previewWindow:focus` `previewWindow:close` `previewWindow:closeAll` `previewWindow:list` |
| 应用 | `app:openDataDir` `lock:check` `updater:*` |

### 7.7 其他工程约定

1. **`onUnmounted` 必须成对清理**：`document.removeEventListener` / `window.removeEventListener` / `window.api.on` 返回的 off 函数。现有 `OrganizerPane` 的 `onKeydown`（只 addEventListener 未生效 + removeEventListener）是反面教材。
2. **禁止 `v-if` + `teleport` 双重控制**：浮层一律走 overlay 栈。
3. **`defineExpose` 仅用于导出分类**：`OrganizerPane` 需 `defineExpose({ exportCurrentFolder })` 供 `PaneContainer` 在「导出当前分类」时调用；除此之外父层不得直接调用子组件方法。
4. **所有 `confirm` / `prompt` 走 overlay**：`window.confirm` 允许暂时保留在极低频路径，但新增代码一律用 `ConfirmDialog`；`window.prompt` **零容忍**。
5. **每完成一个任务运行一次 `npx vite build`**，禁止攒到最后一次性构建。

---

## 8. 待明确事项

| # | 事项 | 我的默认建议（未获回复即按此执行） | 影响 |
| --- | --- | --- | --- |
| Q-A | `CategorizeView.vue` 内部已自带一个 `Sidebar`（且 emits 与主页版不同，含 `@new-smart-folder` / `@toggle-preview`）。加了全站 TopNavBar 后，是保留还是移除该 Sidebar？ | **本期保留不动**，只把根容器 `h-screen` → `h-full`，并把它的 toast 占位（"请在主页操作快照"等）保持现状。移除属于更大范围的交互重构，超出本次 PRD 边界 | T05 工作量 |
| Q-B | 专注模式是否也隐藏 `TopNavBar`？ | **不隐藏**。隐藏后无法在专注态跳页，且"退出专注"按钮就挂在 TopNavBar 上，语义自洽 | T01 / T04 |
| Q-C | `headerCollapsed`（顶栏收纳）与 `displayMode`（显示方式）目前用 `localStorage`，是否迁到 `viewState` 持久化？ | `displayMode` **迁移**到 `viewState.organizer.paneLayout`（P1，多设备/重装后配置保留更合理）；`headerCollapsed` **保留 localStorage**（纯临时 UI 态） | T02 / T03 |
| Q-D | `bm.selected`（全局 ref）是否彻底废弃？ | **不删除**，但 UI 层全线改用 `paneXxx(side)` API；`selected` 仅作为 `activeSide` 的内部视图与回收站/归档旧视图的数据源 | T02 / T04 |
| Q-E | P2-05 是否真的引入 `vitest`？ | **引入**（Q6 已裁定）。但它是唯一的新增 devDependency，且不参与 `vite build`。若评审否决，T05 第 6 条验收改为手工回归 | T05 |
| Q-F | `filteredFor(side)` 是否也要服务于回收站 / 归档旧视图？ | **否**。旧视图继续用全局 `filtered` + `paginatedFiltered`，理由是回收站/归档是"全量单窗"语义，不涉及按窗对比。但键盘导航在旧视图下要索引 `paginatedFiltered`（P0-12） | T02 / T04 |
| Q-G | 智能文件夹保存时读**哪一窗**的筛选条件？ | 读**触发入口所在窗**（右窗默认）。`SmartFolderDialog` 通过 props 接收 `side`，摘要由 `useSmartFolder.summary(side)` 生成 | T03 |
| Q-H | `SmartFolderDialog` 保存的条件集合是否要扩展（`readFilter` 目前不在 `smartFolderResults` 支持列表内）？ | 本期**不扩展** `smartFolderResults` 的字段支持（保持 `query/domainFilter/statusFilter/tagFilter/dateFrom/dateTo`），但保存时把 `readFilter` 一并写入 folder 对象，为后续扩展留数据 | T03 |

---

## 附：与交付总监勘察结论的差异说明

| 项 | 勘察结论 | 架构复核结论 | 处理 |
| --- | --- | --- | --- |
| 分栏搜索/状态/阅读筛选 | "全不生效" | 实测**生效但脆弱**（`search` 字段未在 store 声明，`reactive` 动态补属性） | 改为在 `PaneState` 正式声明 `searchQuery` / `tagFilter` |
| 分栏排序 | "失效" | 确认失效，根因是 `v-model` 写入复合值（`title-desc` / `manual`），非 store 比较逻辑错 | 改 UI 为「字段 + 方向」，`setPaneSort` 加白名单 |
| 全选 / 键盘导航 / 批量条 | 未提及 | 均存在**跨链路错位**（读全局、渲染窗内） | 统一切到 `filteredFor(side)` |
| `PaneSplitter` | "import 未用" | 确认；且它的 clamp 是 `0.2~0.7`，与 PRD 要求的 `25%~75%` 不一致 | 启用并统一为 `0.25~0.75` |
| 文件大小 | 32 文件 9729 行 | 一致 | — |
| `mergeTag` 用 `window.prompt` | 一致 | 一致 | 新增 `PromptDialog` |

以上差异已在 1.5 节与任务验收标准中体现，工程师以本文档为准。
