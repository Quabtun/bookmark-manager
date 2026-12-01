<template>
  <!-- 网格卡片：16:9 OpenGraph 封面 + 覆盖式胶囊 + 两行标题 + 简介 / 标签 -->
  <article
    ref="cardEl"
    class="wb-tile card-hover"
    :data-active="active"
    :data-selected="selected"
    draggable="true"
    @click="$emit('select', bookmark, $event)"
    @dblclick="$emit('open', bookmark)"
    @contextmenu.prevent.stop="$emit('context', bookmark, $event)"
    @dragstart="onDragStart"
    @dragend="onDragEnd"
  >
    <!-- 左上角勾选框：悬停 / 已选 / 批量选择态下显式可见，域名徽标同步右移避让 -->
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

    <div class="wb-card__cover" :data-loading="coverLoading" :style="coverStyle">
      <img
        v-if="coverUrl && !imageFailed"
        :src="coverUrl"
        alt=""
        class="wb-card__cover-img"
        :data-fit="coverFit"
        :data-loaded="coverLoaded"
        loading="lazy"
        decoding="async"
        draggable="false"
        @load="onCoverLoad"
        @error="imageFailed = true"
      />
      <!-- 无封面大图：站点名片（主题色背景 + 站点名 + 类型 + 摘要 + 技术栈） -->
      <div v-else class="wb-card__nameplate" :style="nameplateStyle" :data-loading="inspecting">
        <div class="wb-card__site-head">
          <BookmarkFavicon :bookmark="bookmark" :size="30" />
          <div class="wb-card__site-text">
            <span class="wb-card__site-name">{{ card.siteName }}</span>
            <span class="wb-card__site-meta">
              <span v-if="card.siteType" class="wb-card__site-type">{{ card.siteType }}</span>
              <span v-if="card.badge" class="wb-card__site-tech">{{ card.badge }}</span>
            </span>
          </div>
        </div>
        <p v-if="card.summary" class="wb-card__site-summary">{{ card.summary }}</p>
      </div>

      <button v-if="isVideo" class="wb-card__play" title="小窗播放" draggable="false" @click.stop="openPlayer">
        <span>▶</span>
      </button>

      <!-- 左上角单一徽标容器：域名 + 跳转标记自动省略，绝不与检测态重叠 -->
      <div class="wb-card__tl-badges">
        <span class="wb-card__domain" :title="domain">{{ domain }}</span>
        <span
          v-if="bookmark.domainChanged || bookmark.redirected"
          class="wb-card__redirect"
          :title="bookmark.statusMessage || '官方地址已变更'"
        >
          {{ bookmark.domainChanged ? '官方新址' : '已跳转' }}
        </span>
      </div>
      <span v-if="card.siteType && coverUrl && !imageFailed && !inspecting" class="wb-card__type">{{ card.siteType }}</span>
      <span v-if="kindLabel" class="wb-card__kind">{{ kindLabel }}</span>
      <span class="wb-card__status" :data-status="status" :data-loading="inspecting" :title="statusTitle">
        <i class="wb-card__status-dot"></i>
        {{ statusLabel }}
      </span>
      <span v-if="inspecting" class="wb-card__site-scan">正在自动获取站点信息…</span>
    </div>

    <div class="wb-card__body">
      <div class="wb-card__title-row">
        <h3 class="wb-card__title">{{ bookmark.title || bookmark.url }}</h3>
        <span
          v-if="card.security.isRisky"
          class="wb-card__security"
          :data-level="card.security.effectiveLevel"
          :title="card.security.summary"
        >
          <FluentIcon name="shield" :size="11" />
          {{ card.security.label }}
        </span>
        <span v-if="bookmark.readStatus === 'reading'" class="wb-card__reading" title="稍后阅读">稍后读</span>
        <button
          class="wb-star wb-card__star"
          :data-on="bookmark.pinned"
          :title="bookmark.pinned ? '取消星标' : '星标置顶'"
          draggable="false"
          @click.stop="$emit('star', bookmark.id)"
        >
          <FluentIcon name="star" :size="13" />
        </button>
      </div>
      <p v-if="diagnostic" class="wb-card__error" :data-tone="diagnosticTone" :title="diagnostic">{{ diagnostic }}</p>
      <p
        v-if="bookmark.description"
        class="wb-card__desc"
        :data-compact="diagnostic && tags.length ? 'true' : 'false'"
      >{{ bookmark.description }}</p>

      <div v-if="tags.length" class="wb-card__tags">
        <span v-for="tag in visibleTags" :key="tag" class="wb-badge">{{ tag }}</span>
        <span v-if="tags.length > visibleTags.length" class="wb-badge wb-badge--muted">
          +{{ tags.length - visibleTags.length }}
        </span>
      </div>

      <div class="wb-card__meta">
        <span class="wb-card__added">{{ addedLabel }}</span>
        <span v-if="card.geoLabel" class="wb-card__geo" :title="card.geoTitle || card.geoLabel">{{ card.geoLabel }}</span>
        <span v-if="latencyLabel" class="wb-card__latency" :title="`响应耗时 ${latencyLabel}`">{{ latencyLabel }}</span>
        <span v-if="categoryName" class="wb-card__category" :title="categoryName">{{ categoryName }}</span>
      </div>
    </div>
  </article>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import BookmarkFavicon from './BookmarkFavicon.vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useCategoriesStore } from '../../stores/categories.js'
