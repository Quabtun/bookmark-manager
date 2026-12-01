# 前端三栏工作台：组件树 · 样式系统 · 交互规范

> 目标：把「左右双窗 Total Commander + 卡片内 Emoji 按钮」重构为
> 「导航 / 内容 / 详情」三栏标准工作台，支持全键盘操作与十万级虚拟滚动。
>
> 实现目录：`src/views/HomeView.vue`、`src/components/workbench/`、
> `src/stores/workbench.js`、`src/composables/useVirtualList.js`、`src/style.css`。

---

## 1. 设计原则

1. **一个作用域，一条列表**：任何时候只存在一个「当前视图」（快捷集合 / 文件夹 / 搜索），
   不再有左右两套独立筛选与分页。
2. **内容优先**：列表卡片只保留 Favicon、标题、域名、状态点、星标；
   所有操作收进 Inspector、批量条与工具栏菜单，卡片内不再出现 Emoji 按钮。
3. **键盘等价**：所有高频动作（选择、预览、打开、归档、删除、搜索、全选）都有键位，
   鼠标只是可选的加速器。
4. **渲染与数据解耦**：列表只渲染视口内的行，数据量从 100 到 100000 不改变 DOM 规模。
5. **可逆与克制**：删除默认进回收站；归档、星标、标签、笔记都即时保存且可撤销。

---

## 2. 组件树（Vue 3）

```
App.vue
├─ TopNavBar.vue                  # 仅非首页路由显示（首页由左栏承担导航）
├─ JobStatusBar.vue               # 窗口底部后台任务状态栏 + 日志抽屉
├─ <router-view>
│  └─ HomeView.vue                # 三栏工作台
│     ├─ WorkbenchSidebar.vue     # 左栏 220px / 折叠 56px
│     │  ├─ 品牌区 + 折叠按钮
│     │  ├─ QuickCollections      # 全部 / 未整理 / 待阅读 / 星标 / 失效
│     │  ├─ FolderTree.vue        # 递归，无限级
│     │  │  └─ FolderTree.vue     # 自引用
│     │  └─ FooterNav             # 回收站 / 归档 / 标签 / 健康 / 统计 / 设置
│     │
│     ├─ main.wb-canvas           # 中栏，自适应
│     │  ├─ WorkbenchToolbar.vue  # 搜索 / 布局 / 排序 / 新建 / 更多 / Inspector 开关
│     │  ├─ VirtualBookmarkList.vue
│     │  │  ├─ 表头（table 布局）
│     │  │  └─ BookmarkRow.vue    # list | grid | table 三形态
│     │  │     └─ BookmarkFavicon.vue
│     │  ├─ BulkActionBar.vue     # 选中时浮出
│     │  └─ hints / skeleton / url-drop 覆盖层
│     │
│     ├─ InspectorPanel.vue       # 右栏 320px，可折叠
│     │  ├─ BookmarkFavicon.vue
│     │  ├─ Cover（截图/预览缓存，缺失时渐变封面）
│     │  ├─ CategorySelect.vue    # 分类下拉树
│     │  ├─ TagInput.vue          # 标签 chips + 联想
│     │  ├─ Markdown 笔记（编辑 / 预览）
│     │  └─ 健康状态 + 重新检测
│     │
│     └─ EditModal.vue            # 新建书签（编辑走 Inspector）
│
└─ OverlayHost.vue                # 全局浮层（确认框 / 输入框 / 快照 / 标签管理…）
```

### 状态分层

| 层 | 文件 | 职责 |
| --- | --- | --- |
| 工作台 UI 状态 | `stores/workbench.js` | 集合、分类、搜索、布局、排序、选中、Inspector、批量动作 |
| 书签数据 | `stores/bookmarks.js` | 全量书签、增删改、撤销栈、统计 |
| 分类数据 | `stores/categories.js` | 分类树、排序、移动、后代集合 |
| 虚拟滚动 | `composables/useVirtualList.js` | 行区间、偏移量、滚动定位 |

---

## 3. 布局与样式系统

