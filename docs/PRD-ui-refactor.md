# 书签管理器 UI 深度重构 PRD

| 项目信息 | 内容 |
| --- | --- |
| 语言 | 简体中文 |
| 技术栈 | Vue 3.5 + vue-router 4 + Pinia 2 + Tailwind 3 + Electron 30 + Vite 5（保持不变，不引入新框架/新 UI 库） |
| 项目名 | `bookmark_manager_ui_refactor` |
| 版本 | 基线 1.4.31 → 目标 1.5.0 |
| 项目路径 | `D:/code/Trae/书签管理器/bookmark-manager` |
| 构建基线 | `npx vite build` 通过，主包 301.75 KB / gzip 97.28 KB（重构后必须仍通过） |
| 当前主题 | light（`html.dark` 与 11 套 `theme-*` 均需回归验证） |

## 原始需求复述

对现有书签管理器桌面应用做**深度重构 + 功能补全**：① 补齐全站导航（设置/统计/分类整理三个页面当前无法进入）；② 修复左右分栏的搜索/筛选/排序全部失效的问题，改为**每窗独立筛选**；③ 打通侧边栏 6 个入口中被 stub 的快照/Cookie/插件三项；④ 补全详情面板、专注模式、智能文件夹、导出分类四项半成品功能；⑤ 拆分 HomeView(2047 行)/OrganizerPane(1279 行) 两个巨型组件；⑥ 把全站视觉统一收敛到 `src/style.css` 已有的 WinUI 设计令牌体系；⑦ 清理死代码与已知小 bug。

---

## 一、产品目标

把书签管理器从「功能堆砌但入口断裂、控件失效、视觉割裂」的状态，重构为**导航可达、控件可用、视觉统一、代码可维护**的桌面应用：通过新增顶部导航条让 4 条路由全部可达；通过把筛选状态从「全局一套」改为「按窗隔离」并让 store 真正消费它，使左右分栏的搜索/状态筛选/阅读筛选/排序全部真实生效；通过统一浮层调度器打通侧边栏 6 入口与详情面板、智能文件夹等半成品功能闭环；通过把 2047/1279 行的上帝组件拆成「编排层 + 工具栏 + 单一渲染器 + composables + 弹窗注册表」，使单文件控制在 400 行内；通过禁用裸 Tailwind 色阶类、全部改用 CSS 变量令牌，让 11 套主题真正全量生效。

---

## 二、用户故事

| # | 用户故事 | 覆盖缺陷 |
| --- | --- | --- |
| US-1 | 作为**普通用户**，我希望在主界面顶部看到「主页 / 分类整理 / 统计 / 设置」四个导航入口，以便我能进入已经开发完成但此前无法访问的设置、统计和分类整理页面 | A |
| US-2 | 作为**普通用户**，我希望在左窗搜索框输入关键词后**只有左窗**的书签列表被过滤、右窗不受影响，以便我能一边在待分类区定位书签、一边在分类区浏览目标目录 | B |
| US-3 | 作为**整理者**，我希望左窗选「失效」、右窗选「正常」时两个窗口各自生效，以便对比处理 | B |
| US-4 | 作为**整理者**，我希望点击排序下拉后列表顺序立刻按预期变化（标题升序/添加时间降序等），并且再次点击可切换升降序，以便我按自己的习惯排列书签 | B |
| US-5 | 作为**用户**，我希望点击侧边栏的「📸 快照 / 🍪 Cookie / 🧩 插件」能真正打开对应管理面板，而不是看到「请使用 OrganizerPane 顶栏入口」的提示，以便我能使用已开发完成的功能 | C |
| US-6 | 作为**用户**，我希望点击书签卡片时右侧滑出详情面板，看到 favicon、标题、URL、描述、备注、分类、标签、状态、地理位置与统计，并可直接执行操作，以便不打开弹窗就能编辑元数据 | D-1 |
| US-7 | 作为**专注整理的用户**，我希望按 F11 / Ctrl+Shift+F 进入专注模式后，侧边栏与工具次要控件真的隐藏、卡片真的变大，以便获得无干扰的整理环境 | D-2 |
| US-8 | 作为**高级用户**，我希望能把当前筛选条件保存为智能文件夹，并在主界面**打开/应用**它看到结果，也能在设置里查看和删除，以便复用常用筛选 | D-3 |
| US-9 | 作为**用户**，我希望点击右窗导出菜单的「导出「xxx」」能直接导出当前文件夹，而不是被提示去点别的按钮，以便快速备份某个分类 | D-4 |
| US-10 | 作为**开发者**，我希望 HomeView 与 OrganizerPane 各自控制在 400 行以内、书签卡片只渲染一次，以便后续定位和新增功能时不需要在两千行里翻找 | E |
| US-11 | 作为**用户**，我希望切换 11 套主题中任意一套时，界面颜色整体协调变化（不出现部分区域仍为白色/灰色块），以便获得一致的主题体验 | F |
| US-12 | 作为**键盘用户**，我希望用方向键在书签间移动高亮时高亮始终落在当前页可见的卡片上，以便纯键盘完成批量选择 | G |

