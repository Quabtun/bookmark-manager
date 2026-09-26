/**
 * Spotlight 快捷搜索（独立于 overlay 栈的全屏命令面板）。
 *
 * 状态定义在**模块作用域**做成单例，这样 TopNavBar（ Ctrl+Shift+K 入口）
 * 与 HomeView（面板渲染方）无需父子关系即可共享。
 * 不入 overlay 栈：它是全屏命令面板，语义与模态对话框不同，且已有独立 z-index。
 */
import { computed, ref } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'

const MAX_RESULTS = 20

const visible = ref(false)
const query = ref('')
const index = ref(0)

/** HTML 转义，防止 XSS */
function escapeHtml(s) {
  return String(s || '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')
}

/**
 * 评分搜索：标题 > 标签 > URL > 备注。
 * @param {string} rawQuery
 * @returns {Array<any>} 带 _score / _highlight / catColor / categoryName 的书签副本
 */
function searchAll(rawQuery) {
  const q = String(rawQuery || '').trim().toLowerCase()
  if (!q) return []
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const all = bm.bookmarks.filter((b) => !b.recycled && !b.archived)
  const scored = []
  for (const b of all) {
    const title = (b.title || '').toLowerCase()
    const url = (b.url || '').toLowerCase()
    const tags = b.tags || []
    const tagsText = tags.join(' ').toLowerCase()
    const notes = (b.notes || '').toLowerCase()
    let score = 0
    if (title === q) score += 100
    else if (title.startsWith(q)) score += 80
    else if (title.includes(q)) score += 60
    if (url.includes(q)) score += 40
    if (tags.some((t) => t.toLowerCase() === q)) score += 50
    else if (tagsText.includes(q)) score += 30
    if (notes.includes(q)) score += 20
    if (score > 0) {
      const re = new RegExp('(' + q.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + ')', 'gi')
      const cat = cats.byId[b.categoryId]
      scored.push({
        ...b,
        _score: score,
        _highlight: escapeHtml(b.title || b.url).replace(re, '<span class="text-accent font-semibold">$1</span>'),
        catColor: cat?.color || 'var(--text-secondary)',
        categoryName: cat?.name || ''
      })
    }
  }
  scored.sort((a, b) => b._score - a._score)
  return scored.slice(0, MAX_RESULTS)
}

/** Spotlight 结果：随 query 变化重算 */
const results = computed(() => {
  try {
    return searchAll(query.value)
  } catch {
    return []
  }
})

function open() {
  visible.value = true
  query.value = ''
  index.value = 0
}

function close() {
  visible.value = false
}

function toggle() {
  if (visible.value) close()
  else open()
}

/** 上下移动高亮 */
function move(delta) {
  const len = results.value.length
  if (len === 0) {
    index.value = 0
    return
  }
  index.value = Math.max(0, Math.min(len - 1, index.value + delta))
}

/**
 * 打开当前高亮项。
 * @param {{shiftKey?: boolean}} [event] Shift 表示用外部浏览器打开
 */
function openCurrent(event = {}) {
  const item = results.value[index.value]
  if (!item) return
  try {
    const bm = useBookmarksStore()
    bm.recordOpen(item.id)
    if (event && event.shiftKey) window.api.invoke('previewWindow:create', item.url, item.title || item.url)
    else window.api.invoke('browser:open', item.url)
  } catch {
    /* api 未就绪时静默 */
  }
  close()
}

/**
 * Spotlight 面板内的键盘处理。
 * @param {KeyboardEvent} e
 */
function onKeydown(e) {
  if (e.key === 'ArrowDown') {
    e.preventDefault()
    move(1)
  } else if (e.key === 'ArrowUp') {
    e.preventDefault()
    move(-1)
  } else if (e.key === 'Escape') {
    e.preventDefault()
    close()
  } else if (e.key === 'Enter') {
    e.preventDefault()
    openCurrent(e)
  }
}

export function useSpotlight() {
  return { visible, query, index, results, open, close, toggle, move, openCurrent, onKeydown }
}