import { useUiStore } from '../../stores/ui.js'
import { useWorkbenchStore } from '../../stores/workbench.js'
import { useSettingsStore } from '../../stores/settings.js'
import { useOverlay } from '../../composables/useOverlay.js'
import { setDragGhost } from '../../utils/dragDrop.js'
import { useEnrichment } from '../../composables/useEnrichment.js'
import { siteCardModel, statusDisplayOf } from '../../utils/siteCard.js'

const props = defineProps({
  bookmark: { type: Object, required: true },
  selected: { type: Boolean, default: false },
  active: { type: Boolean, default: false }
})

const emit = defineEmits(['select', 'open', 'context', 'star'])

const cats = useCategoriesStore()
const ui = useUiStore()
const wb = useWorkbenchStore()
const settings = useSettingsStore()
const overlay = useOverlay()
const enrichment = useEnrichment()

const cardEl = ref(null)
const coverUrl = ref('')
const coverLoading = ref(false)
const imageFailed = ref(false)
const inspecting = ref(false)
const coverFit = ref('cover')

/**
 * 勾选框：切换多选状态。
 * 与 BookmarkRow 共用同一条路径 —— emit 一个带 ctrlKey 的伪事件，
 * 让父级 `onSelect` 走「切换选中」分支，而不是重新单选或打开链接。
 */
function toggleSelect() {
  emit('select', props.bookmark, { ctrlKey: true, metaKey: true, shiftKey: false })
}
const coverLoaded = ref(false)
const trustedDomains = computed(() => settings.settings.security?.trustedDomains || [])
const card = computed(() => siteCardModel(props.bookmark, trustedDomains.value))/** 未检测 / 缺画像 / 缺安全检测：视口轻检单通道负责出图与画像；已检测才读本地预览缓存 */
const needsInspect = computed(() => {
  const b = props.bookmark
  // 本地服务 / 需代理已有确定结论：后台反复探测只会空打端口或直连重试
  if (['local_ok', 'local_offline', 'proxy_required'].includes(b.status || '')) return false
  if (!b.siteInfo || b.status === 'unknown' || !b.status) return true
  // 存量书签从未做过安全检测时也要纳入（安全检测关闭则不打扰）
  const securityEnabled = settings.settings.security?.enabled !== false
  return securityEnabled && !b.security?.checkedAt
})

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
const visibleTags = computed(() => tags.value.slice(0, 3))

