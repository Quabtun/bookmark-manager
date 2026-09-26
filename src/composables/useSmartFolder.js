/**
 * 智能文件夹（P0-10）：保存 / 应用 / 删除 / 条件摘要。
 *
 * 数据落在 `settings.smartFolders`，结果集由 `stores/bookmarks.js` 的
 * `smartFolderResults(id)` 计算；本 composable 只负责编排，不重复实现筛选逻辑。
 *
 * 约定：智能文件夹的 key 形如 `smart:<id>`，写入 viewState 的 selectedKey；
 * `stores/bookmarks.js#baseListFor` 识别该前缀后改为走 smartFolderResults。
 */
import { computed } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useSettingsStore } from '../stores/settings.js'
import { useViewStateStore } from '../stores/viewState.js'

/** 智能文件夹 key 前缀 */
const SMART_PREFIX = 'smart:'

const SORT_LABEL = {
  custom: '手动排序', title: '标题', addedAt: '添加时间',
  status: '校验状态', url: 'URL', frequency: '打开次数'
}
const STATUS_LABEL = {
  all: '全部', ok: '正常', warn: '异常', dead: '失效', redirect: '跳转', unknown: '未检查'
}
const READ_LABEL = { unread: '未读', reading: '在读', done: '已读' }

export function useSmartFolder() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const settings = useSettingsStore()
  const viewState = useViewStateStore()

  /** 全部智能文件夹（持久化在 settings 里，响应式） */
  const folders = computed(() => settings.settings.smartFolders || [])

  /**
   * 生成智能文件夹 key。
   * @param {string} id
   * @returns {string}
   */
  function keyOf(id) {
    return SMART_PREFIX + id
  }

  /** 某一窗当前正在应用的智能文件夹 id（没有则空串） */
  function activeId(side) {
    const key = bm.selectedKeyFor(side) || ''
    return key.startsWith(SMART_PREFIX) ? key.slice(SMART_PREFIX.length) : ''
  }

  /**
   * 把某一窗当前的筛选条件导出为摘要行（供保存弹窗展示）。
   * @param {'left'|'right'} side
   * @returns {Array<{label:string,value:string}>}
   */
  function summary(side) {
    const pane = bm.getPane(side)
    const rows = []
    if (pane.searchQuery) rows.push({ label: '搜索', value: pane.searchQuery })
    if (pane.statusFilter && pane.statusFilter !== 'all') {
      rows.push({ label: '校验状态', value: STATUS_LABEL[pane.statusFilter] || pane.statusFilter })
    }
    if (pane.readFilter) rows.push({ label: '阅读状态', value: READ_LABEL[pane.readFilter] || pane.readFilter })
    if (pane.tagFilter) rows.push({ label: '标签', value: '#' + pane.tagFilter })
    const key = bm.selectedKeyFor(side) || ''
    if (key && !key.startsWith(SMART_PREFIX) && key !== 'all') {
      rows.push({ label: '所在分类', value: key === 'unclassified' ? '未分类' : (cats.byId[key]?.name || key) })
    }
    rows.push({
      label: '排序',
      value: (SORT_LABEL[pane.sortBy] || pane.sortBy) + (pane.sortOrder === 'asc' ? ' 升序' : ' 降序')
    })
    return rows
  }

  /**
   * 把某一窗当前条件保存为一个智能文件夹。
   * @param {'left'|'right'} side
   * @param {string} name
   * @returns {Promise<object|null>} 新建的文件夹对象
   */
  async function save(side, name) {
    const trimmed = (name || '').trim()
    if (!trimmed) return null
    const pane = bm.getPane(side)
    const folder = {
      id: 'sf-' + Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 7),
      name: trimmed,
      query: pane.searchQuery || '',
      statusFilter: pane.statusFilter || 'all',
      readFilter: pane.readFilter || '',
      tagFilter: pane.tagFilter || '',
      categoryKey: bm.selectedKeyFor(side) || '',
      sortBy: pane.sortBy || 'addedAt',
      sortOrder: pane.sortOrder || 'desc',
      createdAt: Date.now()
    }
    await settings.save({ smartFolders: [...folders.value, folder] })
    if (window.$toast) window.$toast(`已保存智能文件夹「${trimmed}」`, 'success')
    return folder
  }

  /**
   * 把一个智能文件夹应用到某一窗（写回窗筛选状态 + 切换选中 key）。
   * @param {'left'|'right'} side
   * @param {string} id
   */
  function apply(side, id) {
    const folder = folders.value.find((f) => f.id === id)
    if (!folder) return
    Object.assign(bm.getPane(side), {
      searchQuery: folder.query || '',
      statusFilter: folder.statusFilter || 'all',
      readFilter: folder.readFilter || '',
      tagFilter: folder.tagFilter || '',
      sortBy: folder.sortBy || 'addedAt',
      sortOrder: folder.sortOrder || 'desc',
      page: 1
    })
    const key = keyOf(id)
    if (side === 'left') viewState.selectLeft(key)
    else viewState.selectRight(key)
    try { bm.setActiveSide(side) } catch { /* 忽略：未初始化 */ }
  }

  /**
   * 删除智能文件夹；若某窗正在应用它，则回落到该窗默认视图。
   * @param {string} id
   */
  async function remove(id) {
    await settings.save({ smartFolders: folders.value.filter((f) => f.id !== id) })
    const key = keyOf(id)
    if (bm.selectedKeyFor('left') === key) viewState.selectLeft('unclassified')
    if (bm.selectedKeyFor('right') === key) viewState.selectRight('')
  }

  /** 某个智能文件夹的结果条数 */
  function countOf(id) {
    return bm.smartFolderResults(id).length
  }

  return { folders, keyOf, activeId, summary, save, apply, remove, countOf, SMART_PREFIX }
}
