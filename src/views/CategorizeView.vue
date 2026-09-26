<template>
  <div class="h-full flex bg-theme">
    <!-- 侧边栏已自包含：入口动作在组件内部自行派发，此处不再挂任何事件 -->
    <Sidebar />
    <div class="flex-1 flex flex-col min-w-0">
    <!-- 顶栏 -->
    <div class="px-5 py-3 bg-[var(--surface-base)] border-b border-[var(--stroke-subtle)] flex items-center gap-3 shrink-0">
      <router-link to="/" custom v-slot="{ navigate }">
        <button @click="navigate" class="btn-ghost">← 返回</button>
      </router-link>
      <h2 class="text-lg font-semibold">🗂️ 书签分类工作台</h2>
      <span class="text-xs text-slate-400 ml-auto">{{ bm.bookmarks.length }} 个书签 · {{ cats.categories.length }} 个分类</span>
    </div>

    <!-- 步骤条 -->
    <div class="px-5 py-2.5 flex items-center gap-1 glass border-b border-white/30 dark:border-slate-700/50 shrink-0">
      <button v-for="(s, i) in steps" :key="s.key"
              @click="step = s.key"
              :class="['flex items-center gap-2 px-4 py-1.5 rounded-lg text-sm font-medium transition',
                       step === s.key ? 'bg-accent text-white shadow-sm' : 'text-slate-400 hover:text-slate-600 dark:hover:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-700/50']">
        <span :class="['w-5 h-5 rounded-full flex items-center justify-center text-xs',
                        step === s.key ? 'bg-white/30' : 'bg-slate-200 dark:bg-slate-600']">{{ i + 1 }}</span>
        <span>{{ s.icon }} {{ s.label }}</span>
      </button>
      <span v-if="step === 2" class="text-[11px] text-slate-400 ml-auto">提示：拖拽书签到左侧分类可快速分类</span>
    </div>

    <!-- ============ 步骤1: 导入书签 ============ -->
    <div v-show="step === 1" class="flex-1 overflow-y-auto p-6">
      <div class="max-w-3xl mx-auto space-y-5">
        <!-- 浏览器导入 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-1">🌐 从浏览器导入</h3>
          <p class="text-xs text-slate-400 mb-4">自动检测已安装的浏览器，一键导入书签</p>
          <div v-if="detectedBrowsers.length > 0" class="grid grid-cols-1 md:grid-cols-2 gap-3">
            <button v-for="b in detectedBrowsers" :key="b.path"
                    @click="doImport('browser', b)"
                    :disabled="ioLoading"
                    class="flex items-start gap-3 rounded-xl p-4 border border-slate-200/50 dark:border-slate-700/50 hover:border-accent hover:shadow-md transition text-left group disabled:opacity-50">
              <span class="text-2xl">{{ browserIcon(b.name) }}</span>
              <div class="flex-1 min-w-0">
                <div class="text-sm font-medium group-hover:text-accent">从 {{ b.name }} 导入</div>
                <div class="text-xs text-slate-400 mt-0.5 truncate">{{ b.path }}</div>
              </div>
            </button>
          </div>
          <div v-else class="text-sm text-slate-400 py-4 text-center">未检测到已安装的浏览器</div>
        </section>

        <!-- 文件导入 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-1">📄 从文件导入</h3>
          <p class="text-xs text-slate-400 mb-4">支持多种格式的书签文件</p>
          <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
            <button @click="doImport('html')" :disabled="ioLoading"
                    class="io-card group">
              <span class="text-2xl">🌐</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">书签 HTML 文件</div><div class="text-xs text-slate-400 mt-0.5">浏览器导出的标准 HTML</div></div>
            </button>
            <button @click="doImport('json')" :disabled="ioLoading"
                    class="io-card">
              <span class="text-2xl">💾</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">JSON 备份</div><div class="text-xs text-slate-400 mt-0.5">从本应用导出的备份</div></div>
            </button>
            <button @click="doImport('csv')" :disabled="ioLoading"
                    class="io-card">
              <span class="text-2xl">📊</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">CSV 文件</div><div class="text-xs text-slate-400 mt-0.5">含 url 列的 CSV</div></div>
            </button>
            <button @click="doImport('pocket')" :disabled="ioLoading"
                    class="io-card">
              <span class="text-2xl">🔖</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">Pocket CSV</div><div class="text-xs text-slate-400 mt-0.5">Pocket 导出的 CSV</div></div>
            </button>
          </div>
        </section>

        <!-- 导入结果 -->
        <section v-if="importResult" class="glass rounded-lg p-5">
          <div class="flex items-center gap-3 mb-3">
            <span class="text-2xl">✅</span>
            <div>
              <div class="font-medium">导入成功</div>
              <div class="text-xs text-slate-400">从 {{ importResult.source }} 导入了 {{ importResult.imported }} 个书签</div>
            </div>
          </div>
          <button @click="step = 2" class="btn-accent text-sm">下一步：分类整理 →</button>
        </section>

        <div v-if="bm.bookmarks.length > 0 && !importResult" class="text-center">
          <button @click="step = 2" class="btn-ghost text-sm">已有 {{ bm.bookmarks.length }} 个书签，跳到分类整理 →</button>
        </div>
      </div>
    </div>

    <!-- ============ 步骤2: 分类整理 ============ -->
    <div v-show="step === 2" class="flex-1 min-h-0 p-3">
      <div class="h-full grid gap-0" :style="organizerGridStyle">
        <OrganizerPane
          side="left"
          @new-folder="onNewFolderInPane('left')"
          @import-html="importHtml"
          @add="openQuickAdd"
          @manage-categories="showCatMgr = true"
        />
        <div class="w-1.5 cursor-col-resize bg-[var(--stroke-subtle)]/60 hover:bg-accent/40 transition" title="等宽分隔条"></div>
        <OrganizerPane
          side="right"
          @new-folder="onNewFolderInPane('right')"
          @add="openQuickAdd"
          @manage-categories="showCatMgr = true"
        />
      </div>
    </div>

    <CategoryManager v-if="showCatMgr" v-model="showCatMgr" />

    <!-- ============ 步骤3: 导出到浏览器 ============ -->
    <div v-show="step === 3" class="flex-1 overflow-y-auto p-6">
      <div class="max-w-3xl mx-auto space-y-5">
        <!-- 导出单个分类 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-1">📁 导出单个分类</h3>
          <p class="text-xs text-slate-400 mb-4">选择一个分类，导出为浏览器可导入的 HTML 文件（含子分类文件夹）</p>
          <div class="grid grid-cols-1 md:grid-cols-2 gap-2">
            <button v-for="c in cats.sorted" :key="c.id"
                    @click="exportCategory(c)"
                    :disabled="catCount(c.id) === 0"
                    class="flex items-center gap-2 rounded-lg p-2.5 border border-slate-200/50 dark:border-slate-700/50 hover:border-accent transition text-left disabled:opacity-40">
              <span>{{ c.icon || '📁' }}</span>
              <span class="flex-1 text-sm truncate">{{ c.name }}</span>
              <span class="text-xs text-slate-400">{{ catCount(c.id) }} 个</span>
              <span class="text-xs text-accent">导出</span>
            </button>
          </div>
        </section>

        <!-- 导出全部 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-1">📤 导出全部书签</h3>
          <p class="text-xs text-slate-400 mb-4">将所有书签导出为多种格式</p>
          <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
            <button @click="exportHtml" class="io-card">
              <span class="text-2xl">🌐</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">Chrome 书签 HTML</div><div class="text-xs text-slate-400 mt-0.5">标准格式，可导入所有浏览器</div></div>
            </button>
            <button @click="exportStyledHtml" class="io-card">
              <span class="text-2xl">🎨</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">带样式网页</div><div class="text-xs text-slate-400 mt-0.5">可视化书签页面</div></div>
            </button>
            <button @click="exportJson" class="io-card">
              <span class="text-2xl">💾</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">JSON 备份</div><div class="text-xs text-slate-400 mt-0.5">完整数据备份</div></div>
            </button>
            <button @click="exportMarkdown" class="io-card">
              <span class="text-2xl">📝</span>
              <div class="flex-1"><div class="text-sm font-medium group-hover:text-accent">Markdown</div><div class="text-xs text-slate-400 mt-0.5">按分类组织的文档</div></div>
            </button>
          </div>
        </section>

        <!-- 导入到浏览器指引 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-1">🔌 导入到浏览器</h3>
          <p class="text-xs text-slate-400 mb-4">将导出的 HTML 文件导入到浏览器</p>
          <div class="space-y-3">
            <div class="step-item"><span class="step-num">1</span><span class="text-sm">点击上方「Chrome 书签 HTML」或单个分类的「导出」，生成 HTML 文件</span></div>
            <div class="step-item">
              <span class="step-num">2</span>
              <div class="text-sm flex-1">
                <span>在浏览器书签管理器中选择「导入书签」</span>
                <div class="mt-1.5 flex flex-wrap gap-2">
                  <button @click="openUrl('chrome://bookmarks')" class="chip text-xs hover:ring-1 hover:ring-accent">Chrome</button>
                  <button @click="openUrl('edge://favorites')" class="chip text-xs hover:ring-1 hover:ring-accent">Edge</button>
                  <button @click="openUrl('about:bookmarks')" class="chip text-xs hover:ring-1 hover:ring-accent">Firefox</button>
                </div>
              </div>
            </div>
            <div class="step-item"><span class="step-num">3</span><span class="text-sm">选择导出的 HTML 文件，浏览器将自动导入所有书签和分类文件夹</span></div>
          </div>
        </section>

        <div class="text-center pt-2">
          <button @click="step = 2" class="btn-ghost text-sm">← 返回分类整理</button>
        </div>
      </div>
    </div>

    <!-- 镜像分类 / 加载遮罩 / 结果弹窗 / 快速添加 均已上浮到 OverlayHost，见 overlayRegistry -->
    <ContextMenu
      :open="bookmarkContext.visible"
      :x="bookmarkContext.x"
      :y="bookmarkContext.y"
      :items="bookmarkContextItems"
      @close="bookmarkContext.visible = false"
      @select="item => item.action?.()"
    />
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted, onUnmounted, watch } from 'vue'
import ContextMenu from '../components/ContextMenu.vue'
import OrganizerPane from '../components/OrganizerPane.vue'
import CategoryManager from '../components/CategoryManager.vue'
import Sidebar from '../components/Sidebar.vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useUiStore } from '../stores/ui.js'
import { useViewStateStore } from '../stores/viewState.js'
import { useOverlay } from '../composables/useOverlay.js'