### 3.1 尺寸令牌

| 令牌 | 值 | 说明 |
| --- | --- | --- |
| `--wb-sidebar-w` | 220px | 左栏展开宽度 |
| `--wb-sidebar-w-collapsed` | 56px | 左栏折叠宽度（仅图标） |
| `--wb-inspector-w` | 320px | 右栏宽度（<1180px 时 288px） |
| `--wb-toolbar-h` | 56px | 顶栏 / Inspector 头部高度 |
| `--wb-row-h` | 60px | 列表行高 |
| `--wb-tile-h` | 176px | 网格卡片行高（含 12px 间距） |
| `--wb-ease` | `cubic-bezier(.2,.7,.3,1)` | 统一缓动 |

### 3.2 字阶与排版

| 用途 | 字号 / 字重 |
| --- | --- |
| 应用标题 / 面板标题 | 13px / 600 |
| 列表标题 | 13px / 500 |
| 正文与表单 | 12.5px / 400 |
| 次级信息（域名、时间、计数） | 10.5–11.5px / 400 |
| 键盘提示 | 10px，等宽数字 |

字体栈：`Inter → Segoe UI Variable Text → Segoe UI → Microsoft YaHei UI`。
中文优先使用系统 UI 字体，避免引入网络字体造成首屏阻塞。

### 3.3 色彩与材质

复用 `style.css` 的 Fluent 2 令牌：

- 画布：`--surface-base`；侧栏/详情：`--surface-subtle` / `--mica`。
- 悬停：`--surface-hover`；选中：`--surface-selected`；强调：`--accent-500`。
- 浮层：`--acrylic` + `--acrylic-blur` + `--shadow-flyout`。
- 状态：`ok` 绿、`redirect` 强调蓝、`warn` 琥珀、`dead` 红、`unknown` 灰。
- 深浅色通过 `html.dark` 的变量覆盖自动生效，组件不写死颜色。

### 3.4 组件形态

| 形态 | 高度 | 结构 | 适用 |
| --- | --- | --- | --- |
| 紧凑列表 | 60px | Favicon · 标题/域名 · 星标 | 日常浏览（默认） |
| 网格卡片 | 164px | 居中 Favicon · 两行标题 · 域名 · 星标 | 视觉浏览 |
| 详细表格 | 44px | 标题 · 域名 · 分类 · 状态 · 日期 · 星标 | 批量核对 |

列表与网格严格只保留「Favicon / 标题 / 域名 / 星标」四项，状态点与分类名只在
详细表格和 Inspector 中出现，避免视觉噪音。

交互态：`hover`（背景微亮）、`selected`（强调色浅底）、`active`（左侧 2px 强调条）。
星标默认隐藏，悬停/选中/已星标时可见，避免视觉噪音。

---

## 4. 核心组件规格

### 4.1 左栏

- **顶部快捷集合**：5 项固定集合，右侧显示计数（仅活跃书签）。
- **文件夹树**：
  - 递归渲染，缩进 12px/级；
  - 双击名称进入行内重命名（Enter 提交、Esc 取消）；
  - 圆点即颜色选择器（原生 `<input type="color">`，点击不触发选中）；
  - 拖拽三段落点：上 28% 之前、下 28% 之后、中间成为子节点；
  - 禁止把父节点拖入自己的子树（`categories.isAncestor`）。
- **底部**：回收站、归档、标签管理、健康诊断、统计、设置。
- **折叠**：宽度 220 → 56，仅保留图标，状态写入 `localStorage`。

### 4.2 中栏工具条

- 搜索框相对**内容画布**绝对居中（`left:50% + translateX(-50%)`），宽度 `clamp(160px, 34%, 520px)`。
- `Ctrl/⌘+K` 聚焦，`Esc` 清空；120ms 防抖后才参与过滤。
- 窄窗口（≤1200px）Inspector 自动改为右侧浮层抽屉，不再挤压画布；≤900px 收起布局分段控件，保证搜索框居中且不与右侧动作重叠。
- 布局分段控件（列表 / 网格 / 表格），选择持久化。
- 排序下拉：最近添加、最早添加、标题、域名、健康优先、常用优先。
- 结果计数、新建按钮、更多菜单（导入导出 / 校验 / 自动分类 / 去重 / 快照 / 分类标签管理）。
- 右侧 Inspector 开关。