---

## 三、需求池

### P0（Must have — 本次必须完成）

| ID | 需求名 | 描述 | 验收标准 | 缺陷 |
| --- | --- | --- | --- | --- |
| P0-01 | 顶部全站导航条 | 新增 `TopNavBar.vue`，置于窗口顶部（高度 44px，`.glass`），含 4 个 `router-link`（主页 `/`、分类整理 `/categorize`、统计 `/stats`、设置 `/settings`），当前路由项使用 `.chip-accent` 高亮；右侧保留全局 Spotlight 入口（Ctrl+Shift+K） | ① 冷启动后不修改 URL，仅点击导航条即可进入 4 个页面；② 4 个页面间可互相跳转并返回；③ 当前路由项有高亮态；④ `router.js` 无需改动即可工作 | A |
| P0-02 | 分栏筛选状态按窗隔离 | 将 store 的过滤逻辑从「只读全局 `searchQuery/statusFilter/readFilter/sortBy`」改为「按 side 计算」。`leftPane/rightPane` 各增加 `searchQuery` 字段；导出 `filteredFor(side)` 计算属性（工厂函数或 `computed` map），OrganizerPane 按 `side` prop 取值 | ① 在左窗搜索框输入 `abc`，左窗列表实时过滤、右窗列表**不变**；② 左右窗分别设置不同状态/阅读筛选，互不干扰；③ store 中全局 `searchQuery` 仅服务于 Spotlight/统计，不再影响分栏渲染 | B |
| P0-03 | 分栏搜索/筛选 UI 接线 | OrganizerPane 的搜索框、状态筛选、阅读筛选 v-model 绑定 `pane` 对象后，store 的 `filteredFor(side)` 必须真实消费这些字段 | ① 输入 1 个字符后列表条数即时变化；② 清空搜索框恢复全量；③ 状态筛选选 `dead` 后列表仅剩失效项（与 `stats.dead` 数量一致） | B |
| P0-04 | 排序语义统一 | 下拉 option 值统一为 `field` + 独立升降序（推荐拆成「排序字段下拉 + 方向切换按钮」；若保留复合值则用 `applySortValue()` 解析 `field-order`）。`setPaneSort(side, field, order?)` 修正比较逻辑；store 排序分支只认 `title/addedAt/status/url/frequency/custom` | ① 7 个排序项逐一选择后列表顺序与预期一致（标题按 localeCompare 升序、addedAt 按时间戳降序）；② 再次点击同一字段方向翻转；③ 左右窗排序互不影响 | B |
| P0-05 | 筛选/排序事件闭环 | 移除 HomeView 中的空壳 `onStatusFilterChanged/onReadFilterChanged`（仅弹 toast）；由 OrganizerPane 直接写回 store 的 pane state，不再需要向上 emit | ① HomeView 中不存在只弹 toast 的筛选相关 handler；② 切换筛选后列表真实变化（非 toast） | B |
| P0-06 | 侧边栏三入口打通 | `onSidebarOpenSnapshots/openCookies/openPlugins` 改为打开已存在的 `SnapshotPanel.vue` / `CookiePanel.vue` / `PluginManager.vue`（HomeView 已有 `showSnap/showCookie/showPluginMgr` 三个 ref，直接置 true） | ① 点击 3 个入口均弹出对应面板且功能可用（快照可回滚、Cookie 可编辑、插件可启停）；② 全站不再出现「请使用 OrganizerPane 顶栏入口」的 toast | C |
| P0-07 | 统一浮层调度器 | 新增 `useOverlay` composable + `OverlayHost.vue`：所有面板（凭证/Cookie/插件/快照/详情/批量）通过一个响应式栈统一挂载，替代散落各处的 `v-if` 与 `<teleport>` | ① 同时打开两个浮层时按栈顺序正确叠放、ESC 只关闭最上层；② HomeView 模板中 `<teleport>` 数量由 10+ 降为 1 | C/D |
| P0-08 | 详情面板激活 | 为 `openDetail(id)` 找到调用点：BookmarkCard 单击/右键菜单「查看详情」/键盘 Enter 均触发；面板 360px 侧滑，展示 favicon/标题/URL/描述/备注/分类/标签/状态/地理位置/统计/操作按钮 | ① 单击卡片右侧滑出详情面板；② 面板内「打开/编辑/复制 URL/删除」按钮均生效；③ 再次点击或 ESC 关闭 | D-1 |
| P0-09 | 专注模式实质化 | `bm.focusMode === true` 时：隐藏 Sidebar（含折叠窄条）、隐藏 PaneToolbar 的次要控件（校验/去重/刷新等，仅保留搜索与退出）、卡片切换为大尺寸布局、内容区左右留白增大；提供显式退出按钮（常驻可见，非 `opacity-0 hover:opacity-100`） | ① F11 后侧边栏与次要控件消失、卡片视觉尺寸变大；② 退出按钮任何时候都可见可点；③ 再次 F11 完全还原 | D-2 |
| P0-10 | 智能文件夹闭环 | ① 在 PaneToolbar 提供「保存为智能文件夹」入口打开 `smartFolderDialog`；② 主界面提供智能文件夹列表入口（侧栏或工具栏下拉），点击后 `activeCategory = 'smart:' + id` 并渲染 `smartFolderResults(id)`；③ 与 SettingsView 的列表联动 | ① 保存后能在主界面打开并看到正确结果集；② 在设置里删除后主界面入口同步消失；③ 结果集数量与该条件手工筛选结果一致 | D-3 |
| P0-11 | 导出分类接线 | HomeView 的 `onExportAction('exportCategory')` 直接调用 OrganizerPane 暴露的 `exportCurrentFolder()`（通过 `defineExpose` 或提升到 composable） | ① 点击右窗导出菜单第一项直接导出当前文件夹并下载文件；② 不再出现「请使用分类卡片内的导出按钮」toast | D-4 |
| P0-12 | 键盘导航索引修正 | `focusedIndex` 改为索引 `paginatedFiltered`（当前页数据），翻页时重置为 0；方向键边界处自动翻页 | ① 在 100 条数据（每页 60）下从第 1 条按 ↓ 到 60 条高亮不跳空；② 继续按 ↓ 自动进入第 2 页；③ 翻页后高亮停在第 1 条 | G |
| P0-13 | 设计令牌禁用清单落地 | 按第五节对照表，清除 HomeView / OrganizerPane / BookmarkCard / Sidebar 中的裸 Tailwind 色阶类与 `dark:` 色阶类 | ① 四个文件中 `slate/gray/zinc/neutral` 与 `white/black` 色阶类出现次数为 0（可用 grep 验收）；② light 主题下视觉与重构前等价 | F |
| P0-14 | 构建与冒烟 | 重构后 `npx vite build` 成功；主包体积不出现翻倍级劣化（≤ 320 KB） | ① `npx vite build` 退出码 0；② `npm run dev` 下 4 个路由可访问、无控制台报错 | 全部 |