const bm = useBookmarksStore()
const cats = useCategoriesStore()
const ui = useUiStore()
const viewState = useViewStateStore()
const overlay = useOverlay()

// 导入结果 ref（供 importHtml 用）
const importResultLocal = ref(null)

// 左窗 OrganizerPane 的「导入」：复用 HomeView 的导入流程
async function importHtml() {
  importResultLocal.value = { loading: true, source: '导入 HTML 书签' }
  let r
  try { r = await getDesktopApi().invoke('io:importHtml') } catch(e) { importResultLocal.value = null; if(window.$toast) window.$toast('导入失败: ' + (e.message||e), 'error'); return }
  importResultLocal.value = null
  if (!r || r.canceled) return
  if (r.error) { if (window.$toast) window.$toast('导入失败: ' + r.error, 'error'); return }
  if (r.imported > 0) {
    await bm.load()
    await cats.load()
    if (window.$toast) window.$toast(`成功导入 ${r.imported} 个书签`, 'success')
  }
}

// 步骤2 双窗等宽布局（不再允许拖拽）
const organizerGridStyle = computed(() => ({
  gridTemplateColumns: '1fr 6px 1fr'
}))
const showCatMgr = ref(false)

// 新建文件夹：Electron 不支持原生 prompt，统一走应用内浮层输入框（P1-08）
function onNewFolderInPane(side) {
  const sel = side === 'left' ? viewState.organizer.leftSelectedKey : viewState.organizer.rightSelectedKey
  const parentId = sel && sel !== 'all' && sel !== 'unclassified' ? sel : null
  overlay.open('prompt', {
    title: '新建文件夹',
    label: '文件夹名称',
    placeholder: '输入文件夹名称',
    onSubmit: (rawName) => createFolderInPane(side, rawName, parentId)
  })
}