### 4.3 Inspector

- 头部：Favicon、域名、分类名、关闭。
- 封面：优先读取已有截图/预览缓存，缺失时按域名哈希生成渐变封面。
- 标题/URL：失焦或 Enter 保存；URL 做 http/https 校验，失败回滚并提示。
- 分类：下拉树（缩进表示层级），选择即手动归类。
- 标签：chips + 输入框，Enter/逗号添加，Backspace 删除末项，带使用频率联想。
- 笔记：Markdown 编辑/预览，500ms 防抖自动保存。
- 健康：状态文字、HTTP 码（持久化在书签的 `statusCode` 字段）、检测时间、重新检测（`validate:one`）。
- 位置：已解析时展示 IP / 国家 / 省州 / 城市 / ISP / 来源（离线库或在线）；未解析时提供「解析」按钮。
- 底部：打开、复制、归档、移入回收站。

### 4.4 批量操作条

选中 ≥1 条时从底部浮出：已选数量、归档、移动到分类、加标签、删除、取消。
批量写走 `bm:updateBatch` / `bm:recycleBatch`，一次 IPC 完成。

---

## 5. 交互伪代码规范

### 5.1 选中模型

```text
onRowClick(bookmark, event):
  if event.shiftKey and activeId:      selectRange(anchor=activeId, to=bookmark.id)
  else if event.ctrlKey or metaKey:    toggleSelect(bookmark.id)
  else:                                selectOne(bookmark.id); inspectorOpen = true

selectRange(from, to):
  indices = visible.map(id)
  [start, end] = sort(indices.indexOf(from), indices.indexOf(to))
  selectedIds = Set(visible[start..end].id)
  activeId = to
```

### 5.2 键盘导航

```text
onKeydown(e):
  if e.target is INPUT/TEXTAREA/SELECT/contentEditable: return   # 不劫持输入
  Ctrl/⌘+K → focusSearch()
  Ctrl/⌘+N → openNewBookmark()
  Ctrl/⌘+A → selectAllVisible()
  ArrowDown → move(+1); scrollActiveIntoView()
  ArrowUp   → move(-1); scrollActiveIntoView()
  Space     → toggleInspector(); if opening and none selected: selectFirst()
  Enter     → openActiveInDefaultBrowser()
  Delete    → 归档（回收站视图内改为永久删除 + 确认）
  Shift+Del → 移入回收站
  Esc       → 清空搜索 → 清空选择 → 关闭 Inspector（逐级）
  /         → focusSearch()
```

### 5.3 虚拟滚动

```text
# 纯函数 computeVirtualRange({scrollTop, viewportHeight, rowHeight, count, overscan})
rowHeight = layout == table ? 44 : layout == grid ? 176 : 60
rowCount  = layout == grid ? ceil(items.length / columns) : items.length

onScroll:
  start = max(0, floor(scrollTop / rowHeight) - overscan)
  end   = min(rowCount, start + ceil(viewportH / rowHeight) + overscan*2)

render:
  <spacer height=start*rowHeight>
  rows[start..end]
  <spacer height=remaining>

scrollToId(id):
  index = layout == grid ? floor(itemIndex / columns) : itemIndex
  if index*rowHeight < scrollTop: scrollTop = index*rowHeight
  else if bottom > viewportBottom: scrollTop = bottom - viewportH
```

网格列数：`max(1, floor((viewportWidth - 24) / 228))`，随容器宽度自适应。
`computeVirtualRange` 是纯函数，单测断言「10 万条时渲染行数 ≤ 视口行数 + 2×overscan」。

### 5.4 文件夹拖拽

