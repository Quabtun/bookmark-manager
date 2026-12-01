<template>
  <aside class="reader-drawer" :data-theme="theme">
    <header class="reader-drawer__head">
      <button class="wb-icon-btn" title="关闭阅读器 (Esc)" @click="$emit('cancel')">
        <FluentIcon name="chevronRight" :size="15" />
      </button>
      <div class="reader-drawer__brand">
        <FluentIcon name="bookmark" :size="14" />
        <span>离线阅读</span>
      </div>
      <div class="reader-drawer__actions">
        <button class="wb-icon-btn" title="重新抓取正文" :disabled="loading" @click="loadArticle(true)">
          <FluentIcon name="refresh" :size="14" />
        </button>
        <button class="wb-icon-btn" title="减小字号" @click="shrink">A−</button>
        <button class="wb-icon-btn" title="增大字号" @click="grow">A+</button>
        <button class="wb-icon-btn" :title="theme === 'paper' ? '切换深色' : '切换羊皮纸'" @click="toggleTheme">
          {{ theme === 'paper' ? '◐' : '◑' }}
        </button>
      </div>
    </header>

    <div v-if="loading" class="reader-drawer__loading">
      <div v-for="i in 7" :key="i" class="reader-skeleton" :style="{ width: 92 - i * 6 + '%' }"></div>
    </div>

    <div v-else-if="error" class="reader-drawer__empty">
      <span class="wb-empty__icon"><FluentIcon name="warning" :size="22" /></span>
      <p class="wb-empty__title">正文不可用</p>
      <p class="wb-empty__hint">{{ error }}</p>
      <button class="btn mt-2" @click="loadArticle(true)">重新抓取</button>
    </div>

    <div v-else ref="scrollEl" class="reader-drawer__scroll">
      <h1 class="reader-title">{{ article.title || title || domain }}</h1>
      <div class="reader-meta">
        <span>{{ domain }}</span>
        <span v-if="isPdf">PDF</span>
        <span v-if="article.wordCount">{{ article.wordCount }} 字</span>
        <span v-if="article.fetchedAt">{{ fetchedLabel }}</span>
      </div>

      <!-- 已保存高亮：点击删除单条 -->
      <div v-if="highlights.length" class="reader-highlights">
        <span class="reader-highlights__label">高亮 {{ highlights.length }}</span>
        <span v-for="(mark, index) in highlights" :key="index" class="reader-highlight-chip" :title="mark">
          <span class="reader-highlight-chip__text">{{ mark }}</span>
          <button class="reader-highlight-chip__del" title="删除该高亮" @click="removeHighlight(mark)">×</button>
        </span>
      </div>

      <!-- PDF 不放开全局 frame-src；改用安全降级卡片，交给系统浏览器打开 -->
      <div v-if="isPdf" class="reader-drawer__empty">
        <span class="wb-empty__icon"><FluentIcon name="info" :size="22" /></span>
        <p class="wb-empty__title">PDF 预览已禁用内嵌</p>
        <p class="wb-empty__hint">为避免放开任意网页框架与 SSRF 风险，PDF 请使用系统浏览器打开。</p>
        <button class="btn mt-2" @click="openOriginal">在浏览器打开 PDF</button>
      </div>
      <iframe
        v-else-if="isVideo"
        class="reader-video"
        :src="videoEmbedUrl"
        title="视频播放器"
        sandbox="allow-scripts allow-same-origin allow-presentation allow-popups"
        referrerpolicy="strict-origin-when-cross-origin"
        allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture"
        allowfullscreen
      ></iframe>

      <div v-else-if="unsupportedVideo" class="reader-drawer__empty">
        <span class="wb-empty__icon"><FluentIcon name="warning" :size="22" /></span>
        <p class="wb-empty__title">无法内嵌该视频</p>
        <p class="wb-empty__hint">未能从链接中解析出合法的视频 ID，请改用下方按钮在浏览器打开。</p>
        <button class="btn mt-2" @click="openOriginal">在浏览器打开</button>
      </div>

      <article v-else ref="contentEl" class="reader-content" :style="{ fontSize: fontSize + 'px' }" @mouseup="onSelect">
        <p v-for="(para, index) in paragraphs" :key="index" v-html="renderParagraph(para)"></p>
      </article>

      <footer class="reader-foot">
        <button class="btn" @click="openOriginal">{{ isPdf ? '在新窗口打开 PDF' : '在浏览器打开原文' }}</button>
      </footer>
    </div>

    <transition name="fade">
      <div v-if="selectionText" class="reader-selection">
        <span class="truncate">{{ selectionText }}</span>
        <button class="btn-accent text-xs px-2.5" @click="addHighlight">高亮</button>
        <button class="btn-ghost text-xs px-2" @click="selectionText = ''">取消</button>
      </div>
    </transition>
  </aside>