const latencyLabel = computed(() => {
  const ms = Number(props.bookmark.responseTime)
  return ms > 0 ? `${Math.round(ms)}ms` : ''
})

/** 主题色名片背景：仅使用后端校验过的 hex，再用 color-mix 控制透明度 */
const nameplateStyle = computed(() => {
  const color = card.value.themeColor
  if (!color) return {}
  return {
    background: `linear-gradient(135deg, color-mix(in srgb, ${color} 24%, transparent), color-mix(in srgb, ${color} 8%, transparent))`,
    borderColor: `color-mix(in srgb, ${color} 38%, transparent)`,
    '--site-accent': color
  }
})

/** 富媒体类型：视频 / PDF / GitHub 仓库，优先展示已抓取的元数据 */
const kindLabel = computed(() => {
  const url = String(props.bookmark.url || '')
  const meta = props.bookmark.repoMeta || {}
  if (meta.stars) {
    const stars = Number(meta.stars)
    const text = stars >= 1000 ? `${(stars / 1000).toFixed(1)}k` : String(stars)
    return `GitHub ★ ${text}`
  }
  if (props.bookmark.videoDuration) return `视频 ${props.bookmark.videoDuration}`
  if (/\.pdf($|\?)/i.test(url)) return 'PDF'
  if (/(youtube\.com\/watch|youtu\.be\/|bilibili\.com\/video)/i.test(url)) return '视频'
  if (/^https?:\/\/github\.com\/[^/]+\/[^/]+/i.test(url)) return 'GitHub'
  return ''
})

const isVideo = computed(() => /(youtube\.com\/watch|youtu\.be\/|bilibili\.com\/video)/i.test(String(props.bookmark.url || '')))

function openPlayer() {
  overlay.open('reader', {
    bookmarkId: props.bookmark.id,
    url: props.bookmark.url,
    title: props.bookmark.title
  })
}

const status = computed(() => props.bookmark.status || 'unknown')
/** 统一状态展示模型：与列表 / 表格 / 悬停卡 / 检视栏共用同一份口径 */
const statusView = computed(() => statusDisplayOf(props.bookmark))
const statusLabel = computed(() => statusView.value.label)
const statusTitle = computed(() => {
  const code = Number(props.bookmark.statusCode)
  const parts = []
  if (code > 0) parts.push(`HTTP ${code}`)
  if (props.bookmark.statusMessage) parts.push(String(props.bookmark.statusMessage))
  return parts.join(' · ') || statusLabel.value
})

/**
 * 卡片一行提示：
 * - 本地未启动 / 需代理：展示柔和短原因（绝不用红底错误条）
 * - 失效 / 异常：展示 HTTP 码 + 原因
 */
const diagnostic = computed(() => {
  const state = status.value
  if (state === 'local_offline') return '本地服务未启动'
  if (state === 'proxy_required') {
    return props.bookmark.diagnosis?.kind === 'proxy_confirmed'
      ? '直连受阻 · 经代理可达'
      : '直连受阻 · 建议开启代理'
  }
  if (state === 'local_ok') return ''
  if (state !== 'dead' && state !== 'warn') return ''
  const code = Number(props.bookmark.statusCode)
  const reason = String(props.bookmark.statusMessage || '').trim()
  if (!code && !reason) return ''
  const head = code > 0 ? `HTTP ${code}` : statusLabel.value
  return reason ? `${head} · ${reason}` : head
})

/** 提示条的语义级别：仅失效为红色，本地 / 代理走中性柔和色 */
const diagnosticTone = computed(() => {
  if (status.value === 'local_offline' || status.value === 'proxy_required') return 'muted'
  return 'dead'
})

const addedLabel = computed(() => {
  const ts = props.bookmark.addedAt
  if (!ts) return ''
  const date = new Date(ts)
  return Number.isNaN(date.getTime()) ? '' : date.toLocaleDateString('zh-CN', { month: 'short', day: 'numeric' })
})