### P1（Should have — 同一迭代内尽量完成）

| ID | 需求名 | 描述 | 验收标准 | 缺陷 |
| --- | --- | --- | --- | --- |
| P1-01 | HomeView 组件拆分 | 拆为：布局编排层 + `TopNavBar` + `BulkActionBar` + `DetailPanel` + `SmartFolderBar` + `OverlayHost`；业务逻辑抽到 `composables/`（`useImportExport`、`useValidation`、`useAutoCategorize`、`useKeyboardShortcuts`、`useSpotlight`、`useHoverPreview`、`useDragDrop`、`useContextMenu`） | ① `HomeView.vue` ≤ 400 行；② 每个 composable ≤ 150 行；③ 功能行为与重构前一致（导入/导出/校验/去重/自动分类逐项回归） | E |
| P1-02 | OrganizerPane 拆分 | 拆为容器 + `PaneToolbar`（含可复用 `ToolbarMenuButton` 下拉）+ `BookmarkGrid`（单一渲染器）+ `PaneStatusBar` + `PaneEmptyState` | ① `OrganizerPane.vue` ≤ 300 行；② BookmarkCard 在模板中只出现 **1 次**；③ 7 种显示方式均正常渲染 | E |
| P1-03 | BookmarkCard 事件统一绑定 | 用 `const cardHandlers = { open, context, hover, leave, toggle, quickNote, move, tag, pin, preview }` 对象 + `v-on="cardHandlers"` 一次性绑定，消除 4 处重复渲染各自的 10 个 `@emit` | ① 模板中 `@open` 等事件绑定只出现 1 处；② 7 种布局下 10 个交互逐一验证可用 | E |
| P1-04 | PaneSplitter 启用 | 启用已 import 但未使用的 `PaneSplitter.vue`，替换写死的 `1fr 6px 1fr`，允许拖拽调整左右宽度（限制 25%~75%），比例持久化到 settings | ① 拖拽分隔条左右宽度实时变化；② 重启后保持上次比例；③ 比例越界被钳制 | G |
| P1-05 | 死代码清理 | 删除 `collapsedGroups`、`onNewFolder()`（无调用点）、`handleBookmarkClick()` + `lastClickedIndex`（未绑定）；合并重复 handler 组（`onHover/onLeave/onContext/onOpen/onQuickNote` 与 `onCardXxx`） | ① 上述标识符在代码库中不再出现（或仅保留一组）；② 构建通过且交互无回归 | G |
| P1-06 | 卡片点击多选 | BookmarkCard 补发 `click` 事件并接入选择模型，支持 Ctrl 点选、Shift 范围选 | ① Ctrl+点击可加选；② Shift+点击选中区间；③ 选中数在批量操作条正确显示 | G |
| P1-07 | 选择模型统一 | 批量操作条与 OrganizerPane 统一使用**按窗隔离**的选择集合（pane.selected），HomeView 不再直接消费 `bm.selected` | ① 左窗选中 3 项时批量条显示 3，切换到右窗显示右窗自己的数量；② 跨窗不串选 | G |
| P1-08 | 标签合并去 prompt | `mergeTag()` 的 `window.prompt` 改为项目内统一的 `ResultDialog`/输入弹窗组件（Electron 不支持 prompt） | ① 合并标签时弹出应用内弹窗；② 输入后合并成功且 toast 正确；③ 代码库中 `window.prompt` 出现次数为 0 | G |
| P1-09 | 语义色令牌补充 | 在 style.css 新增 `--status-ok/warn/dead/unknown` 及其 `-bg` 变体，新增 `.chip-ok/.chip-warn/.chip-danger/.chip-info`、`.badge-*` | ① 状态徽章在 11 套主题下均可辨识（对比度 ≥ 3:1） | F |
| P1-10 | 主题全量回归 | 逐一切换 `dark` + 10 套 `theme-*`，检查主界面/弹层/面板无色块残留 | ① 11 套主题下无 `bg-white`/`bg-slate-*` 残留区域（截图核对） | F |