async function createFolderInPane(side, name, parentId) {
  const trimmed = String(name || '').trim()
  if (!trimmed) return
  const created = await cats.add({ name: trimmed, icon: '📁', color: '#64748b', parentId, tags: [], origin: 'manual' })
  if (created && created.id) {
    // 自动展开父节点
    if (parentId) {
      const set = new Set(viewState.organizer.rightExpandedIds)
      set.add(parentId)
      viewState.organizer.rightExpandedIds = [...set]
    }
    // 同步选中到新建的文件夹
    try { viewState.selectRight(created.id) } catch {}
    window.$toast?.(`文件夹「${trimmed}」已创建`, 'success')
  }
}

// ---- 快速添加书签（与 HomeView 同款，走 OverlayHost 的 quickAdd 浮层） ----
async function openQuickAdd() {
  let clipboardUrl = ''
  try {
    clipboardUrl = await navigator.clipboard.readText()
    if (!clipboardUrl || !clipboardUrl.trim().startsWith('http')) {
      clipboardUrl = ''
    } else {
      clipboardUrl = clipboardUrl.trim()
    }
  } catch { /* 权限被拒就忽略 */ }
  overlay.open('quickAdd', { url: clipboardUrl, onSubmit: submitQuickAdd })
}

/**
 * QuickAddDialog 提交回调。
 * @param {{url: string, title?: string}} payload
 */
