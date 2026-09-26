/**
 * 键盘导航（P0-12 修复）。
 *
 * 修复点：`focusedIndex` 之前索引的是**全量** `filtered`，而渲染走的是**当页**列表，
 * 导致方向键高亮与视觉错位、按到第 61 条就开始跳空。现在：
 *  - 索引对象统一为「指定窗的当页数组」（旧视图为 `paginatedFiltered`）
 *  - 到当前页边界自动翻页，翻页后高亮停在第 1 条
 *  - 页码变化时自动复位，避免越界
 *
 * 焦点位置存放在**模块作用域**并按窗分键，保证多个 OrganizerPane 实例
 * 与 HomeView 拿到的是同一份状态（同一时刻只有一窗处于焦点）。
 */
import { computed, reactive, toValue, watch } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'

/** 回收站 / 归档旧视图的伪窗名 */
const LEGACY = '__legacy__'

/** @type {Record<string, number>} 窗 → 高亮下标（模块级单例） */
const focusMap = reactive({ left: 0, right: 0, [LEGACY]: 0 })

export function useGridNavigation(sideArg) {
  const bm = useBookmarksStore()

  /** 是否处于回收站 / 归档旧视图（单窗全量语义） */
  const legacy = computed(() => bm.showRecycled || bm.showArchived)

  /** 当前导航所属的"窗" */
  const side = computed(() => {
    if (legacy.value) return LEGACY
    const raw = toValue(sideArg)
    return raw === 'left' || raw === 'right' ? raw : bm.activeSide
  })

  /** 当前高亮下标（可写 computed，直接映射到全局 focusMap） */
  const focusedIndex = computed({
    get: () => focusMap[side.value] ?? 0,
    set: (v) => { focusMap[side.value] = v }
  })

  /** 当前用来做下标索引的列表：当页数组 */
  const list = computed(() => (legacy.value ? bm.paginatedFiltered : bm.pagedFor(side.value)))

  /** 当前分页元信息 */
  const info = computed(() => (
    legacy.value
      ? { page: bm.currentPage, totalPages: bm.totalPages, total: bm.flatFiltered.length }
      : bm.pageInfoFor(side.value)
  ))

  /** 高亮的那一条，越界返回 null */
  const current = computed(() => list.value[focusedIndex.value] || null)

  /**
   * 切换页码。
   * @param {number} page
   */
  function setPage(page) {
    if (legacy.value) {
      bm.currentPage = Math.min(Math.max(page, 1), Math.max(bm.totalPages, 1))
      return
    }
    bm.setPanePage(side.value, page)
  }

  /** 复位到第 1 条（空列表则为 0，渲染时自然无高亮） */
  function reset() {
    focusedIndex.value = 0
  }

  /**
   * 相对移动焦点；到边界自动翻页。
   * @param {number} delta +1 向下 / -1 向上
   */
  function move(delta) {
    const len = list.value.length
    if (len === 0) return
    const next = focusedIndex.value + delta
    if (next >= len) {
      // 末页回环到首条，否则翻下一页并停在首条
      if (info.value.page >= info.value.totalPages) focusedIndex.value = 0
      else {
        setPage(info.value.page + 1)
        focusedIndex.value = 0
      }
      return
    }
    if (next < 0) {
      if (info.value.page <= 1) focusedIndex.value = len - 1
      else {
        setPage(info.value.page - 1)
        focusedIndex.value = 0
      }
      return
    }
    focusedIndex.value = next
  }

  // 页码变化 → 高亮回到第 1 条
  // （依赖 page 而非整个 list，避免任何书签变更都把焦点弹回首位）
  watch(() => info.value.page, () => { focusedIndex.value = 0 })

  return { focusedIndex, list, info, current, move, reset, setPage }
}