### P2（Nice to have — 时间允许再做）

| ID | 需求名 | 描述 | 验收标准 | 缺陷 |
| --- | --- | --- | --- | --- |
| P2-01 | 分页按窗隔离 | `currentPage` 拆为 `leftPage/rightPage`，筛选变化时只重置对应窗页码 | 左窗翻到第 3 页时右窗仍停在第 1 页 | B |
| P2-02 | 筛选态持久化 | 每窗的搜索/筛选/排序写入 settings，重启后恢复（提供「重置为默认」） | 重启后左窗筛选条件与关闭前一致 | B |
| P2-03 | 空状态与骨架屏 | 新增 `PaneEmptyState`，区分「无数据」「筛选无结果」「加载中」三种文案与操作引导 | 三种状态文案与引导按钮正确显示 | E |
| P2-04 | 快捷键帮助面板 | `?` 或 Ctrl+/ 打开快捷键速查浮层，内容由 `useKeyboardShortcuts` 的注册表自动生成 | 面板列出全部快捷键且与实现一致 | E |
| P2-05 | 组件级单测 | 对 `filteredFor(side)`、`setPaneSort`、`smartFolderResults` 补 Vitest 用例 | `npx vitest run` 通过，覆盖 ≥ 8 个用例 | E/B |

---