async function submitQuickAdd(payload) {
  const url = String(payload?.url || '').trim()
  if (!url) return false
  const title = String(payload?.title || '').trim() || url
  // 优先选当前右侧打开的手动分类；否则放入「未分类」
  const rkey = viewState.organizer.rightSelectedKey
  let categoryId = null
  if (rkey && rkey !== 'all' && rkey !== 'unclassified' && !rkey.startsWith('smart:')) {
    categoryId = rkey
  }
  await bm.add({ url, title, categoryId, manualSet: true })
  window.$toast?.('书签已添加', 'success')
}

// ---- 步骤 ----
const steps = [
  { key: 1, label: '导入书签', icon: '📥' },
  { key: 2, label: '分类整理', icon: '🗂️' },
  { key: 3, label: '导出到浏览器', icon: '📤' }
]
const step = ref(1)

// ---- favicon 缓存 ----
const faviconUrls = ref(new Map())
async function loadFavicons(list) {
  for (const b of list) {
    if (b.favicon && !faviconUrls.value.has(b.favicon)) {
      const url = await ui.getFavicon(b.favicon)
      if (url) {
        const m = new Map(faviconUrls.value)
        m.set(b.favicon, url)
        faviconUrls.value = m
      }
    }
  }
}

// ---- 分类管理 ----
const selectedCatId = ref('all')
const expandedCat = ref(null)
const dragOverCat = ref(null)
const searchQ = ref('')
const statusFilter = ref('all')
const selectedIds = ref(new Set())
const bookmarkContext = ref({ visible: false, x: 0, y: 0, bookmarkId: null })
const bookmarkContextItems = computed(() => {
  const bookmark = bm.getById(bookmarkContext.value.bookmarkId)
  if (!bookmark) return []
  return [
    { type: 'heading', label: bookmark.title || bookmark.url },
    { id: 'select', label: '选择书签', icon: '✓', action: () => toggleSelect(bookmark.id) },
    { id: 'copy-url', label: '复制 URL', icon: '⧉', action: () => { navigator.clipboard.writeText(bookmark.url); window.$toast('URL 已复制', 'success') } },
    { id: 'toggle-pin', label: bookmark.pinned ? '取消置顶' : '置顶', icon: '☆', action: () => bm.togglePin(bookmark.id) },
    { type: 'separator' },
    { id: 'delete', label: '移入回收站', icon: '×', danger: true, action: () => bm.remove(bookmark.id) }
  ]
})
function openBookmarkMenu(bookmark, event) {
  bookmarkContext.value = { visible: true, x: event.clientX, y: event.clientY, bookmarkId: bookmark.id }
}
const batchCatId = ref('')
const tagInputs = ref({})
const tagInputVals = ref({})

const unclassifiedCount = computed(() => bm.bookmarks.filter(b => !b.categoryId && !b.recycled && !b.archived).length)

