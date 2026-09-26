<template>
  <aside
    class="app-sidebar shrink-0 h-full flex flex-col transition-[width] duration-200"
    :class="collapsed ? 'w-11' : 'w-[210px]'"
  >
    <!-- 收纳开关：始终可见；折叠态居中，展开态贴右 -->
    <div class="flex items-center shrink-0" :class="collapsed ? 'justify-center h-10' : 'justify-end h-10 pr-2'">
      <button
        class="icon-button"
        :title="collapsed ? '展开侧边栏' : '向左收纳侧边栏'"
        @click="viewState.toggleSidebarCollapsed()"
      >
        <FluentIcon :name="collapsed ? 'chevronRight' : 'chevronLeft'" :size="14" />
      </button>
    </div>

    <!-- 6 个功能入口：配置驱动，消除原先 6 段重复模板 -->
    <div v-show="!collapsed" class="px-2 pb-2 space-y-0.5 overflow-y-auto min-h-0">
      <div class="menu-heading px-3">工具</div>
      <button
        v-for="item in toolItems"
        :key="item.id"
        class="nav-item"
        :title="item.title"
        @click="item.run()"
      >
        <FluentIcon :name="item.icon" :size="17" />
        <span class="flex-1 truncate">{{ item.label }}</span>
        <span v-if="item.badge && item.badge() > 0" class="badge">{{ item.badge() }}</span>
      </button>

      <div class="menu-separator my-2"></div>
      <div class="menu-heading px-3">视图</div>
      <button
        v-for="item in viewItems"
        :key="item.id"
        class="nav-item"
        :data-active="item.active()"
        :title="item.title"
        @click="item.run()"
      >
        <FluentIcon :name="item.icon" :size="17" />
        <span class="flex-1 truncate">{{ item.label }}</span>
        <span v-if="item.badge && item.badge() > 0" class="badge">{{ item.badge() }}</span>
      </button>
    </div>

    <!-- 折叠态：只显示图标 -->
    <div v-show="collapsed" class="px-1.5 pb-2 space-y-1 overflow-y-auto min-h-0">
      <button
        v-for="item in items"
        :key="item.id"
        class="nav-item justify-center px-0"
        :data-active="item.active ? item.active() : false"
        :title="item.title"
        @click="item.run()"
      >
        <FluentIcon :name="item.icon" :size="17" />
      </button>
    </div>
  </aside>
</template>

<script setup>
import { computed } from 'vue'
import { useOverlay } from '../composables/useOverlay.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useViewStateStore } from '../stores/viewState.js'
import FluentIcon from './shell/FluentIcon.vue'

const bm = useBookmarksStore()
const viewState = useViewStateStore()
const overlay = useOverlay()

/** 折叠态由 viewState 持久化，重启后保持 */
const collapsed = computed(() => viewState.organizer.sidebarCollapsed === true)

/**
 * 侧边栏入口配置表。
 * `overlay` 字段表示打开与之同名的浮层；`run` 表示自定义动作。
 * 6 个入口全部有真实行为，不再有指向其它组件的占位提示。
 * icon 取值见 FluentIcon.vue 的 ICONS 表
 */
const items = computed(() => [
  {
    id: 'credential',
    icon: 'key',
    label: '凭证',
    title: '账号密码库',
    run: () => overlay.open('credential', {})
  },
  {
    id: 'cookie',
    icon: 'globe',
    label: 'Cookie',
    title: 'Cookie 管理',
    run: () => overlay.open('cookie', {})
  },
  {
    id: 'plugin',
    icon: 'plugin',
    label: '插件',
    title: '插件管理',
    run: () => overlay.open('plugin', {})
  },
  {
    id: 'snapshot',
    icon: 'camera',
    label: '快照',
    title: '快照管理与回滚',
    run: () => overlay.open('snapshot', {})
  },
  {
    id: 'previewWindows',
    icon: 'maximize',
    label: '预览窗口',
    title: '管理已打开的预览窗口（聚焦 / 关闭）',
    run: () => overlay.open('previewWindows', {})
  },
  {
    id: 'recycle',
    icon: 'trash',
    label: '回收站',
    title: '回收站',
    badge: () => bm.recycledCount,
    active: () => bm.showRecycled === true,
    run: () => { bm.showRecycled = true; bm.showArchived = false }
  },
  {
    id: 'archive',
    icon: 'archive',
    label: '归档',
    title: '归档区',
    badge: () => bm.archivedCount,
    active: () => bm.showArchived === true,
    run: () => { bm.showArchived = true; bm.showRecycled = false }
  }
])

/** 打开浮层的工具入口 */
const toolItems = computed(() => items.value.filter((i) => ['credential', 'cookie', 'plugin', 'snapshot', 'previewWindows'].includes(i.id)))
/** 切换主列表视图的 2 个入口，带选中态 */
const viewItems = computed(() => items.value.filter((i) => ['recycle', 'archive'].includes(i.id)))
</script>
