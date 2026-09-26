/**
 * 悬停预览 + 右侧交互式网页预览栏 + 多标签 Tab（P1-01）。
 *
 * 三件事原本散落在 HomeView 的四个 ref 里，这里收成一个 composable：
 *  - 卡片悬停 300ms 后弹出的 `PreviewPopup`（跟随鼠标并做视口边界收敛）
 *  - 右侧常驻 `WebPreview` 面板及其可见性（Ctrl+B 切换）
 *  - 已打开网址的 Tab 栏（新增 / 选择 / 关闭 / 全部关闭）
 */
import { ref } from 'vue'

/** 悬停预览浮层尺寸，用于视口边界收敛 */
const POPUP_W = 320
const POPUP_H = 280
const HOVER_DELAY = 300

export function useHoverPreview() {
  /** PreviewPopup 状态 */
  const visible = ref(false)
  const bookmark = ref(null)
  const pos = ref({ x: 0, y: 0 })

  /** 右侧 WebPreview 面板状态 */
  const panel = ref({ visible: false, url: '', title: '', width: 480 })

  /** 多标签预览 */
  const tabs = ref([])
  const activeTabId = ref('')

  /** 最近一次鼠标位置（悬停浮层定位依赖它） */
  const lastMouse = { x: 0, y: 0 }
  let timer = null

  function trackMouse(e) {
    lastMouse.x = e.clientX
    lastMouse.y = e.clientY
  }

  /**
   * 卡片悬停进入：延迟弹出浮层。
   * @param {{id:string, url:string, title?:string}} b
   */
  function onHover(b) {
    clearTimeout(timer)
    bookmark.value = b
    timer = setTimeout(() => {
      let x = lastMouse.x + 14
      let y = lastMouse.y - 20
      if (x + POPUP_W > window.innerWidth) x = lastMouse.x - POPUP_W - 10
      if (y + POPUP_H > window.innerHeight) y = window.innerHeight - POPUP_H - 10
      pos.value = { x: Math.max(x, 10), y: Math.max(y, 10) }
      visible.value = true
    }, HOVER_DELAY)
  }

  /** 卡片悬停离开：数据已由主进程持久化，这里只隐藏浮层 */
  function onLeave() {
    clearTimeout(timer)
    visible.value = false
  }

  /**
   * 打开一条新 Tab 并同步展示到右侧预览栏。
   * @param {string} url
   * @param {string} [title]
   */
  function addTab(url, title) {
    const id = 'tab-' + Date.now() + '-' + tabs.value.length
    tabs.value = [...tabs.value, { id, url, title: title || url }]
    activeTabId.value = id
    openInPanel(url, title)
  }

  /**
   * 把某个 URL 显示到右侧预览栏。
   * @param {string} url
   * @param {string} [title]
   */
  function openInPanel(url, title) {
    panel.value = { ...panel.value, visible: true, url, title: title || url }
  }

  /**
   * 选中某个 Tab。
   * @param {string} tabId
   */
  function selectTab(tabId) {
    activeTabId.value = tabId
    const tab = tabs.value.find((t) => t.id === tabId)
    if (tab) openInPanel(tab.url, tab.title)
  }

  /**
   * 关闭某个 Tab。
   * @param {string} tabId
   */
  function closeTab(tabId) {
    const idx = tabs.value.findIndex((t) => t.id === tabId)
    if (idx === -1) return
    const next = tabs.value.filter((t) => t.id !== tabId)
    tabs.value = next
    if (activeTabId.value !== tabId) return
    if (next.length > 0) selectTab(next[Math.min(idx, next.length - 1)].id)
    else {
      activeTabId.value = ''
      panel.value = { ...panel.value, visible: false }
    }
  }

  /** 关闭全部 Tab */
  function closeAllTabs() {
    tabs.value = []
    activeTabId.value = ''
    panel.value = { ...panel.value, visible: false }
  }

  /** Ctrl+B：切换右侧预览栏 */
  function togglePanel() {
    panel.value = { ...panel.value, visible: !panel.value.visible }
  }

  return {
    visible, bookmark, pos, panel, tabs, activeTabId,
    trackMouse, onHover, onLeave,
    addTab, openInPanel, selectTab, closeTab, closeAllTabs, togglePanel
  }
}