```text
onDragStart(node): dataTransfer.setData('text/plain', node.id); dragId = node.id
onDragOver(node, e):
  ratio = (e.clientY - rect.top) / rect.height
  position = ratio < .28 ? 'before' : ratio > .72 ? 'after' : 'inside'
onDrop(node, position):
  if dragId == node.id: return
  if isAncestor(dragId, node.id): toast('不能移动到自己的子文件夹'); return
  if position == 'inside': drag.parentId = node.id; drag.order = lastChildOrder + 1
  else: drag.parentId = node.parentId; reorder siblings around node
  categories.reorder(flatList)   # 单次保存
```

### 5.5 Inspector 自动保存

```text
watch(activeBookmark):
  draft = { title, url, notes }
  cover = screenshot:get(url) ?? preview:image(url) ?? gradient(domain)

saveTitle(): if value != bookmark.title → bm.update(id, { title })
saveUrl():   validate http/https → bm.update(id, { url })
saveCategory(id): bm.update(id, { categoryId: id, _isManual: true })
saveTags(tags):   bm.update(id, { tags })
saveNotes():      debounce 500ms → bm.update(id, { notes })
recheck():        validate:one → bm.update(id, { status, statusCheckedAt })
```

### 5.6 批量操作

```text
archiveSelected(): patchMany(ids, { archived: true })
deleteSelected():  bm:recycleBatch(ids) → 本地标记 recycled
moveSelected(cat): bm:updateBatch(ids × { categoryId, _isManual: true })
addTagToSelected(): 逐条合并 tags → bm:update
```

---

## 6. 性能策略

| 策略 | 效果 |
| --- | --- |
| 固定行高虚拟滚动 | DOM 行数 ≈ 视口行数 + overscan，与总量无关 |
| 搜索 120ms 防抖 | 输入过程不触发排序，避免大列表每键重排 |
| `Intl.Collator` 复用 | 中文标题排序比 `localeCompare` 逐次构造快一个量级 |
| 派生数据全部 `computed` | 只在依赖变化时重算，渲染层不做二次过滤 |
| 分类后代集合按需计算 | 仅选中文件夹时展开子树 id 集合 |
| Favicon 内存缓存 | `ui.getFavicon` 缓存 dataURL，滚动不重复 IPC |
| 笔记 500ms 防抖 | 连续输入只落一次库 |

验证：

- `test/workbench.spec.js`：10 万条数据的作用域过滤 + 排序在 **2s 预算内**通过；
  分类子树计数、快捷集合计数、范围选择、全选均通过。
- `test/virtualList.spec.js`：10 万条时渲染行数 ≤ 视口行数 + 2×overscan；滚动到底部收敛。
- `test/folderDrop.spec.js`：拖入子节点、前后排序、父子环检测、自拖 no-op。
- 浏览器实测：三栏渲染、批量条「已选 2 条」、三种布局、方向键/Space、搜索框相对画布 0px 偏移、
  工具条无重叠、Inspector 位置解析区 —— 全部通过（无 Vue 渲染错误）。
- 前端单测合计 **44 项通过**（5 个 spec 文件）。

---

## 7. 验收清单

- [x] 左右双窗与分栏组件已从路由与代码中移除。
- [x] 卡片内无 Emoji 操作按钮；列表/网格仅 Favicon、标题、域名、星标（状态与分类只在表格和 Inspector）。
- [x] 左栏快捷集合、无限级文件夹、拖拽/重命名/颜色、底部入口齐全。
- [x] 中栏搜索（Ctrl+K）、三种布局、排序、批量悬浮条。
- [x] 虚拟滚动内核，固定行高 + 上下占位块；10 万条渲染窗口有单测约束。
- [x] 右栏 Inspector：封面、标题/URL 编辑、分类树、标签、Markdown 笔记、HTTP 状态码与位置解析。
- [x] 键盘：↑↓、Space、Enter、Delete、Shift+Delete、Ctrl+K、Ctrl+A、Esc。
- [x] 深浅色沿用 Fluent 令牌，侧栏/Inspector 可折叠并持久化；窄窗口 Inspector 自动转为抽屉。
- [x] `npm run build:tauri-fe` 通过；前端单测 **44 项**通过。
