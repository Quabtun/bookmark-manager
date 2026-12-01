<template>
  <aside class="wb-sidebar" :data-collapsed="collapsed">
    <!-- 固定顶栏：环境切换器 / 折叠态环境徽章 -->
    <header class="wb-sidebar__header">
      <template v-if="collapsed">
        <button
          ref="wsBtn"
          class="wb-env-badge"
          :style="{ background: workspace.currentColor }"
          :title="`${workspace.currentName} · ${workspace.current?.bookmarkCount || 0} 条书签`"
          @click.stop="toggleWorkspaceMenu"
        >
          {{ envInitial }}
        </button>
        <button class="wb-icon-btn" title="展开侧栏" @click="toggleCollapsed">
          <FluentIcon name="chevronRight" :size="14" />
        </button>
      </template>
      <template v-else>
        <div class="wb-workspace">
          <button ref="wsBtn" class="wb-workspace__btn" @click.stop="toggleWorkspaceMenu">
            <span
              class="wb-workspace__mark"
              :style="{ background: workspace.currentColor }"
            ></span>
            <span v-if="envIcon" class="wb-workspace__icon" :title="envIcon">{{ envIcon }}</span>
            <span class="wb-workspace__name">{{ workspace.currentName }}</span>
            <FluentIcon
              name="chevronRight"
              :size="12"
              class="wb-workspace__chevron"
              :data-open="wsOpen"
            />
          </button>
          <button class="wb-icon-btn wb-workspace__collapse" title="收起侧栏" @click="toggleCollapsed">
            <FluentIcon name="chevronLeft" :size="14" />
          </button>
        </div>
      </template>
    </header>

    <div class="wb-sidebar__scroll">
      <!-- 智能视图（可折叠） -->
      <nav v-if="!collapsed" class="wb-sidebar__group">
        <button class="wb-sidebar__heading wb-sidebar__heading--toggle" @click="viewsOpen = !viewsOpen">
          <FluentIcon name="chevronRight" :size="11" class="wb-sidebar__chevron" :data-open="viewsOpen" />
          <span>智能视图</span>
        </button>
        <Transition name="wb-collapse">
          <div v-if="viewsOpen" class="wb-collapse">
            <div class="wb-sidebar__views">
              <button
                v-for="item in QUICK_COLLECTIONS"
                :key="item.id"
                class="wb-nav-item"
                :data-active="wb.collection === item.id && !wb.categoryId"
                :data-drop="collectionDropId === item.id ? 'true' : ''"
                @click="selectCollection(item.id)"
                @dragenter.prevent="onCollectionDragOver($event, item.id)"
                @dragover.prevent="onCollectionDragOver($event, item.id)"
                @dragleave="onCollectionDragLeave($event, item.id)"
                @drop.prevent.stop="onCollectionDrop($event, item.id)"
              >
                <FluentIcon :name="item.icon" :size="16" />
                <span class="flex-1 truncate">{{ item.label }}</span>
                <span
                  v-if="wb.counts[item.id]"
                  class="wb-nav-count"
                  :class="{
                    'wb-nav-count--danger': item.id === 'dead' || item.id === 'risky',
                    'wb-nav-count--warn': item.id === 'duplicates',
                    'wb-nav-count--local': item.id === 'local',
                    'wb-nav-count--proxy': item.id === 'proxy'
                  }"
                >{{ wb.counts[item.id] }}</span>
              </button>
            </div>
          </div>
        </Transition>
      </nav>

      <nav v-else class="wb-sidebar__group wb-sidebar__group--icons">
        <button
          v-for="item in QUICK_COLLECTIONS"
          :key="item.id"
          class="wb-nav-item wb-nav-item--icon"
          :class="{ 'is-active': wb.collection === item.id && !wb.categoryId }"
          :title="`${item.label}${wb.counts[item.id] ? ' · ' + wb.counts[item.id] : ''}`"
          :data-drop="collectionDropId === item.id ? 'true' : ''"
          @click="selectCollection(item.id)"
          @dragenter.prevent="onCollectionDragOver($event, item.id)"
          @dragover.prevent="onCollectionDragOver($event, item.id)"
          @dragleave="onCollectionDragLeave($event, item.id)"
          @drop.prevent.stop="onCollectionDrop($event, item.id)"
        >
          <FluentIcon :name="item.icon" :size="16" />
        </button>
      </nav>

      <!-- 文件夹树 -->
      <div v-if="!collapsed" class="wb-sidebar__group wb-sidebar__group--folders">
        <div class="wb-sidebar__heading">
          <span>文件夹</span>
          <button
            class="wb-icon-btn"
            :title="expandedIds.size ? '全部折叠' : '全部展开'"
            @click="toggleAllFolders"
          >
            <FluentIcon
              name="chevronRight"
              :size="12"
              class="wb-sidebar__chevron"
              :data-open="expandedIds.size > 0"
            />
          </button>
          <button class="wb-icon-btn" title="新建文件夹" @click="newFolder(null)">
            <FluentIcon name="plus" :size="13" />
          </button>
        </div>
        <div v-if="cats.categories.length > 10" class="wb-tree-filter">
          <FluentIcon name="search" :size="12" />
          <input
            v-model="folderFilter"
            class="wb-tree-filter__input"
            placeholder="筛选文件夹（支持拼音）"
          />
          <Transition name="fade">
            <button v-if="folderFilter" class="wb-tree-filter__clear" title="清空" @click="folderFilter = ''">
              <FluentIcon name="close" :size="11" />
            </button>
          </Transition>
        </div>
        <FolderTree
          v-if="treeNodes.length"
          :nodes="treeNodes"
          :selected-id="wb.categoryId || ''"
          :expanded-ids="effectiveExpandedIds"
          :counts="wb.categoryCounts"
          :editing-id="editingId"
          @select="selectCategory"
          @toggle="toggleExpanded"
          @add-child="newFolder"
          @start-rename="editingId = $event"
          @end-rename="editingId = ''"
          @rename="renameCategory"
          @recolor="recolorCategory"
          @drag-start="dragId = $event"
          @drag-end="dragId = ''"
          @drop="onDrop"
          @context="onFolderContext"
        />
        <div v-else class="wb-sidebar__empty">
          {{ folderFilter ? '没有匹配的文件夹' : '还没有文件夹' }}
        </div>
      </div>
    </div>

    <!-- 固定底栏：回收/归档 + 单行图标工具条 -->
    <div class="wb-sidebar__footer">
      <div class="wb-sidebar__footer-collections">
        <button
          class="wb-nav-item"
          :class="{ 'wb-nav-item--icon': collapsed }"
          :data-active="wb.collection === 'archived' && !wb.categoryId"
          :data-drop="collectionDropId === 'archived' ? 'true' : ''"
          :title="collapsed ? '归档' : undefined"
          @click="selectCollection('archived')"
          @dragenter.prevent="onCollectionDragOver($event, 'archived')"
          @dragover.prevent="onCollectionDragOver($event, 'archived')"
          @dragleave="onCollectionDragLeave($event, 'archived')"
          @drop.prevent.stop="onCollectionDrop($event, 'archived')"
          @contextmenu.prevent.stop="onCollectionContext('archived', $event)"
        >
          <FluentIcon name="archive" :size="16" />
          <span v-if="!collapsed" class="flex-1 truncate">归档</span>
          <span v-if="!collapsed && wb.counts.archived" class="wb-nav-count">{{ wb.counts.archived }}</span>
        </button>

        <button
          class="wb-nav-item"
          :class="{ 'wb-nav-item--icon': collapsed }"
          :data-active="wb.collection === 'recycled' && !wb.categoryId"
          :data-drop="collectionDropId === 'recycled' ? 'true' : ''"
          :title="collapsed ? '回收站' : undefined"
          @click="selectCollection('recycled')"
          @dragenter.prevent="onCollectionDragOver($event, 'recycled')"
          @dragover.prevent="onCollectionDragOver($event, 'recycled')"
          @dragleave="onCollectionDragLeave($event, 'recycled')"
          @drop.prevent.stop="onCollectionDrop($event, 'recycled')"
          @contextmenu.prevent.stop="onCollectionContext('recycled', $event)"
        >
          <FluentIcon name="trash" :size="16" />
          <span v-if="!collapsed" class="flex-1 truncate">回收站</span>
          <span v-if="!collapsed && bm.recycledCount" class="wb-nav-count">{{ bm.recycledCount }}</span>
        </button>
      </div>

      <div class="wb-sidebar__footer-tools" :class="{ 'is-collapsed': collapsed }">
        <button class="wb-tool-btn" title="隐私保险箱" @click="openTool('vault')">
          <FluentIcon name="lock" :size="16" />
          <i v-if="vault.locked" class="wb-tool-dot wb-tool-dot--warn"></i>
        </button>
        <button class="wb-tool-btn" title="凭证管理" @click="openTool('credential')">
          <FluentIcon name="key" :size="16" />
        </button>
        <button class="wb-tool-btn" title="WebDAV 同步" @click="openTool('webdav')">
          <FluentIcon name="cloud" :size="16" />
          <i
            class="wb-tool-dot"
            :class="webdav.syncing ? 'wb-tool-dot--busy' : (webdav.configured ? 'wb-tool-dot--ok' : '')"
          ></i>
        </button>
        <button class="wb-tool-btn" title="数据统计" @click="go('/stats')">
          <FluentIcon name="stats" :size="16" />
        </button>
        <button class="wb-tool-btn" title="设置" @click="go('/settings')">
          <FluentIcon name="settings" :size="16" />
        </button>
      </div>
    </div>

    <!-- 环境切换下拉：Teleport 到 body，绝不被侧栏滚动容器裁切 -->
    <Teleport to="body">
      <Transition name="wb-pop">
        <div
          v-if="wsOpen"
          ref="wsMenuEl"
          class="wb-env-menu"
          :style="wsMenuStyle"
          @mousedown.stop
          @click.stop
        >
        <div class="wb-env-menu__title">书签环境</div>
        <button
          v-for="env in workspace.environments"
          :key="env.id"
          class="wb-env-menu__item"
          :data-active="env.id === workspace.currentEnvId"
          @click="switchWorkspace(env.id)"
        >
          <span v-if="envMenuIcon(env)" class="wb-env-menu__icon">{{ envMenuIcon(env) }}</span>
          <span v-else class="wb-env-menu__dot" :style="{ background: env.color || '#2563eb' }"></span>
          <span class="wb-env-menu__name">{{ env.name }}</span>
          <span class="wb-env-menu__count">{{ env.bookmarkCount || 0 }}</span>
          <FluentIcon v-if="env.id === workspace.currentEnvId" name="check" :size="12" />
        </button>
        <div class="wb-env-menu__separator"></div>
        <button class="wb-env-menu__item" @click="createWorkspace">
          <FluentIcon name="plus" :size="14" />
          <span class="wb-env-menu__name">新建环境…</span>
        </button>
        <button class="wb-env-menu__item" @click="manageWorkspaces">
          <FluentIcon name="settings" :size="14" />
          <span class="wb-env-menu__name">管理环境…</span>
        </button>
      </div>
      </Transition>
    </Teleport>
  </aside>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import FluentIcon from '../shell/FluentIcon.vue'
