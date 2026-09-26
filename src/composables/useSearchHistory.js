/**
 * 搜索历史与输入建议（localStorage 持久化，最多 15 条）。
 *
 * 选中建议时会同时写入：① 活动窗的 `pane.searchQuery`（分栏链路）
 * ② store 全局 `searchQuery`（回收站 / 归档旧视图链路），保证两条链路都不丢。
 */
import { ref } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'

const STORAGE_KEY = 'bm-search-history'
const MAX_ITEMS = 15

export function useSearchHistory() {
  const bm = useBookmarksStore()

  const history = ref(load())
  const showSuggestions = ref(false)

  function load() {
    try {
      const raw = JSON.parse(localStorage.getItem(STORAGE_KEY) || '[]')
      return Array.isArray(raw) ? raw.slice(0, MAX_ITEMS) : []
    } catch {
      return []
    }
  }

  function save() {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(history.value.slice(0, MAX_ITEMS)))
    } catch {
      /* localStorage 不可用时静默 */
    }
  }

  /**
   * 写入一条历史（去重后置顶）。
   * @param {string} query
   */
  function add(query) {
    const q = String(query || '').trim()
    if (!q) return
    history.value = [q, ...history.value.filter((item) => item !== q)].slice(0, MAX_ITEMS)
    save()
  }

  /** 当前全局搜索框的值（旧视图用） */
  function maybeSuggest() {
    if (bm.searchQuery && history.value.length > 0) showSuggestions.value = true
  }

  function onFocus() { maybeSuggest() }
  function onInput() { maybeSuggest() }

  function onBlur() {
    // 延迟关闭，保证点击建议项的事件能先到达
    setTimeout(() => { showSuggestions.value = false }, 200)
  }

  /**
   * 选中一条建议。
   * @param {string} q
   */
  function select(q) {
    const pane = bm.getPane(bm.activeSide)
    if (pane) pane.searchQuery = q
    bm.searchQuery = q
    showSuggestions.value = false
    add(q)
  }

  return { history, showSuggestions, onFocus, onInput, onBlur, select }
}