## 四、UI 设计稿

### 4.1 重构后主界面布局

```
┌────────────────────────────────────────────────────────────────────────────────┐
│ TopNavBar  h=44px  .glass  【新增】                                              │
│  📑 书签管理器   │ 主页 │ 分类整理 │ 统计 │ 设置 │        🔍 Spotlight ⌘⇧K  ─ □ ✕│
└────────────────────────────────────────────────────────────────────────────────┘
┌──────┬─────────────────────────────────────────────────────────────────────────┐
│Side  │  main  flex-1  min-w-0  .bg-theme                                        │
│bar   │ ┌─ PaneToolbar【左·待分类区】────────┐ │ ┌─ PaneToolbar【右·分类区】─────┐│
│240px │ │ 📥 待分类  导入▾ 新建 校验 预览    │ │ │ 🗂️ 分类区  导出▾ 🌍 新建文件夹││
│      │ │            🤖自动分类 🔄 🔁 🗑️     │ᐧ│ │            📌智能夹▾          ││
│折叠  │ │ 🔍搜索   状态▾  阅读▾  排序▾  显示▾ │ │ │ 🔍搜索  状态▾  阅读▾ 排序▾ 显示▾││
│28px  │ ├──────────────────────────────────┤ │ ├──────────────────────────────┤│
│      │ │                                  │ │ │                              ││
│6 入  │ │  BookmarkGrid（唯一渲染器）        │ │ │  BookmarkGrid                ││
│口    │ │  7 种显示方式 → 动态 grid/list     │ │ │                              ││
│🔑🍪  │ │                                  │ │ │                              ││
│🧩📸  │ ├──────────────────────────────────┤ │ ├──────────────────────────────┤│
│🗑️📦 │ │ PaneStatusBar  共 120 条 · 1/2 页   │ │ │ PaneStatusBar               ││
│      │ └──────────────────────────────────┘ │ └──────────────────────────────┘│
│      │                    ↕ PaneSplitter 6px 可拖拽（25%~75%）【启用】            │
└──────┴─────────────────────────────────────────────────────────────────────────┘
   ▲ BulkActionBar：选中 ≥1 项时从底部升起（统一按窗选择模型）

浮层（OverlayHost 统一挂载，单 teleport）:
  ├ 右滑 DetailPanel 360px      ├ SnapshotPanel / CookiePanel / PluginManager
  ├ CredentialPanel             ├ Dialog 组：二维码 / Spotlight / 标签管理 / 新建文件夹
  └                               去重预览 / 导入结果 / 快速添加 / 智能文件夹
```