import FolderTree from './FolderTree.vue'
import { QUICK_COLLECTIONS, useWorkbenchStore } from '../../stores/workbench.js'
import { useCategoriesStore } from '../../stores/categories.js'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useWorkspaceStore } from '../../stores/workspace.js'
import { useVaultStore } from '../../stores/vault.js'
import { useWebDavStore } from '../../stores/webdav.js'
import { useOverlay } from '../../composables/useOverlay.js'
import { useAppContextMenu } from '../../composables/useAppContextMenu.js'
import { computeFolderDrop } from '../../utils/folderDrop.js'
import { collectionDropPlan, dragBookmarkIds, shouldClearDropOnLeave } from '../../utils/dragDrop.js'
import {
  defaultExpandedIds,
  expandedFoldersKey,
  filterFolderTree,
  folderDialogConfirmText,
  removeExpandedSubtree
} from '../../utils/folderState.js'

const wb = useWorkbenchStore()
const cats = useCategoriesStore()
const bm = useBookmarksStore()
const workspace = useWorkspaceStore()
const vault = useVaultStore()
const webdav = useWebDavStore()
const overlay = useOverlay()
const router = useRouter()
const appMenu = useAppContextMenu()

const wsBtn = ref(null)
const wsMenuEl = ref(null)
const collapsed = computed(() => wb.sidebarCollapsed)
const editingId = ref('')
const dragId = ref('')
const collectionDropId = ref('')
const wsOpen = ref(false)
const wsMenuStyle = ref({})
const viewsOpen = ref(true)
const folderFilter = ref('')