/** 用域名哈希生成稳定的兜底渐变，避免同一站点色块跳动 */
const coverStyle = computed(() => {
  let hue = 0
  for (const ch of domain.value) hue = (hue * 31 + ch.charCodeAt(0)) % 360
  return {
    '--cover-hue': hue,
    '--cover-hue-2': (hue + 42) % 360
  }
})

async function loadCover(force = false) {
  if (coverLoading.value) return
  if (!force && !props.bookmark.previewHash) return
  const url = props.bookmark.url
  if (!url) return
  coverLoading.value = true
  coverLoaded.value = false
  try {
    // 已检测书签才读本地预览缓存；未检测由巡检单通道一并产图
    const entry = await ui.ensurePreview(url, { bookmarkId: props.bookmark.id, priority: 10 })
    // 过时守卫：虚拟滚动复用时 URL 可能已切换，旧结果绝不能盖掉新卡片
    if (props.bookmark.url !== url) return
    if (entry?.imageDataUrl) coverUrl.value = entry.imageDataUrl
  } catch {
    /* 浏览器演示模式或无预览时降级为站点名片 / 渐变 */
  } finally {
    if (props.bookmark.url === url) coverLoading.value = false
  }
}

/** 根据后端 imageFit 与图片实测比例选择 cover / contain，避免方形 Logo 被拦腰裁切 */
function onCoverLoad(event) {
  const img = event?.target
  if (!img) return
  coverLoaded.value = true
  const width = Number(img.naturalWidth) || 0
  const height = Number(img.naturalHeight) || 0
  const backendFit = props.bookmark.siteInfo?.imageFit
  if (backendFit === 'contain') {
    coverFit.value = 'contain'
    return
  }
  if (!width || !height) return
  coverFit.value = width <= 256 || width / height < 1.25 ? 'contain' : 'cover'
}

let visible = false
let observer = null
let inspectTimer = null

/** 未检测卡片：进入视口时排队轻量补全，并展示柔和检测态 */
function maybeInspect() {
  if (!needsInspect.value) return
  // 只有真正入队才亮检测态，冷却 / 跳过不再误亮 8 秒微光
  if (!enrichment.queueViewportInspect(props.bookmark)) return
  inspecting.value = true
  clearTimeout(inspectTimer)
  inspectTimer = setTimeout(() => {
    inspecting.value = false
  }, 8000)
}

function stopInspectingIfReady() {
  if (props.bookmark.siteInfo || (props.bookmark.status && props.bookmark.status !== 'unknown')) {
    inspecting.value = false
    clearTimeout(inspectTimer)
  }
}

function onVisible() {
  visible = true
  // 已有封面立即展示，不被「需要巡检」阻塞；后台继续触发轻检补齐画像
  if (props.bookmark.previewHash) loadCover()
  if (needsInspect.value) {
    maybeInspect()
  }
}

function onHidden() {
  visible = false
  // 滚出视口：撤销尚未派发的预览 / 轻检请求，让名额给当前屏幕
  ui.cancelQueued(props.bookmark.url)
  enrichment.cancelViewportInspect(props.bookmark.id)
}

function setupObserver() {
  if (typeof IntersectionObserver !== 'function' || !cardEl.value) {
    onVisible()
    return
  }
  observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (entry.isIntersecting) onVisible()
        else onHidden()
      }
    },
    { rootMargin: '200px' }
  )
  observer.observe(cardEl.value)
}

watch(
  () => [props.bookmark.url, props.bookmark.previewHash],
  () => {
    coverUrl.value = ''
    imageFailed.value = false
    coverLoaded.value = false
    coverFit.value = 'cover'
    if (!visible) return
    // 已有封面优先展示；同时继续后台触发轻检
    if (props.bookmark.previewHash) loadCover()
    if (needsInspect.value) maybeInspect()
  }
)

watch(
  () => [props.bookmark.status, props.bookmark.siteInfo, props.bookmark.lastEnrichedAt],
  stopInspectingIfReady
)