**布局要点**

1. **TopNavBar（新增，P0-01）**：固定 44px，`.glass` + `border-b border-[var(--stroke-subtle)]`。左侧品牌区，中部 4 个 `router-link` 使用 `.menu-item` 样式（激活态加 `data-active="true"`），右侧 Spotlight 触发按钮（`.icon-button`）。导航条在**所有 4 个视图**中通过 `App.vue` 统一挂载，不在 HomeView 内部。
2. **Sidebar（改造）**：宽度 240px / 折叠 28px 不变；6 个入口按钮改由配置数组 `SIDEBAR_ITEMS` 驱动渲染（`{ key, icon, label, action }`），消除 6 段重复模板；样式改用 `.menu-item`，容器改 `.glass`；回收站/归档两项显示数量徽章（`.badge`）；当前激活项高亮。
3. **双 OrganizerPane**：网格由写死 `1fr 6px 1fr` 改为 `var(--pane-left) 6px 1fr`，由 PaneSplitter 驱动。每窗顶栏两行：第一行窗标题 + 窗口级操作（导入/导出/新建/校验/预览/自动分类/刷新/去重/清空/环境/智能夹），第二行筛选行（搜索框 + 状态筛选 + 阅读筛选 + 排序 + 显示方式）。
4. **专注模式（P0-09）**：`html.focus-mode` 类挂在根节点，CSS 控制 `sidebar{display:none}`、`.pane-toolbar-secondary{display:none}`、卡片容器 `--card-size: large`；退出按钮固定在右上、`.btn-ghost` 常驻可见。
5. **弹窗组织**：所有 `<teleport to="body">` 收敛为 `OverlayHost.vue` 单一出口，弹窗由 `useOverlay().open(name, props)` 打开，栈式管理 z-index 与 ESC 关闭。

### 4.2 组件拆分方案

**HomeView.vue（2047 行 → ≤ 400 行）**

```
src/views/HomeView.vue                  仅保留布局编排 + 事件接线
├─ components/shell/TopNavBar.vue       【新增】全站导航 + Spotlight 入口
├─ components/shell/Sidebar.vue         改造：配置数组驱动，6 入口全部接线
├─ components/home/PaneContainer.vue    【新增】双窗 + PaneSplitter 布局
├─ components/home/BulkActionBar.vue    批量操作条（统一按窗选择模型）
├─ components/home/DetailPanel.vue      360px 侧滑详情面板
├─ components/home/SmartFolderBar.vue   智能文件夹入口 + 保存入口
├─ components/home/OverlayHost.vue      【新增】统一浮层出口（唯一 teleport）
└─ composables/
   ├─ useImportExport.js   导入(HTML/CSV/Pocket/JSON/浏览器) + 导出全家桶
   ├─ useValidation.js     链接校验
   ├─ useAutoCategorize.js 自动分类 🤖
   ├─ useDedupe.js         去重预览
   ├─ useKeyboardShortcuts.js  快捷键注册表（原 140 行 onKeydown）
   ├─ useSpotlight.js      Spotlight 搜索评分
   ├─ useHoverPreview.js   悬停预览 + 多标签预览
   ├─ useDragDrop.js       书签/分类拖拽
   └─ useContextMenu.js    右键菜单状态
```

**OrganizerPane.vue（1279 行 → ≤ 300 行）**

```
src/components/OrganizerPane.vue        容器 + 状态装配
├─ components/pane/PaneToolbar.vue      顶栏全部控件（两行）
│  └─ components/pane/ToolbarMenuButton.vue  可复用下拉按钮（导入/导出/显示方式/排序）
├─ components/pane/BookmarkGrid.vue     ★ 唯一渲染器：7 种显示方式只渲染一次
├─ components/pane/PaneStatusBar.vue    计数 + 分页
└─ components/pane/PaneEmptyState.vue   空状态（P2-03）
```