const envIcon = computed(() => {
  const icon = String(workspace.current?.icon || '').trim()
  return icon && [...icon].length <= 2 && !/^[a-z-]+$/i.test(icon) ? icon : ''
})

const envInitial = computed(() => {
  if (envIcon.value) return envIcon.value
  const name = String(workspace.currentName || 'D').trim()
  return name ? name.slice(0, 1).toUpperCase() : 'D'
})

// ---- 环境内独立的文件夹展开态 ----
const expandedIds = ref(new Set())
let pendingDefaultExpand = false

function storageKey() {
  return expandedFoldersKey(workspace.currentEnvId)
}

function readStoredExpanded() {
  try {
    const raw = localStorage.getItem(storageKey())
    if (raw) return new Set(JSON.parse(raw))
  } catch {
    /* 忽略 */
  }
  return null
}

function loadExpandedForEnv() {
  const stored = readStoredExpanded()
  if (stored) {
    expandedIds.value = stored
    pendingDefaultExpand = false
  } else {
    // 首次进入该环境：先按现有分类展开根节点，等目标环境分类到达后再校正一次
    expandedIds.value = defaultExpandedIds(cats.categories)
    pendingDefaultExpand = true
  }
}

watch(
  () => workspace.currentEnvId,
  () => loadExpandedForEnv(),
  { immediate: true }
)

