<template>
  <header class="app-topnav flex items-center gap-3 pl-3 pr-2 select-none shrink-0" style="height: 48px">
    <!-- 应用标识区：Win11 标题栏语义 -->
    <div class="flex items-center gap-2 shrink-0">
      <span class="w-6 h-6 rounded-[5px] bg-accent inline-flex items-center justify-center text-white">
        <FluentIcon name="bookmark" :size="14" :stroke-width="1.8" />
      </span>
      <span class="text-[13px] font-semibold tracking-tight truncate hidden sm:inline">{{ BRAND_TEXT }}</span>
    </div>

    <!-- 导航区：Win11 水平导航，活动项有强调色下划指示条 -->
    <nav class="flex items-center gap-1 min-w-0 ml-2">
      <router-link
        v-for="item in NAV_ITEMS"
        :key="item.name"
        :to="{ name: item.name }"
        class="nav-tab shrink-0"
        :data-active="route.name === item.name"
        :title="item.title"
      >
        <FluentIcon :name="item.icon" :size="16" />
        <span>{{ item.label }}</span>
      </router-link>
    </nav>

    <div class="ml-auto flex items-center gap-1 shrink-0">
      <button class="icon-button" title="快捷搜索 (Ctrl+Shift+K)" @click="spotlight.open()">
        <FluentIcon name="search" :size="16" />
      </button>
      <button class="icon-button" title="快捷键速查 (F1)" @click="openShortcutHelp">
        <FluentIcon name="keyboard" :size="16" />
      </button>
      <!-- 专注模式退出按钮：常驻可见，不使用「悬停才显现」的隐藏式样式 -->
      <button
        v-if="bm.focusMode"
        class="btn text-xs px-2.5"
        title="退出专注模式 (Esc / F11)"
        @click="exitFocusMode"
      >
        <FluentIcon name="maximize" :size="14" />
        退出专注模式
      </button>
    </div>
  </header>
</template>

<script setup>
import { watch } from 'vue'
import { useRoute } from 'vue-router'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useSpotlight } from '../../composables/useSpotlight.js'
import { useOverlay } from '../../composables/useOverlay.js'
import { SHORTCUT_REGISTRY } from '../../composables/useKeyboardShortcuts.js'
import FluentIcon from './FluentIcon.vue'

const BRAND_TEXT = '书签管理器'

/**
 * 全站导航项。name 必须与 router.js 的 route.name 一致：
 * home / categorize / stats / settings
 * icon 取值见 FluentIcon.vue 的 ICONS 表
 */
const NAV_ITEMS = [
  { name: 'home', label: '主页', icon: 'home', title: '书签整理主页' },
  { name: 'categorize', label: '分类整理', icon: 'categorize', title: '导入与分类工作台' },
  { name: 'stats', label: '统计', icon: 'stats', title: '统计仪表盘' },
  { name: 'settings', label: '设置', icon: 'settings', title: '应用设置' }
]

const route = useRoute()
const bm = useBookmarksStore()
const spotlight = useSpotlight()
const overlay = useOverlay()

// 专注模式：由 TopNavBar 统一同步 html.focus-mode，CSS 负责隐藏侧栏与次要工具条
watch(
  () => bm.focusMode,
  (v) => {
    document.documentElement.classList.toggle('focus-mode', !!v)
  },
  { immediate: true }
)

function exitFocusMode() {
  bm.focusMode = false
}

function openShortcutHelp() {
  overlay.open('shortcutHelp', {
    items: SHORTCUT_REGISTRY.map((item) => ({ keys: item.keys, label: item.label }))
  })
}
</script>
