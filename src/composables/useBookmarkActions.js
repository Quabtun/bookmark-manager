/**
 * 单条书签动作（P0-08 / P1-01）：复制链接 / 标题 / Markdown、外部浏览器打开、
 * 新窗口、二维码、服务器位置、归类、归档 / 取消归档 / 还原 / 删除。
 *
 * 所有动作都**接收显式 bookmark 对象**，不再读取某个全局 `quickMenu.bookmarkId`，
 * 这样详情面板（P0-08）与卡片右键菜单可以共用同一份实现。
 * 库级维护动作（刷新全部图标 / 清空）见 `useMaintenance.js`。
 */
import { useOverlay } from './useOverlay.js'
import { useConfirm } from './useConfirm.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useWorkbenchStore } from '../stores/workbench.js'
import { useSettingsStore } from '../stores/settings.js'
import { useJobsStore } from '../stores/jobs.js'
import { securityModel } from '../utils/siteCard.js'

export function useBookmarkActions() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const wb = useWorkbenchStore()
  const settings = useSettingsStore()
  const jobs = useJobsStore()
  const overlay = useOverlay()
  const confirmAction = useConfirm()

  /**
   * 写剪贴板。
   * @param {string} text
   */
  function copy(text) {
    navigator.clipboard.writeText(text)
  }

  /** @param {{url:string}} b */
  function copyUrl(b) { copy(b.url); window.$toast('URL 已复制', 'success') }
  /** @param {{title?:string, url:string}} b */
  function copyTitle(b) { copy(b.title || b.url); window.$toast('标题已复制', 'success') }
  /** @param {{title?:string, url:string}} b */
  function copyMarkdown(b) { copy(`[${b.title || b.url}](${b.url})`); window.$toast('已复制 Markdown 链接', 'success') }

  /**
   * 用外部浏览器打开。
   * 安全检测开启时，非信任 danger / caution 先进入统一安全警告浮层，
   * 用户确认后才真正打开；记录打开次数也延后到确认之后。
   * @param {{id:string, url:string}} b
   */
  function openExternal(b) {
    if (!b?.url) return
    const securitySettings = settings.settings.security || {}
    const model = securityModel(b, securitySettings.trustedDomains || [])
    const enabled = securitySettings.enabled !== false
    const blockDanger = enabled && securitySettings.blockOnOpen !== false && model.isDanger
    const warnCaution = enabled && securitySettings.warnOnCaution === true && model.isCaution
    // 无需拦截：直接打开
    if (!blockDanger && !warnCaution) {
      doOpen(b)
      return
    }
    // 警告浮层已打开：连点必须丢弃，绝不能绕过拦截直接放行
    if (overlay.isOpen('securityWarning')) return
    overlay.open('securityWarning', {
      bookmark: b,
      security: model,
      onConfirm: (payload) => {
        if (payload?.trustDomain) trustDomain(b)
        doOpen(b)
      },
      onCancel: () => window.$toast?.('已取消访问该链接', 'info')
    })
  }

  function doOpen(b) {
    bm.recordOpen(b.id)
    window.api.invoke('browser:open', b.url)
  }

  /** 安全警告浮层里的「信任域名并访问」：写入全局白名单并刷新设置。 */
  async function trustDomain(b) {
    try {
      const result = await window.api.invoke('security:trust', b.id, true, 'domain')
      if (result?.error) {
        window.$toast?.(result.error, 'error')
        return false
      }
      // recordOpen 可能已克隆替换书签对象：必须写回内存中的实时实例
      const live = bm.getById(b.id) || b
      if (result?.security) live.security = result.security
      await settings.load()
      window.$toast?.('已信任该站点域名，后续不再拦截', 'success')
      return true
    } catch {
      /* 演示模式或后端不可用时只放行本次 */
      return false
    }
  }

  /**
   * 安全扫描前置检查：自动检测关闭时先询问并开启，
   * 否则后端会直接拒绝，用户只会看到「点了没反应」。
   * @param {() => Promise<void>} run
   */
  function withSecurityEnabled(run) {
    const current = settings.settings.security || {}
    if (current.enabled !== false) return run()
    confirmAction(
      '站点安全检测当前处于关闭状态，是否立即开启并开始扫描？',
      async () => {
        const ok = await settings.save({ security: { ...current, enabled: true } })
        if (!ok) return
        await run()
      },
      { title: '开启安全检测', confirmText: '开启并扫描', danger: false }
    )
    return undefined
  }

  /** 单条安全扫描（后台作业，不阻塞 UI）。 */
  async function scanSecurity(b) {
    if (!b?.id) return null
    return withSecurityEnabled(async () => {
      const created = await jobs.create('security', { bookmarkIds: [b.id] })
      if (!created) return null
      window.$toast?.('已加入安全扫描队列', 'info')
      return created
    })
  }

  /** 批量安全扫描。 */
  async function scanSecurityBatch(ids) {
    const list = [...new Set((ids || []).filter(Boolean))]
    if (!list.length) return null
    return withSecurityEnabled(async () => {
      const created = await jobs.create('security', { bookmarkIds: list })
      if (!created) return null
      window.$toast?.(`已提交 ${list.length} 条安全扫描`, 'info')
      return created
    })
  }

  /**
   * 二维码浮层。
   * @param {{url:string, title?:string}} b
   */
  function showQrCode(b) { overlay.open('qr', { url: b.url, title: b.title || b.url }) }

  /**
   * 归类到某个分类。
   * @param {{id:string}} b
   * @param {string} categoryId
   */
  async function assignTo(b, categoryId) {
    const ok = await bm.moveToCategory(b.id, categoryId, { manual: true })
    if (ok) window.$toast(`已分类至「${cats.byId[categoryId]?.name || categoryId}」`, 'success')
  }

  /** 标签管理浮层 */
  function openTagManager() { overlay.open('tagManager', {}) }

  /** @param {{id:string, title?:string, url:string}} b */
  async function archive(b) {
    if (await bm.archive(b.id)) window.$toast(`已归档「${b.title || b.url}」`, 'info')
  }
  /** @param {{id:string, title?:string, url:string}} b */
  async function unarchive(b) {
    if (await bm.unarchive(b.id)) window.$toast(`已取消归档「${b.title || b.url}」`, 'success')
  }
  /** @param {{id:string, title?:string, url:string}} b */
  async function restore(b) {
    if (await bm.restore(b.id)) window.$toast(`已还原「${b.title || b.url}」`, 'success')
  }

  /**
   * 移入回收站 / 回收站内永久删除（按当前视图自动判断）。
   * @param {{id:string, title?:string, url:string}} b
   */
  function remove(b) {
    if (wb.collection === 'recycled') {
      confirmAction(`永久删除书签「${b.title || b.url}」？\n\n此操作不可恢复！`, async () => {
        const r = await window.api.invoke('bm:delete', b.id)
        if (r?.error) return window.$toast('永久删除失败: ' + r.error, 'error')
        bm.bookmarks = bm.bookmarks.filter((x) => x.id !== b.id)
        // 永久删除后同步剪除撤销记录，避免 Ctrl+Z 指向已不存在的书签
        bm.pruneUndoForIds([b.id])
        window.$toast('已永久删除', 'info')
      }, { title: '永久删除', confirmText: '永久删除' })
      return
    }
    confirmAction(`删除书签「${b.title || b.url}」？\n将移入回收站，可恢复。`, async () => {
      const ok = await bm.remove(b.id)
      if (ok !== false) window.$toast('已移入回收站', 'info')
    }, { title: '删除书签', confirmText: '删除' })
  }

  return {
    copyUrl, copyTitle, copyMarkdown,
    openExternal, showQrCode, assignTo,
    archive, unarchive, restore, remove, openTagManager,
    scanSecurity, scanSecurityBatch,
    trustDomain
  }
}