watch(
  () => cats.categories,
  (list) => {
    if (!pendingDefaultExpand || !list.length) return
    expandedIds.value = defaultExpandedIds(list)
    pendingDefaultExpand = false
  },
  { deep: false }
)

watch(
  expandedIds,
  (value) => {
    try {
      localStorage.setItem(storageKey(), JSON.stringify([...value]))
    } catch {
      /* 忽略 */
    }
  },
  { deep: true }
)

// ---- 文件夹过滤 / 展开 ----
const filteredTree = computed(() => filterFolderTree(cats.tree, folderFilter.value))
const treeNodes = computed(() => filteredTree.value.nodes)
const effectiveExpandedIds = computed(() => {
  if (!folderFilter.value.trim()) return expandedIds.value
  const next = new Set(expandedIds.value)
  for (const id of filteredTree.value.ancestorIds) next.add(id)
  return next
})

// ---- 环境切换菜单 ----
function toggleWorkspaceMenu() {
  if (wsOpen.value) {
    wsOpen.value = false
    return
  }
  const rect = wsBtn.value?.getBoundingClientRect?.()
  const menuWidth = 268
  const left = rect ? Math.min(rect.left, window.innerWidth - menuWidth - 8) : 12
  const estimated = Math.min(520, (workspace.environments.length + 2) * 33 + 40)
  let top = (rect?.bottom || 48) + 6
  if (top + estimated > window.innerHeight - 8) {
    top = Math.max(8, (rect?.top || 48) - estimated - 6)
  }
  wsMenuStyle.value = {
    left: `${Math.max(8, left)}px`,
    top: `${top}px`
  }
  wsOpen.value = true
}

/** 环境菜单图标：只展示 emoji / 短字符，历史遗留的 fluent 图标名不直接当文本渲染 */
function envMenuIcon(env) {
  const icon = String(env?.icon || '').trim()
  if (!icon || /^[a-z-]+$/i.test(icon)) return ''
  return [...icon].length <= 2 ? icon : [...icon].slice(0, 1).join('')
}

async function switchWorkspace(id) {
  wsOpen.value = false
  await workspace.switchTo(id)
}