function catCount(catId) {
  return bm.bookmarks.filter(b => b.categoryId === catId && !b.recycled && !b.archived).length
}

function catRowClass(id) {
  return ['w-full flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-sm transition cursor-pointer',
          selectedCatId.value === id ? 'bg-accent text-white' : 'hover:bg-slate-200/60 dark:hover:bg-slate-700/50']
}

const filteredList = computed(() => {
  let list = bm.bookmarks.filter(b => !b.recycled && !b.archived)
  if (selectedCatId.value === 'unclassified') {
    list = list.filter(b => !b.categoryId)
  } else if (selectedCatId.value !== 'all') {
    list = list.filter(b => b.categoryId === selectedCatId.value)
  }
  if (statusFilter.value !== 'all') {
    list = list.filter(b => (b.status || 'unknown') === statusFilter.value)
  }
  const q = searchQ.value.trim().toLowerCase()
  if (q) {
    list = list.filter(b =>
      (b.title || '').toLowerCase().includes(q) ||
      (b.url || '').toLowerCase().includes(q) ||
      (b.tags || []).some(t => t.toLowerCase().includes(q))
    )
  }
  return [...list].sort((a, b) => {
    if (a.pinned && !b.pinned) return -1
    if (!a.pinned && b.pinned) return 1
    return (b.addedAt || 0) - (a.addedAt || 0)
  })
})
watch(filteredList, (list) => loadFavicons(list.slice(0, 30)), { immediate: true })

function toggleSelect(id) {
  const s = new Set(selectedIds.value)
  if (s.has(id)) s.delete(id)
  else s.add(id)
  selectedIds.value = s
}

function onDragStart(e, id) {
  e.dataTransfer.setData('text/bookmark-id', id)
  e.dataTransfer.effectAllowed = 'move'
  window.__dragBookmarkId = id
}
function onDragEnd() {
  dragOverCat.value = null
  window.__dragBookmarkId = null
}
function onDropToCat(e, catId) {
  e.preventDefault()
  dragOverCat.value = null
  const bmId = e.dataTransfer.getData('text/bookmark-id') || window.__dragBookmarkId
  window.__dragBookmarkId = null
  if (bmId) {
    bm.moveToCategory(bmId, catId, { manual: true })
    window.$toast('已移动到分类', 'success')
  }
}

async function onCatChange(id, catId) {
  await bm.moveToCategory(id, catId || null, { manual: true })
  window.$toast('分类已更新', 'success')
}

async function doBatchMove() {
  if (!batchCatId.value) return
  const ids = [...selectedIds.value]
  const target = batchCatId.value === '__unclassified__' ? null : batchCatId.value
  for (const id of ids) {
    await bm.moveToCategory(id, target, { manual: true })
  }
  window.$toast(`已分类 ${ids.length} 个书签`, 'success')
  selectedIds.value = new Set()
  batchCatId.value = ''
}

// ---- 分类 CRUD ----
async function onNewCategory() {
  const newCat = await cats.add({ name: '新分类', icon: '📁', color: '#64748b', tags: [] })
  expandedCat.value = newCat.id
  selectedCatId.value = newCat.id
  window.$toast('已创建新分类', 'success')
}

async function onCatUpdate(c) {
  await cats.update(c.id, { icon: c.icon, name: c.name, color: c.color })
}

function addCatTag(c) {
  const val = (tagInputVals.value[c.id] || '').trim()
  if (!val) return
  if (!c.tags) c.tags = []
  if (!c.tags.includes(val)) c.tags.push(val)
  tagInputVals.value[c.id] = ''
  cats.update(c.id, { tags: [...c.tags] })
}

function removeCatTag(c, ti) {
  c.tags.splice(ti, 1)
  cats.update(c.id, { tags: [...(c.tags || [])] })
}

async function deleteCategory(c) {
  if (!confirm(`删除分类「${c.name}」？该分类下的书签将变为未分类。`)) return
  await cats.remove(c.id)
  for (const b of bm.bookmarks) {
    if (b.categoryId === c.id) {
      bm.update(b.id, { categoryId: null, manualCategoryId: null, manualSet: false }).catch(() => {})
    }
  }
  if (selectedCatId.value === c.id) selectedCatId.value = 'all'
  window.$toast('已删除分类', 'info')
}

