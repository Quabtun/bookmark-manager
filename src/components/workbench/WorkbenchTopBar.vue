<template>
  <header class="wb-appbar">
    <!-- 品牌区：与左侧栏同宽，形成一体化顶栏 -->
    <div class="wb-appbar__brand">
      <span class="wb-appbar__logo">
        <FluentIcon name="bookmark" :size="15" :stroke-width="1.9" />
      </span>
      <span class="wb-appbar__name">BookmarkPro</span>
      <span class="wb-appbar__badge">LOCAL</span>
    </div>

    <!-- 全局 Omnibar：标题 / URL / 标签 / 笔记 / 拼音 -->
    <div class="wb-omnibar" :data-focused="focused">
      <FluentIcon name="search" :size="15" class="wb-omnibar__icon" />
      <input
        ref="inputEl"
        v-model="wb.searchInput"
        class="wb-omnibar__input"
        type="text"
        placeholder="搜索标题、URL、标签、笔记…"
        spellcheck="false"
        @focus="focused = true"
        @blur="focused = false"
        @keydown.esc.prevent="wb.searchInput = ''"
      />
      <Transition name="fade" mode="out-in">
        <kbd v-if="!wb.searchInput" key="kbd" class="wb-omnibar__kbd">Ctrl K</kbd>
        <button v-else key="clear" class="wb-omnibar__clear" title="清空搜索" @click="wb.searchInput = ''">
          <FluentIcon name="close" :size="12" />
        </button>
      </Transition>
    </div>

    <!-- 全局动作 -->
    <div class="wb-appbar__actions">
      <button class="wb-appbar__action" title="全维站点体检（状态 / 画像 / 位置 / WHOIS / 图标 / 预览）" :disabled="checking" @click="runHealthCheck">
        <FluentIcon name="refresh" :size="15" class="wb-appbar__action-icon" :data-spinning="checking" />
        <span>体检</span>
      </button>

      <button
        type="button"
        class="wb-appbar__action"
        :title="settings.isDark ? '切换为浅色模式' : '切换为暗色模式'"
        :aria-pressed="settings.isDark"
        @click="settings.toggleDarkMode()"
      >
        <Transition name="fade" mode="out-in">
          <FluentIcon
            :key="settings.isDark ? 'sun' : 'moon'"
            :name="settings.isDark ? 'sun' : 'moon'"
            :size="15"
          />
        </Transition>
        <span>{{ settings.isDark ? '浅色' : '暗色' }}</span>
      </button>

      <button class="wb-appbar__add" title="新建书签 (Ctrl+N)" @click="$emit('new')">
        <FluentIcon name="plus" :size="15" />
        <span>添加</span>
      </button>
    </div>
  </header>
</template>

<script setup>
import { ref } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useWorkbenchStore } from '../../stores/workbench.js'
import { useSettingsStore } from '../../stores/settings.js'
import { useJobsStore } from '../../stores/jobs.js'

defineEmits(['new'])

const wb = useWorkbenchStore()
const settings = useSettingsStore()
const jobs = useJobsStore()

const inputEl = ref(null)
const focused = ref(false)
const checking = ref(false)

function focus() {
  inputEl.value?.focus()
  inputEl.value?.select?.()
}

async function runHealthCheck() {
  if (checking.value) return
  checking.value = true
  try {
    // 统一全维巡检作业：一条书签只发一轮请求，状态 / 画像 / 位置 / WHOIS / 图标 / 预览一次写回
    const job = await jobs.create('inspect', { all: true })
    if (job) window.$toast?.('已提交全维站点体检', 'success')
  } catch (err) {
    window.$toast?.(`体检任务创建失败: ${err?.message || err}`, 'error')
  } finally {
    checking.value = false
  }
}

defineExpose({ focus })
</script>