function manageWorkspaces() {
  wsOpen.value = false
  overlay.open('environment', {
    // switchTo 内部已执行完整 refreshData()，这里只清理选择，绝不重复加载
    onSwitched: async () => {
      wb.clearSelection()
    }
  })
}

function createWorkspace() {
  wsOpen.value = false
  overlay.open('environment', {
    initialAction: 'create',
    onSwitched: async () => {
      wb.clearSelection()
    }
  })
}

function openTool(name) {
  overlay.open(name, {})
}

function onDocClick(event) {
  if (!wsOpen.value) return
  if (wsMenuEl.value?.contains(event.target)) return
  // 触发按钮自身的 click 负责开/关，交给 toggleWorkspaceMenu 处理
  if (wsBtn.value?.contains(event.target)) return
  // 点击侧栏任何其他区域（含树、智能视图、页脚）都收起环境下拉
  wsOpen.value = false
}

onMounted(() => {
  document.addEventListener('mousedown', onDocClick)
  window.addEventListener('bm:env-switched', loadExpandedForEnv)
  workspace.load()
  vault.load()
  webdav.load().catch(() => {})
})

onUnmounted(() => {
  document.removeEventListener('mousedown', onDocClick)
  window.removeEventListener('bm:env-switched', loadExpandedForEnv)
})

function toggleCollapsed() {
  wsOpen.value = false
  wb.sidebarCollapsed = !wb.sidebarCollapsed
}

function toggleAllFolders() {
  if (expandedIds.value.size > 0) {
    expandedIds.value = new Set()
  } else {
    expandedIds.value = new Set(cats.categories.map((c) => c.id))
  }
}

function selectCollection(id) {
  wb.setCollection(id)
  if (collapsed.value && id === 'all') wb.sidebarCollapsed = false
}

function selectCategory(id) {
  wb.setCategory(id)
  if (!expandedIds.value.has(id)) {
    const next = new Set(expandedIds.value)
    next.add(id)
    expandedIds.value = next
  }
}

function toggleExpanded(id) {
  const next = new Set(expandedIds.value)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  expandedIds.value = next
}

/** 仅确保展开，绝不折叠已展开的目录（新建子目录 / 拖放落点使用） */
function ensureExpanded(id) {
  if (!id || expandedIds.value.has(id)) return
  const next = new Set(expandedIds.value)
  next.add(id)
  expandedIds.value = next
}

function newFolder(parentId) {
  overlay.open('folderName', {
    title: '新建文件夹',
    label: '文件夹名称',
    placeholder: '输入文件夹名称',
    confirmText: folderDialogConfirmText('create'),
    onSubmit: async (name) => {
      const clean = String(name || '').trim()
      if (!clean) return
      const created = await cats.add({
        name: clean,
        icon: '📁',
        color: '#64748b',
        parentId: parentId || null,
        tags: [],
        origin: 'manual'
      })
      if (created?.id) {
        if (parentId) ensureExpanded(parentId)
        wb.setCategory(created.id)
        window.$toast?.(`已创建「${clean}」`, 'success')
      }
    }
  })
}

async function renameCategory({ id, name }) {
  await cats.update(id, { name })
  editingId.value = ''
}

async function recolorCategory({ id, color }) {
  await cats.update(id, { color })
}

/**
 * 拖拽落点：
 * - 书签：落进目标文件夹（多选时整批移动）
 * - 文件夹：inside 成为子节点；before/after 同级插入
 * 禁止把父节点拖进自己的子树。
 */