</template>

<script setup>
import { computed, nextTick, onMounted, ref } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { isPdfUrl, isVideoHostUrl, videoEmbedUrlOf, videoInfoOf } from '../../utils/mediaUrl.js'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useBookmarkActions } from '../../composables/useBookmarkActions.js'

const props = defineProps({
  bookmarkId: { type: String, default: '' },
  url: { type: String, default: '' },
  title: { type: String, default: '' }
})
const emit = defineEmits(['cancel'])

const article = ref({})
const loading = ref(true)
const error = ref('')
const selectionText = ref('')

/** localStorage 在隐私模式 / 配额耗尽时会抛异常：阅读偏好失败不应影响正文 */
function readStored(key, fallback = '') {
  try {
    return localStorage.getItem(key) ?? fallback
  } catch {
    return fallback
  }
}

function writeStored(key, value) {
  try {
    localStorage.setItem(key, String(value))
  } catch {
    /* 忽略存储失败，仅影响下次打开时的偏好记忆 */
  }
}

const fontSize = ref(Number(readStored('reader.fontSize')) || 17)
const theme = ref(readStored('reader.theme', 'paper'))
const highlights = ref(readHighlights())
const contentEl = ref(null)
const scrollEl = ref(null)

const domain = computed(() => {
  try {
    return new URL(props.url).hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
})

const isPdf = computed(() => isPdfUrl(props.url))
const videoInfo = computed(() => videoInfoOf(props.url))
const isVideo = computed(() => videoInfo.value !== null)
const videoEmbedUrl = computed(() => videoEmbedUrlOf(videoInfo.value))
// 属于视频站但解析不出合法 ID：明确提示无法内嵌，绝不回退原始 URL
const unsupportedVideo = computed(() => isVideoHostUrl(props.url) && videoInfo.value === null)

const paragraphs = computed(() => {
  const content = String(article.value?.content || '').trim()
  if (!content) return []
  return content.split(/\n{2,}/).filter((p) => p.trim())
})

const fetchedLabel = computed(() => {
  const ts = article.value?.fetchedAt
  if (!ts) return ''
  const date = new Date(ts)
  return Number.isNaN(date.getTime())
    ? ''
    : `归档于 ${date.toLocaleDateString('zh-CN')}`
})

function highlightKey() {
  return `reader.highlights.${props.bookmarkId || props.url}`
}

function readHighlights() {
  try {
    const raw = localStorage.getItem(`reader.highlights.${props.bookmarkId || props.url}`)
    return raw ? JSON.parse(raw) : []
  } catch {
    return []
  }
}

function escapeHtml(text) {
  return String(text)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
}

function renderParagraph(text) {
  const source = String(text)
  const marks = (highlights.value || [])
    .map((mark) => String(mark || ''))
    .filter((mark) => mark.length > 0)
  if (marks.length === 0) return escapeHtml(source)

  // 在纯文本上计算高亮区间，再逐段转义拼装；避免正则替换破坏标签或 $ 模板
  const ranges = []
  for (const mark of marks) {
    let cursor = source.indexOf(mark)
    while (cursor !== -1) {
      ranges.push([cursor, cursor + mark.length])
      cursor = source.indexOf(mark, cursor + mark.length)
    }
  }
  ranges.sort((a, b) => a[0] - b[0] || b[1] - a[1])
  const merged = []
  for (const range of ranges) {
    const last = merged[merged.length - 1]
    if (last && range[0] < last[1]) {
      last[1] = Math.max(last[1], range[1])
    } else {
      merged.push([range[0], range[1]])
    }
  }

  let html = ''
  let cursor = 0
  for (const [start, end] of merged) {
    html += escapeHtml(source.slice(cursor, start))
    html += `<mark>${escapeHtml(source.slice(start, end))}</mark>`
    cursor = end
  }
  html += escapeHtml(source.slice(cursor))
  return html
}

async function loadArticle(force = false) {
  if (isPdf.value || isVideo.value || unsupportedVideo.value) {
    article.value = {
      title: props.title,
      url: props.url,
      content: '',
      wordCount: 0,
      fetchedAt: 0
    }
    loading.value = false
    return
  }
  loading.value = true
  error.value = ''
  try {
    if (!force) {
      const cached = await window.api.invoke('article:get', props.bookmarkId)
      if (cached && cached.content) {
        article.value = cached
        restoreHighlights(cached.extra?.highlights)
        loading.value = false
        return
      }
    }
    const fetched = await window.api.invoke('article:fetch', props.bookmarkId, props.url)
    if (!fetched || fetched.error) throw new Error(fetched?.error || '无法抓取正文')
    article.value = fetched
  } catch (err) {
    error.value = String(err?.message || err || '无法抓取正文')
  } finally {
    loading.value = false
    await nextTick()
    scrollEl.value?.scrollTo?.({ top: 0 })
  }
}

function onSelect() {
  const selection = window.getSelection()
  const text = String(selection?.toString() || '').trim()
  selectionText.value = text.length >= 2 && text.length <= 240 ? text : ''
}

function addHighlight() {
  const text = selectionText.value.trim()
  if (!text) return
  if (!highlights.value.includes(text)) {
    highlights.value = [...highlights.value, text]
    persistHighlights()
    window.$toast?.('已高亮', 'success')
  }
  selectionText.value = ''
}

/** 从正文缓存恢复已保存高亮（本地存储丢失时兜底） */
function restoreHighlights(list) {
  if (!Array.isArray(list) || list.length === 0) return
  const merged = [...new Set([...highlights.value, ...list.filter((item) => typeof item === 'string')])]
  highlights.value = merged
  try {
    localStorage.setItem(highlightKey(), JSON.stringify(merged))
  } catch {
    /* 忽略 */
  }
}

function persistHighlights() {
  try {
    localStorage.setItem(highlightKey(), JSON.stringify(highlights.value))
  } catch {
    /* 忽略 */
  }
  window.api.invoke('article:save', {
    bookmarkId: props.bookmarkId,
    extra: { highlights: highlights.value }
  }).catch(() => {})
}

/** 删除单条高亮：同步 localStorage 与正文仓库 */
function removeHighlight(mark) {
  highlights.value = highlights.value.filter((item) => item !== mark)
  persistHighlights()
  window.$toast?.('已删除高亮', 'info')
}

function grow() {
  fontSize.value = Math.min(23, fontSize.value + 1)
  writeStored('reader.fontSize', fontSize.value)
}

function shrink() {
  fontSize.value = Math.max(14, fontSize.value - 1)
  writeStored('reader.fontSize', fontSize.value)
}

function toggleTheme() {
  theme.value = theme.value === 'paper' ? 'dark' : 'paper'
  writeStored('reader.theme', theme.value)
}

function openOriginal() {
  // 必须复用统一安全拦截：直接 browser:open 会绕过高危提示且不计 openCount
  const bm = useBookmarksStore()
  const target = bm.getById(props.bookmarkId) || {
    id: props.bookmarkId,
    url: props.url,
    title: props.title
  }
  useBookmarkActions().openExternal(target)
}

onMounted(() => loadArticle(false))
</script>