/** 按需生成完成后由 window 事件通知刷新封面 */
function onPreviewUpdated(event) {
  if (event?.detail?.url !== props.bookmark.url) return
  coverUrl.value = ''
  imageFailed.value = false
  coverLoaded.value = false
  coverFit.value = 'cover'
  // 只要卡片可见就刷新，不再受 needsInspect 限制（否则已有封面永远不更新）
  if (visible) loadCover(true)
}

onMounted(() => {
  window.addEventListener('preview-updated', onPreviewUpdated)
  // 只有进入视口附近（rootMargin 200px）才请求封面 / 触发轻检
  setupObserver()
})

onUnmounted(() => {
  window.removeEventListener('preview-updated', onPreviewUpdated)
  onHidden()
  observer?.disconnect?.()
  observer = null
  clearTimeout(inspectTimer)
})

function onDragStart(event) {
  wb.startDragBookmark(props.bookmark.id)
  const ids = wb.dragPayload?.ids || [props.bookmark.id]
  try {
    // 双通道：内部 MIME + 纯文本兜底，WebView2 跨元素时至少有一条可用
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
/* 固定封面高度：与虚拟列表 rowHeight 严格匹配，避免底部 meta 被裁切 */
.wb-card__cover {
  aspect-ratio: auto;
  height: 126px;
}

/* 智能封面适配：方形 Logo / 小图居中留白，宽幅横图仍铺满 */
.wb-card__cover-img[data-fit="contain"] {
  object-fit: contain;
  padding: 14px;
  background: color-mix(in srgb, var(--surface-base) 82%, var(--accent-500, transparent));
}

/* 左上角单一徽标容器，避免域名 / 跳转 / 检测态三重叠加 */
.wb-card__tl-badges {
  position: absolute;
  top: 8px;
  left: 8px;
  display: flex;
  align-items: center;
  gap: 5px;
  max-width: calc(100% - 96px);
  pointer-events: none;
  z-index: 2;
}

.wb-card__tl-badges .wb-card__domain {
  position: static;
  max-width: 150px;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-card__tl-badges .wb-card__redirect {
  position: static;
  flex: 0 0 auto;
  top: auto;
  left: auto;
}

/* 检测态移到底部，不再遮挡域名 */
.wb-card__title-row {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  min-width: 0;
}

.wb-card__title-row .wb-card__title {
  flex: 1 1 auto;
  min-width: 0;
}

.wb-card__star {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-tertiary);
  cursor: pointer;
  opacity: 1;
  transition: opacity var(--duration-fast) var(--wb-ease),
    color var(--duration-fast) var(--wb-ease),
    transform var(--dur-fast) var(--ease-spring);
}

.wb-card__star:active svg {
  animation: wb-star-pop 260ms var(--ease-spring);
}

.wb-card__star[data-on="true"] {
  color: var(--accent-500);
  background: color-mix(in srgb, var(--accent-500) 12%, transparent);
}

.wb-card__security {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 0 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-warn) 16%, transparent);
  color: var(--status-warn);
  font-size: 10px;
  line-height: 18px;
  white-space: nowrap;
}

.wb-card__security[data-level="danger"] {
  background: color-mix(in srgb, var(--status-dead) 16%, transparent);
  color: var(--status-dead);
}

.wb-card__reading {
  flex: 0 0 auto;
  padding: 0 5px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-500) 12%, transparent);
  color: var(--accent-500);
  font-size: 10px;
  line-height: 18px;
}

.wb-card__error {
  margin: 4px 0 0;
  padding: 3px 7px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--status-dead) 10%, transparent);
  color: var(--status-dead);
  font-size: 11px;
  line-height: 1.4;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 本地未启动 / 需代理：中性柔和提示条，绝不误用失效红 */
.wb-card__error[data-tone="muted"] {
  background: color-mix(in srgb, var(--status-muted) 12%, transparent);
  color: var(--status-muted);
}