**消除 4 遍重复渲染的做法（P1-02 / P1-03）**

```js
// BookmarkGrid.vue —— 布局只影响容器 class，BookmarkCard 只写一次
const LAYOUT = {
  list:    'grid grid-cols-1 gap-1',
  detail:  'grid grid-cols-1 gap-2',
  content: 'grid grid-cols-1 gap-2',
  tile:    'grid gap-2 grid-cols-[repeat(auto-fill,minmax(180px,1fr))]',
  iconS:   'grid gap-1 grid-cols-[repeat(auto-fill,minmax(96px,1fr))]',
  iconM:   'grid gap-2 grid-cols-[repeat(auto-fill,minmax(120px,1fr))]',
  iconL:   'grid gap-2 grid-cols-[repeat(auto-fill,minmax(150px,1fr))]'
}
const cardHandlers = {              // 10 个事件一次性绑定
  open: onOpen, context: onContext, hover: onHover, leave: onLeave,
  toggle: onToggle, quickNote: onQuickNote, move: onMove,
  tag: onTag, pin: onPin, preview: onPreview
}
```

```html
<div :class="LAYOUT[layout]">
  <BookmarkCard v-for="b in items" :key="b.id" :bookmark="b"
                :layout="layout" :selected="isSelected(b.id)"
                v-on="cardHandlers" />
</div>
```

卡片内部按 `layout` prop 决定信息密度（是否显示描述/URL/标签），不再靠外层复制 4 段模板。

---

## 五、设计令牌落地规范

### 5.1 规则

1. **禁止**在任何组件模板中出现 `slate / gray / zinc / neutral / stone / white / black / red / amber / green / blue` 等**色阶类**（如 `bg-slate-50`、`text-slate-400`、`bg-red-50`）。
2. **禁止**新增 `dark:` 变体用于颜色——11 套主题由 `html.dark` + `html.theme-*` 下的 CSS 变量驱动，`dark:bg-*` 只对 dark 生效，会与 `theme-*` 冲突。
3. 允许保留的 Tailwind 类：布局（`flex/grid/gap/p-*/m-*/w-*/h-*`）、排版（`text-sm/font-medium/truncate`）、交互（`cursor-pointer/transition/select-none`）。
4. 尺寸统一：控件高度用 `--control-height`(32px)，控件圆角 `--radius-control`(5px)，容器/卡片圆角 `--radius-surface`(8px)。
5. 阴影统一：卡片 `.shadow-card`，浮层/弹窗/菜单 `.shadow-glass`；禁止 `shadow-lg/shadow-xl/shadow-2xl`。

### 5.2 替换对照表

