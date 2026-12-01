<template>
  <!-- 网格：交给独立卡片组件，保持 16:9 OG 封面与富媒体信息 -->
  <BookmarkCard
    v-if="layout === 'grid'"
    :bookmark="bookmark"
    :selected="selected"
    :active="active"
    @select="onCardSelect"
    @open="$emit('open', $event)"
    @context="onCardContext"
    @star="$emit('star', $event)"
  />

  <!-- 紧凑列表：32px Favicon + 标题 / 域名 / 标签 + 添加时间 + 星标，单行 44px -->
  <div
    v-else-if="layout === 'list'"
    class="wb-row"
    draggable="true"
    :data-active="active"
    :data-selected="selected"
    @click="$emit('select', bookmark, $event)"
    @dblclick="$emit('open', bookmark)"
    @contextmenu.prevent.stop="$emit('context', bookmark, $event)"
    @dragstart="onDragStart"
    @dragend="onDragEnd"
    @mouseenter="onHover"
    @mouseleave="$emit('leave', bookmark)"
  >
    <!-- 行首勾选框：悬停 / 已选 / 批量选择态下显式可见 -->
    <button
      class="wb-check"
      :data-on="selected"
      :aria-pressed="selected ? 'true' : 'false'"
      :title="selected ? '取消选择' : '选择该书签'"
      draggable="false"
      @click.stop="toggleSelect"
      @dblclick.stop
    >
      <FluentIcon v-if="selected" name="check" :size="11" />
    </button>

    <BookmarkFavicon :bookmark="bookmark" :size="32" />

    <div class="wb-row__line">
      <span class="wb-row__title">{{ bookmark.title || bookmark.url }}</span>
      <span v-if="bookmark.domainChanged || bookmark.redirected" class="wb-row__flag" :title="bookmark.statusMessage || '官方地址已变更'">
        {{ bookmark.domainChanged ? '官方新址' : '已跳转' }}
      </span>
      <span class="wb-row__status" :data-status="status" :title="statusTitle">{{ statusLabel }}</span>
      <span
        v-if="card.security.isRisky"
        class="wb-row__security"
        :data-level="card.security.effectiveLevel"
        :title="card.security.summary"
      >
        <FluentIcon name="shield" :size="11" />
        {{ card.security.label }}
      </span>
      <span v-if="card.siteType" class="wb-row__type">{{ card.siteType }}</span>
      <span class="wb-row__domain" :title="domain">{{ domain }}</span>
      <span v-if="card.geoLabel" class="wb-row__geo" :title="card.geoTitle || card.geoLabel">{{ card.geoLabel }}</span>
      <span v-if="latencyLabel !== '—'" class="wb-row__latency" :title="`响应耗时 ${latencyLabel}`">{{ latencyLabel }}</span>
      <span v-if="categoryName" class="wb-row__category" :title="categoryName">{{ categoryName }}</span>
      <span v-if="tags.length" class="wb-row__tags">
        <span v-for="tag in tags.slice(0, 2)" :key="tag" class="wb-badge wb-badge--sm">{{ tag }}</span>
      </span>
    </div>

    <span class="wb-row__time">{{ addedLabel }}</span>

    <button class="wb-star" :data-on="bookmark.pinned" title="星标置顶" draggable="false" @click.stop="$emit('star', bookmark.id)">
      <FluentIcon name="star" :size="14" />
    </button>
  </div>

  <!-- 详细表格：状态码 / 响应耗时 / 分类 / 日期 -->
  <div
    v-else
    class="wb-table-row"
    draggable="true"
    :data-active="active"
    :data-selected="selected"
    @click="$emit('select', bookmark, $event)"
    @dblclick="$emit('open', bookmark)"
    @contextmenu.prevent.stop="$emit('context', bookmark, $event)"
    @dragstart="onDragStart"
    @dragend="onDragEnd"
    @mouseenter="onHover"
    @mouseleave="$emit('leave', bookmark)"
  >
    <div class="wb-table-cell wb-table-cell--title">
      <!-- 表格行首勾选框：与列表保持同一套显隐规则 -->
      <button
        class="wb-check wb-check--table"
        :data-on="selected"
        :aria-pressed="selected ? 'true' : 'false'"
        :title="selected ? '取消选择' : '选择该书签'"
        draggable="false"
        @click.stop="toggleSelect"
        @dblclick.stop
      >
        <FluentIcon v-if="selected" name="check" :size="10" />
      </button>
      <BookmarkFavicon :bookmark="bookmark" :size="18" />
      <span class="truncate" :title="bookmark.title || bookmark.url">{{ bookmark.title || bookmark.url }}</span>
      <span v-if="bookmark.domainChanged || bookmark.redirected" class="wb-row__flag" :title="bookmark.statusMessage || '官方地址已变更'">
        {{ bookmark.domainChanged ? '官方新址' : '已跳转' }}
      </span>
      <span
        v-if="card.security.isRisky"
        class="wb-row__security"
        :data-level="card.security.effectiveLevel"
        :title="card.security.summary"
      >
        <FluentIcon name="shield" :size="11" />
        {{ card.security.label }}
      </span>
    </div>
    <div class="wb-table-cell truncate" :title="`${domain}${card.geoLabel ? ' · ' + card.geoLabel : ''}`">
      {{ domain }}
      <span v-if="card.siteType" class="wb-row__type">{{ card.siteType }}</span>
      <span v-if="card.geoLabel" class="wb-row__geo wb-row__geo--table" :title="card.geoTitle || card.geoLabel">{{ card.geoLabel }}</span>
    </div>
    <div class="wb-table-cell">
      <span class="wb-code-pill" :data-status="status" :title="statusTitle">{{ statusCodeLabel }}</span>
    </div>
    <div class="wb-table-cell wb-table-cell--latency" :title="`响应耗时 ${latencyLabel}`">{{ latencyLabel }}</div>
    <div class="wb-table-cell truncate" :title="categoryName || '未分类'">{{ categoryName || '未分类' }}</div>
    <div class="wb-table-cell wb-table-cell--date" :title="addedTitle">{{ addedLabel }}</div>
    <button class="wb-star" :data-on="bookmark.pinned" title="星标置顶" draggable="false" @click.stop="$emit('star', bookmark.id)">
      <FluentIcon name="star" :size="13" />
    </button>
  </div>