/* 底部 meta 防裁切：延迟永远可见，Geo / 分类可省略 */
.wb-card__meta {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
}

/* 异常卡片同时有描述 / 错误条 / 标签时，描述收紧为一行，meta 不被裁底 */
.wb-card__desc[data-compact="true"] {
  display: -webkit-box;
  -webkit-line-clamp: 1;
  -webkit-box-orient: vertical;
  white-space: normal;
}

.wb-card__added,
.wb-card__latency {
  flex: 0 0 auto;
  white-space: nowrap;
}

.wb-card__meta .wb-card__geo {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-card__category {
  flex: 0 1 auto;
  max-width: 86px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-card__redirect {
  padding: 2px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-warn) 88%, var(--media-overlay-bg-solid) 12%);
  color: var(--media-overlay-fg-strong);
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.02em;
  pointer-events: none;
  z-index: 2;
}

.wb-card__geo,
.wb-card__latency {
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--surface-subtle);
  color: var(--text-secondary);
  font-size: 11px;
  white-space: nowrap;
}

/* 无封面时的高质感「站点名片」 */
.wb-card__nameplate {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 5px;
  padding: 30px 12px 10px;
  border: 1px solid transparent;
  background: linear-gradient(
    135deg,
    hsl(var(--cover-hue, 220) 56% 90% / 0.9),
    hsl(var(--cover-hue-2, 260) 52% 84% / 0.86)
  );
  overflow: hidden;
}

html.dark .wb-card__nameplate {
  background: linear-gradient(
    135deg,
    hsl(var(--cover-hue, 220) 34% 26% / 0.94),
    hsl(var(--cover-hue-2, 260) 36% 19% / 0.92)
  );
}

.wb-card__site-head {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.wb-card__site-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.wb-card__site-name {
  font-size: 13px;
  font-weight: 650;
  line-height: 1.25;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-card__site-meta {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}

.wb-card__site-type,
.wb-card__site-tech {
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 10px;
  line-height: 16px;
  background: color-mix(in srgb, var(--site-accent, var(--accent-500)) 18%, transparent);
  color: color-mix(in srgb, var(--site-accent, var(--accent-500)) 72%, var(--text-primary));
  white-space: nowrap;
}

.wb-card__site-summary {
  margin: 0;
  font-size: 11.5px;
  line-height: 1.45;
  color: var(--text-secondary);
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.wb-card__site-scan {
  /* 左下角：占据 inspecting 时隐藏的 .wb-card__type 位置，避开左上域名与右上状态 */
  position: absolute;
  top: auto;
  bottom: 8px;
  left: 8px;
  transform: none;
  max-width: calc(100% - 96px);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  z-index: 2;
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--site-accent, var(--accent-500)) 20%, transparent);
  color: var(--text-secondary);
  font-size: 10.5px;
  letter-spacing: 0.01em;
  animation: wb-site-pulse 1.6s ease-in-out infinite;
}

@keyframes wb-site-pulse {
  0%, 100% { opacity: 0.62; }
  50% { opacity: 1; }
}

/* 检测中的柔和 shimmer */
.wb-card__nameplate[data-loading="true"]::after {
  content: "";
  position: absolute;
  inset: 0;
  background: linear-gradient(
    100deg,
    transparent 20%,
    rgba(255, 255, 255, 0.32) 50%,
    transparent 80%
  );
  transform: translateX(-100%);
  animation: wb-site-shimmer 1.8s linear infinite;
  pointer-events: none;
}

@keyframes wb-site-shimmer {
  to { transform: translateX(100%); }
}

.wb-card__type {
  position: absolute;
  left: 8px;
  bottom: 8px;
  height: 22px;
  display: inline-flex;
  align-items: center;
  padding: 0 8px;
  border-radius: 999px;
  background: var(--media-overlay-bg);
  color: var(--media-overlay-fg-strong);
  font-size: 11px;
  pointer-events: none;
}
</style>