| 禁用（裸 Tailwind / dark: 变体） | 替换为（令牌） | 说明 |
| --- | --- | --- |
| `bg-white dark:bg-slate-800` / `bg-white/80 dark:bg-slate-900/80` | `.win-surface` 或 `.glass` | 卡片/面板用 `.win-surface`；侧栏/导航条/浮层用 `.glass` |
| `bg-slate-50 dark:bg-slate-800/50` | `.win-section` | 分区容器 |
| `bg-white/60 dark:bg-slate-700/60`（hover） | `hover:bg-[var(--surface-hover)]` | 行/项 hover |
| `bg-slate-100 dark:bg-slate-700` | `bg-[var(--surface-hover)]` | 同上 |
| `bg-blue-50 text-blue-700` / `bg-accent/10` / `bg-accent-50` | `.chip-accent` | 强调芯片/选中态 |
| `bg-slate-200 dark:bg-slate-600` | `.chip` | 中性芯片 |
| `text-slate-900 dark:text-slate-100` | `text-[var(--text-primary)]` | 主文本 |
| `text-slate-600 dark:text-slate-300` / `text-gray-500` | `text-[var(--text-secondary)]` | 次要文本 |
| `text-slate-400 dark:text-slate-500` | `text-[var(--text-tertiary)]` | 三级/占位文本 |
| `border-slate-200 dark:border-slate-700` | `border-[var(--stroke-subtle)]` | 分隔线/默认描边 |
| `border-slate-300 dark:border-slate-600` | `border-[var(--stroke-strong)]` | 输入框描边/强分隔 |
| `text-accent` / `bg-accent` / `border-accent` / `ring-accent` | **保留**（style.css 已映射到变量） | 已令牌化 |
| `bg-red-50 text-red-600 dark:bg-red-900/30` | `.chip-danger`（P1-09 新增） | 失效/错误 |
| `bg-amber-50 text-amber-700 dark:bg-amber-900/30` | `.chip-warn` | 警告/重定向 |
| `bg-green-50 text-green-700 dark:bg-green-900/30` | `.chip-ok` | 正常 |
| `bg-slate-100 text-slate-600` | `.chip-info` | 未知/未检测 |
| `shadow-lg / shadow-xl / shadow-2xl` | `.shadow-glass`（浮层） / `.shadow-card`（卡片） | 统一阴影层级 |
| `rounded-md` | `rounded-[var(--radius-control)]` | 控件圆角 |
| `rounded-lg` | `rounded-[var(--radius-surface)]` | 容器圆角 |
| `h-8`（按钮/输入框） | `min-h-[var(--control-height)]` 或用 `.btn/.input` 类 | 统一控件高度 |

### 5.3 需补充的令牌（P1-09，写入 `src/style.css`）

```css
:root {
  --status-ok: #0f7b3f;      --status-ok-bg: rgba(15,123,63,.12);
  --status-warn: #9a6700;    --status-warn-bg: rgba(154,103,0,.12);
  --status-dead: #c42b1c;    --status-dead-bg: rgba(196,43,28,.12);
  --status-unknown: #5d5d5d; --status-unknown-bg: rgba(93,93,93,.12);
}
@layer components {
  .chip-ok { @apply chip; background: var(--status-ok-bg); color: var(--status-ok); }
  .chip-warn { @apply chip; background: var(--status-warn-bg); color: var(--status-warn); }
  .chip-danger { @apply chip; background: var(--status-dead-bg); color: var(--status-dead); }
  .chip-info { @apply chip; }
}
html.focus-mode .app-sidebar,
html.focus-mode .pane-toolbar-secondary { display: none; }
```

---

## 六、待确认问题

| # | 问题 | 我的默认建议（未获回复即按此执行） |
| --- | --- | --- |
| Q1 | 顶部导航条是放在 `App.vue`（4 个视图共享）还是仅 HomeView？ | 放 `App.vue`，4 个视图共享，保证任意页面可互相跳转 |
| Q2 | 全局 `searchQuery/statusFilter/readFilter/sortBy` 是否完全废弃？ | 保留给 Spotlight 与 StatsView 使用，仅从**分栏渲染链路**移除；不删除导出，避免破坏 SettingsView |
| P0-04 | 排序 UI 是「字段下拉 + 方向按钮」还是保留复合值下拉？ | 改为「字段下拉 + 方向切换按钮」，最直观且规避复合值解析歧义 |
| Q4 | 智能文件夹入口放哪？ | 右窗 PaneToolbar 增加「📌 智能夹▾」下拉（列出 + 应用 + 删除），同时保留设置页列表 |
| Q5 | 每窗筛选是否持久化？ | 本期**不持久化**（P2-02），保持会话内状态，避免脏数据影响回归 |
| Q6 | 是否需要为重构补自动化测试？ | 至少对 `filteredFor/setPaneSort/smartFolderResults` 补 Vitest（P2-05），其余靠手工回归清单 |
| Q7 | 11 套主题全部要求视觉回归吗？ | 本期必测 `light`（当前主题）+ `dark` + 2 套代表性主题（forest、sakura），其余 8 套做构建与无报错冒烟 |