</template>

<script setup>
import { computed } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import BookmarkFavicon from './BookmarkFavicon.vue'
import BookmarkCard from './BookmarkCard.vue'
import { useCategoriesStore } from '../../stores/categories.js'
import { useWorkbenchStore } from '../../stores/workbench.js'
import { useSettingsStore } from '../../stores/settings.js'
import { setDragGhost } from '../../utils/dragDrop.js'
import { siteCardModel, statusDisplayOf } from '../../utils/siteCard.js'
import { useEnrichment } from '../../composables/useEnrichment.js'

const props = defineProps({
  bookmark: { type: Object, required: true },
  layout: { type: String, default: 'list' },
  selected: { type: Boolean, default: false },
  active: { type: Boolean, default: false }
})

const emit = defineEmits(['select', 'open', 'star', 'context', 'hover', 'leave'])

/** BookmarkCard 的 select 事件带两个参数，模板里不能只写 $event */
function onCardSelect(bookmark, event) {
  emit('select', bookmark, event)
}

function onCardContext(bookmark, event) {
  emit('context', bookmark, event)
}

const cats = useCategoriesStore()
const wb = useWorkbenchStore()
const settings = useSettingsStore()
const enrichment = useEnrichment()

/** 勾选框：切换多选状态（模板已 .stop，避免触发行点击打开链接） */
function toggleSelect() {
  wb.toggleSelect(props.bookmark.id)
}