async function onDrop({ targetId, position, bookmarkId, bookmarkIds, categoryId }) {
  const ids = Array.isArray(bookmarkIds) && bookmarkIds.length
    ? bookmarkIds
    : bookmarkId
      ? String(bookmarkId).split(',').filter(Boolean)
      : []
  if (ids.length > 0) {
    const targetName = cats.byId[targetId]?.name || '文件夹'
    const hadSelection = ids.some((id) => wb.selectedIds.has(id))
    if (ids.length > 1) {
      await bm.moveBatchToCategory(ids, targetId, { manual: true })
      window.$toast?.(`已移动 ${ids.length} 条书签到「${targetName}」`, 'success')
    } else {
      await bm.moveToCategory(ids[0], targetId, { manual: true })
      window.$toast?.(`已移动到「${targetName}」`, 'success')
    }
    ensureExpanded(targetId)
    wb.endDrag()
    if (hadSelection) wb.clearSelection()
    return
  }

  const moving = categoryId || dragId.value
  dragId.value = ''
  if (!moving) {
    wb.endDrag()
    return
  }

  const result = computeFolderDrop(cats.sorted, {
    dragId: moving,
    targetId,
    position,
    isAncestor: cats.isAncestor
  })
  if (result.error) {
    window.$toast?.(result.error, 'warn')
    wb.endDrag()
    return
  }
  if (result.list === cats.sorted) {
    wb.endDrag()
    return
  }
  await cats.reorder(result.list)
  if (result.expandTarget) ensureExpanded(targetId)
  wb.endDrag()
}

function onFolderContext(node, event) {
  appMenu.openFolderMenu(node, event, {
    ensureExpanded,
    newChild: newFolder,
    expandAll: expandAllFolders,
    collapseAll: collapseAllFolders,
    onRemoved: (id, sub) => {
      const subtree = sub || new Set([id])
      expandedIds.value = removeExpandedSubtree(expandedIds.value, subtree)
    }
  })
}

function onCollectionContext(collection, event) {
  appMenu.openCollectionMenu(collection, event)
}

function expandAllFolders() {
  expandedIds.value = new Set(cats.categories.map((c) => c.id))
}

function collapseAllFolders() {
  expandedIds.value = new Set()
}

const DROP_COLLECTIONS = new Set(['unclassified', 'starred', 'reading', 'archived', 'recycled'])

function isBookmarkDragEvent(event) {
  if (wb.dragPayload?.type === 'bookmark') return true
  return Array.from(event.dataTransfer?.types || []).includes('text/bookmark-id')
}

function onCollectionDragOver(event, collection) {
  if (!isBookmarkDragEvent(event)) return
  if (!DROP_COLLECTIONS.has(collection) || !collectionDropPlan(collection)) {
    if (collectionDropId.value === collection) collectionDropId.value = ''
    return
  }
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
  collectionDropId.value = collection
}

function onCollectionDragLeave(event, collection) {
  if (!shouldClearDropOnLeave(event)) return
  if (collectionDropId.value === collection) collectionDropId.value = ''
}

/** 批量写补丁（星标 / 稍后阅读 / 归档 / 未分类） */
async function batchPatch(ids, patch) {
  const updates = ids.map((id) => ({ id, data: patch }))
  const r = await window.api.invoke('bm:updateBatch', updates)
  if (r && r.error) {
    window.$toast?.(`操作失败: ${r.error}`, 'error')
    return false
  }
  const set = new Set(ids)
  bm.bookmarks = bm.bookmarks.map((b) => (set.has(b.id) ? { ...b, ...patch } : b))
  return true
}

async function onCollectionDrop(event, collection) {
  collectionDropId.value = ''
  if (!isBookmarkDragEvent(event)) return
  const ids = dragBookmarkIds(event, wb.dragPayload)
  const plan = collectionDropPlan(collection)
  if (!ids.length || !plan) return
  const hadSelection = ids.some((id) => wb.selectedIds.has(id))

  if (plan.kind === 'recycle') {
    await bm.removeBatch(ids)
    window.$toast?.(`已移入回收站 ${ids.length} 条`, 'info')
  } else {
    if (!(await batchPatch(ids, plan.patch))) return
    const label = {
      starred: `已为 ${ids.length} 条书签加星`,
      reading: `已将 ${ids.length} 条书签设为稍后阅读`,
      archived: `已归档 ${ids.length} 条书签`,
      unclassified: `已将 ${ids.length} 条书签移出分类`
    }[collection] || '已更新'
    window.$toast?.(label, 'success')
  }
  wb.endDrag()
  if (hadSelection) wb.clearSelection()
}

function go(path) {
  router.push(path)
}
</script>