// ---- 镜像分类（走 OverlayHost 的 mirror 浮层） ----
function mirrorCategory(c) {
  overlay.open('mirror', {
    sourceId: c.id,
    sourceName: c.name,
    defaultName: c.name + ' (镜像)',
    categories: cats.sorted.filter((x) => x.id !== c.id),
    onSubmit: doMirror
  })
}

/**
 * MirrorCategoryDialog 提交回调。
 * @param {{sourceId: string, name?: string, targetId?: string, copyBookmarks?: boolean}} payload
 */
async function doMirror(payload) {
  const source = cats.byId[payload?.sourceId]
  if (!source) return
  let targetId = payload?.targetId
  // 如果未选目标，创建新分类
  if (!targetId) {
    const newCat = await cats.add({
      name: payload?.name || source.name + ' (镜像)',
      icon: source.icon,
      color: source.color,
      tags: [...(source.tags || [])]
    })
    targetId = newCat.id
  } else {
    // 已有目标分类：同步标签
    const target = cats.byId[targetId]
    if (target) {
      const mergedTags = new Set([...(target.tags || []), ...(source.tags || [])])
      await cats.update(targetId, { tags: [...mergedTags] })
    }
  }
  // 复制书签
  if (payload?.copyBookmarks) {
    const sourceBms = bm.bookmarks.filter(b => b.categoryId === source.id && !b.recycled)
    for (const b of sourceBms) {
      await bm.moveToCategory(b.id, targetId, { manual: true })
    }
    window.$toast(`已镜像 ${sourceBms.length} 个书签`, 'success')
  } else {
    window.$toast('已镜像分类结构（含标签）', 'success')
  }
}

// ---- 分类状态保存/恢复（快照）----
const showSnapshots = ref(false)
const snapshots = ref([])

async function loadSnapshots() {
  try { snapshots.value = await window.api.invoke('snap:list') || [] } catch { snapshots.value = [] }
}