const domain = computed(() => {
  try {
    return new URL(props.bookmark.url).hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
})

const categoryName = computed(() => {
  const id = props.bookmark.categoryId
  return id ? cats.byId[id]?.name || '' : ''
})

const tags = computed(() => props.bookmark.tags || [])
const trustedDomains = computed(() => settings.settings.security?.trustedDomains || [])
const card = computed(() => siteCardModel(props.bookmark, trustedDomains.value))

/** 未检测 / 缺画像 / 缺安全检测：悬停时走共享轻检队列，与网格卡片共用冷却与并发限制 */
const needsInspect = computed(() => {
  const b = props.bookmark
  // 本地服务与需代理的站点每次悬停都重测毫无意义：离线本地服务必然失败，被墙域名必然超时
  if (['local_ok', 'local_offline', 'proxy_required'].includes(b.status || '')) return false
  if (!b.siteInfo || b.status === 'unknown' || !b.status) return true
  // 存量书签从未做过安全检测时也要纳入（安全检测关闭则不打扰）
  const securityEnabled = settings.settings.security?.enabled !== false
  return securityEnabled && !b.security?.checkedAt
})

function onHover(event) {
  emit('hover', props.bookmark, event)
  if (needsInspect.value) enrichment.queueViewportInspect(props.bookmark)
}

const status = computed(() => props.bookmark.status || 'unknown')
/** 统一状态展示模型：与卡片 / 表格 / 悬停卡 / 检视栏同源 */
const statusView = computed(() => statusDisplayOf(props.bookmark))
const statusLabel = computed(() => statusView.value.label)

/** 常见 HTTP 状态码文案，表格里显示为「200 OK」这样的紧凑格式 */
const HTTP_TEXT = {
  200: 'OK',
  201: 'Created',
  204: 'No Content',
  301: 'Moved',
  302: 'Found',
  304: 'Not Modified',
  400: 'Bad Request',
  401: 'Unauthorized',
  403: 'Forbidden',
  404: 'Not Found',
  408: 'Timeout',
  429: 'Too Many Requests',
  500: 'Server Error',
  502: 'Bad Gateway',
  503: 'Unavailable'
}

const statusCodeLabel = computed(() => {
  const code = Number(props.bookmark.statusCode)
  if (code > 0) return `${code} ${HTTP_TEXT[code] || ''}`.trim()
  // 本地未启动 / 需代理没有 HTTP 码：显示状态文案而不是空白
  return statusLabel.value
})

const statusTitle = computed(() => {
  const code = Number(props.bookmark.statusCode)
  const parts = []
  if (code > 0) parts.push(`HTTP ${code}${HTTP_TEXT[code] ? ` ${HTTP_TEXT[code]}` : ''}`)
  if (props.bookmark.statusMessage) parts.push(String(props.bookmark.statusMessage))
  return parts.join(' · ') || statusLabel.value
})

const latencyLabel = computed(() => {
  const ms = Number(props.bookmark.responseTime)
  return ms > 0 ? `${Math.round(ms)} ms` : '—'
})

const addedLabel = computed(() => {
  const ts = props.bookmark.addedAt
  if (!ts) return '—'
  const date = new Date(ts)
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleDateString('zh-CN')
})

const addedTitle = computed(() => {
  const ts = props.bookmark.addedAt
  if (!ts) return '添加时间未知'
  const date = new Date(ts)
  return Number.isNaN(date.getTime())
    ? '添加时间未知'
    : `添加时间：${date.toLocaleString('zh-CN', { hour12: false })}`
})

function onDragStart(event) {
  wb.startDragBookmark(props.bookmark.id)
  const ids = wb.dragPayload?.ids || [props.bookmark.id]
  try {
    event.dataTransfer.setData('text/bookmark-id', ids.join(','))
    event.dataTransfer.setData('text/plain', ids.join(','))
    event.dataTransfer.effectAllowed = 'move'
    if (ids.length > 1) setDragGhost(event, `移动 ${ids.length} 条书签`)
  } catch {
    /* 忽略 */
  }
}

function onDragEnd() {
  wb.endDrag()
}
</script>

<style scoped>
.wb-row__flag {
  flex: 0 0 auto;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-warn) 18%, transparent);
  color: var(--status-warn);
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}

.wb-row__security {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-warn) 16%, transparent);
  color: var(--status-warn);
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}

.wb-row__security[data-level="danger"] {
  background: color-mix(in srgb, var(--status-dead) 16%, transparent);
  color: var(--status-dead);
}

.wb-row__geo {
  flex: 0 1 auto;
  min-width: 0;
  max-width: 132px;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--surface-subtle);
  color: var(--text-tertiary);
  font-size: 11px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.wb-row__category {
  flex: 0 1 auto;
  min-width: 0;
  max-width: 96px;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--surface-subtle);
  color: var(--text-tertiary);
  font-size: 10.5px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.wb-row__latency {
  flex: 0 0 auto;
  color: var(--text-tertiary);
  font-family: var(--font-mono);
  font-size: 10.5px;
  white-space: nowrap;
}

.wb-row__type {
  flex: 0 0 auto;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-500) 14%, transparent);
  color: color-mix(in srgb, var(--accent-500) 72%, var(--text-primary));
  font-size: 10.5px;
  white-space: nowrap;
}

.wb-row__status {
  flex: 0 0 auto;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--surface-subtle);
  color: var(--text-tertiary);
  font-size: 10.5px;
  white-space: nowrap;
}

.wb-row__status[data-status="ok"] { color: var(--status-ok); }
.wb-row__status[data-status="local_ok"] {
  background: var(--status-local-bg);
  color: var(--status-local);
}
.wb-row__status[data-status="local_offline"] {
  background: var(--status-muted-bg);
  color: var(--status-muted);
}
.wb-row__status[data-status="proxy_required"] {
  background: var(--status-proxy-bg);
  color: var(--status-proxy);
}
.wb-row__status[data-status="redirect"],
.wb-row__status[data-status="warn"] { color: var(--status-warn); }
.wb-row__status[data-status="dead"] { color: var(--status-dead); }

.wb-row__geo--table {
  margin-left: 4px;
}
</style>