async function saveCategoryState() {
  const active = bm.bookmarks.filter(b => !b.recycled)
  if (active.length === 0) { window.$toast('没有书签可保存', 'warn'); return }
  const name = '分类状态 ' + new Date().toLocaleString('zh-CN', { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' })
  try {
    const snap = await window.api.invoke('snap:create', JSON.parse(JSON.stringify(active)), { name, kind: 'manual' })
    window.$toast(`已保存当前分类状态（${snap.count} 个书签）`, 'success')
    await loadSnapshots()
    showSnapshots.value = true
  } catch (e) { window.$toast('保存失败: ' + (e.message || e), 'error') }
}

async function restoreCategoryState(snapId) {
  if (!confirm('恢复分类状态将覆盖当前所有书签的分类，是否继续？')) return
  const r = await window.api.invoke('snap:restore', snapId)
  if (r && r.restored) {
    await bm.load()
    window.$toast(`已恢复 ${r.restored} 个书签的分类状态`, 'success')
  }
}

async function deleteSnapshot(id) {
  await window.api.invoke('snap:delete', id)
  await loadSnapshots()
  window.$toast('快照已删除', 'info')
}

// ---- 阅读状态 ----
async function cycleReadStatus(id) {
  const b = bm.getById(id)
  if (!b) return
  const next = { unread: 'reading', reading: 'done', done: 'unread' }[b.readStatus || 'unread'] || 'unread'
  await bm.setReadStatus(id, next)
}
function readStatusIcon(s) { return { unread: '📖', reading: '👓', done: '✅' }[s || 'unread'] || '📖' }
function readStatusText(s) { return { unread: '未读', reading: '读中', done: '已读' }[s || 'unread'] || '未读' }
function readStatusClass(s) {
  return { unread: 'text-slate-400 bg-slate-100 dark:bg-slate-700', reading: 'text-amber-600 bg-amber-100 dark:bg-amber-900/30', done: 'text-green-600 bg-green-100 dark:bg-green-900/30' }[s || 'unread']
}

// ---- 导入 ----
const ioLoading = ref(false)
const ioLoadingText = ref('')
const detectedBrowsers = ref([])
const importResult = ref(null)

// 加载遮罩：ioLoading 仍作为按钮 disabled 的唯一判据，
// 由 watch 同步到 OverlayHost 的 loading 浮层（closable:false，任务中不可被 ESC 关掉）。
let loadingId = 0
watch(ioLoading, (on) => {
  if (on) {
    loadingId = overlay.open('loading', { text: ioLoadingText.value }, { closable: false })
  } else if (loadingId) {
    overlay.close(loadingId)
    loadingId = 0
  }
})
onUnmounted(() => {
  if (loadingId) overlay.close(loadingId)
})

function getDesktopApi() {
  if (!window.api || typeof window.api.invoke !== 'function') {
    throw new Error('桌面功能不可用：请从书签管理器桌面应用启动后再导入，勿直接在浏览器中打开开发地址或 HTML 文件')
  }
  return window.api
}

async function doImport(type, browser) {
  ioLoading.value = true
  const channels = { html: 'io:importHtml', json: 'io:importJson', csv: 'io:importCsv', pocket: 'io:importPocketCsv', browser: 'io:importFromBrowser' }
  ioLoadingText.value = type === 'browser' ? `正在从 ${browser.name} 导入…` : '正在导入…'
  try {
    const r = type === 'browser' ? await getDesktopApi().invoke(channels.browser, browser.path) : await getDesktopApi().invoke(channels[type])
    ioLoading.value = false
    if (!r || r.canceled) return
    if (r.error) { showResult('导入失败', '❌', r.error); return }
    if (r.imported > 0) {
      await bm.load()
      await cats.load()
      importResult.value = { source: type === 'browser' ? browser.name : type.toUpperCase(), imported: r.imported, skipped: r.skipped || 0 }
      window.$toast(`成功导入 ${r.imported} 个书签`, 'success')
    } else if (r.parsed === 0) {
      showResult('导入结果', '📭', '未找到有效的书签')
    }
  } catch (e) { ioLoading.value = false; showResult('错误', '❌', '导入失败: ' + (e.message || e)) }
}

// ---- 导出 ----
async function exportCategory(c) {
  ioLoadingText.value = `正在导出分类「${c.name}」…`
  ioLoading.value = true
  try {
    const r = await window.api.invoke('io:exportCategory', c.id)
    ioLoading.value = false
    if (!r || r.canceled) return
    if (r.error) { showResult('导出失败', '❌', r.error); return }
    if (r.exported) {
      showResult('导出完成', '📤', `已导出分类「${c.name}」`, [`文件: ${r.path}`, `共 ${r.count} 个书签`])
    }
  } catch (e) { ioLoading.value = false; showResult('错误', '❌', '导出失败: ' + (e.message || e)) }
}

async function exportHtml() {
  ioLoadingText.value = '正在导出 Chrome 书签 HTML…'
  ioLoading.value = true
  try {
    const r = await window.api.invoke('io:exportHtml')
    ioLoading.value = false
    if (!r || r.canceled) return
    if (r.error) { showResult('导出失败', '❌', r.error); return }
    if (r.exported) showResult('导出完成', '📤', '已导出为 Chrome 书签 HTML', [`文件: ${r.path || 'bookmarks.html'}`, `共 ${bm.bookmarks.length} 个书签`])
  } catch (e) { ioLoading.value = false; showResult('错误', '❌', '导出失败: ' + (e.message || e)) }
}

async function exportJson() {
  ioLoadingText.value = '正在导出 JSON 备份…'
  ioLoading.value = true
  try {
    const r = await window.api.invoke('io:exportJson')
    ioLoading.value = false
    if (!r || r.canceled) return
    if (r.error) { showResult('导出失败', '❌', r.error); return }
    if (r.exported) showResult('导出完成', '💾', '已导出 JSON 备份', [`文件: ${r.path || 'backup.json'}`, `共 ${bm.bookmarks.length} 个书签`])
  } catch (e) { ioLoading.value = false; showResult('错误', '❌', '导出失败: ' + (e.message || e)) }
}

async function exportStyledHtml() {
  ioLoadingText.value = '正在导出带样式网页…'
  ioLoading.value = true
  try {
    const r = await window.api.invoke('io:exportStyledHtml')
    if (!r || r.canceled) return
    if (r.error) { showResult('导出失败', '❌', r.error); return }
    if (r.exported) showResult('导出完成', '🌐', '已导出为带样式的网页文件', [`文件: ${r.path}`, `共 ${bm.bookmarks.length} 个书签`])
  } catch (e) { showResult('错误', '❌', '导出失败: ' + (e.message || e)) }
  finally { ioLoading.value = false }
}

async function exportMarkdown() {
  ioLoadingText.value = '正在导出 Markdown…'
  ioLoading.value = true
  try {
    const r = await window.api.invoke('io:exportMarkdown')
    if (!r || r.canceled) return
    if (r.error) { showResult('导出失败', '❌', r.error); return }
    if (r.exported) showResult('导出完成', '📝', '已导出为 Markdown 文件', [`文件: ${r.path}`, `共 ${bm.bookmarks.length} 个书签`])
  } catch (e) { showResult('错误', '❌', '导出失败: ' + (e.message || e)) }
  finally { ioLoading.value = false }
}

// ---- 工具函数 ----
function showResult(title, icon, message, details = []) {
  overlay.open('result', { title, icon, message, details })
}

function downloadBlob(content, filename, type) {
  const blob = new Blob([content], { type: type + ';charset=utf-8' })
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  a.click()
  URL.revokeObjectURL(url)
}

function today() { return new Date().toISOString().slice(0, 10) }

function browserIcon(name) {
  const n = (name || '').toLowerCase()
  if (n.includes('chrome')) return '🌐'
  if (n.includes('edge')) return '🟦'
  if (n.includes('firefox')) return '🦊'
  return '🌐'
}

async function openUrl(url) { await window.api.invoke('browser:open', url) }

function host(url) { try { return new URL(url).hostname } catch { return url || '' } }
function letter(s) { return (s || '?').charAt(0).toUpperCase() }
function letterColor(s) {
  const colors = ['#6366f1', '#8b5cf6', '#ec4899', '#f59e0b', '#10b981', '#06b6d4', '#3b82f6', '#ef4444']
  let hash = 0
  for (let i = 0; i < (s || '').length; i++) hash = s.charCodeAt(i) + ((hash << 5) - hash)
  return colors[Math.abs(hash) % colors.length]
}
function statusDotClass(status) {
  return { ok: 'bg-green-500', warn: 'bg-amber-500', dead: 'bg-red-500', redirect: 'bg-blue-500', unknown: 'bg-slate-400' }[status || 'unknown'] || 'bg-slate-400'
}
function statusText(status) {
  return { ok: '正常', warn: '异常', dead: '失效', redirect: '重定向', unknown: '未知' }[status || 'unknown'] || '未知'
}

// ---- 初始化 ----
onMounted(async () => {
  if (!bm.loaded) await bm.load()
  if (!cats.loaded) await cats.load()
  if (!viewState.loaded) viewState.load()
  await loadSnapshots()
  try {
    const r = await window.api.invoke('io:detectBrowsers')
    detectedBrowsers.value = (r || []).filter(b => b.path)
  } catch { /* ignore */ }
})
</script>

<style scoped>
.fade-enter-active, .fade-leave-active { transition: opacity 0.2s; }
.fade-enter-from, .fade-leave-to { opacity: 0; }
.io-card {
  display: flex;
  align-items: flex-start;
  gap: 0.75rem;
  border-radius: 0.75rem;
  padding: 1rem;
  border: 1px solid rgba(148, 163, 184, 0.2);
  transition: all 0.2s;
  text-align: left;
}
.io-card:hover { border-color: var(--accent-500); box-shadow: 0 4px 12px rgba(0,0,0,0.08); }
.io-card:disabled { opacity: 0.5; }
.step-item {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  border-radius: 0.75rem;
  padding: 0.75rem;
  background: rgba(248, 250, 252, 0.8);
}
.dark .step-item { background: rgba(51, 65, 85, 0.3); }
.step-num {
  width: 1.5rem;
  height: 1.5rem;
  border-radius: 50%;
  background: var(--accent-500);
  color: white;
  font-size: 0.75rem;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}
</style>
