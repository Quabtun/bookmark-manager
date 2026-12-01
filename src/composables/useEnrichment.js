/**
 * 统一自动富化管线：
 * 新增 / 导入 / 启动巡检 / 选中秒检 / 视口轻检都走同一条「全维站点巡检」通道。
 * 所有网络动作都在 Rust 后台执行，前端只负责按并发与优先级排队，不阻塞 UI。
 */
import { useSettingsStore } from '../stores/settings.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useJobsStore } from '../stores/jobs.js'
import { useUiStore } from '../stores/ui.js'
import { dueInspectIds } from '../utils/validation.js'
import { applySiteInspection } from '../utils/siteCard.js'

/** 选中 / 视口轻检的会话级冷却（同一书签短时间内不重复请求） */
const INSPECT_COOLDOWN_MS = 10 * 60 * 1000
/** 视口轻检并发上限（远低于全量作业，避免滚动时请求风暴） */
const VIEWPORT_CONCURRENCY = 2

// ---- 模块级单例运行时：所有 BookmarkCard / Inspector 实例共享同一队列 ----
/** 正在请求站点的书签 id（跨组件去重） */
const inspectInflight = new Set()
/** id → 上次轻检完成时间（视口轻检冷却） */
const inspectDone = new Map()
/** id → 上次完整检（含 Geo/WHOIS）完成时间：与轻检冷却分离，点击卡片可升级补齐 */
const fullInspectDone = new Map()
/** 视口轻检队列：只服务当前屏幕附近的未检测卡片 */
const viewportQueue = []
const viewportQueued = new Set()
let viewportActive = 0
/** 运行时代次：切环境 / 切数据目录后，旧的在途请求不得写回任何状态 */
let runtimeEpoch = 0

const isCoolingIn = (map, id, now = Date.now()) => (map.get(id) || 0) + INSPECT_COOLDOWN_MS > now
const cooling = (id, now = Date.now()) => isCoolingIn(inspectDone, id, now)
const fullCooling = (id, now = Date.now()) => isCoolingIn(fullInspectDone, id, now)

/** 切换环境时清空队列与冷却表，避免把上一环境的在途状态带进新环境。 */
export function resetEnrichmentRuntime() {
  runtimeEpoch += 1
  inspectInflight.clear()
  inspectDone.clear()
  fullInspectDone.clear()
  viewportQueue.length = 0
  viewportQueued.clear()
  viewportActive = 0
}

export function useEnrichment() {
  const settings = useSettingsStore()
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const jobs = useJobsStore()

  const allowGeo = () => settings.settings.geoip?.allowOnlineFallback !== false

  /** 对一批未分类书签跑 suggestBatch 并批量落库 */
  async function autoClassifyIds(ids) {
    const list = ids
      .map((id) => bm.getById(id))
      .filter((item) => item && !item.recycled && !item.archived && !item.categoryId && !item.manualSet)
    if (list.length === 0) return 0
    const suggestions = await window.api.invoke('classify:suggestBatch', list)
    if (!Array.isArray(suggestions)) return 0
    const groups = new Map()
    for (const entry of suggestions) {
      const id = entry?.id
      const suggested = entry?.suggested
      if (!id || !suggested || !cats.byId[suggested]) continue
      if (!groups.has(suggested)) groups.set(suggested, [])
      groups.get(suggested).push(id)
    }
    let moved = 0
    for (const [categoryId, groupIds] of groups.entries()) {
      await bm.moveBatchToCategory(groupIds, categoryId, { manual: false })
      moved += groupIds.length
    }
    return moved
  }

  /**
   * 对指定书签提交全维巡检后台作业（替代旧的 favicon/validate/preview/geo 多任务）。
   * @param {string[]} ids
   * @param {{classify?:boolean}} [opts]
   */
  function enrichIds(ids, opts = {}) {
    const unique = [...new Set(ids)].filter(Boolean)
    if (unique.length === 0) return { started: false, count: 0 }
    jobs.create('inspect', { bookmarkIds: unique })
    if (opts.classify && settings.settings.autoClassifyOnAdd !== false) {
      autoClassifyIds(unique).catch((err) => console.warn('[enrich] 自动分类失败', err))
    }
    return { started: true, count: unique.length }
  }

  /** 新增书签后触发（弹窗 / 剪贴板 / 拖拽统一入口） */
  function enrichAfterAdd(bookmark) {
    if (!bookmark?.id) return { started: false, count: 0 }
    if (settings.settings.autoEnrichOnAdd === false) return { started: false, count: 0 }
    return enrichIds([bookmark.id], { classify: !bookmark.categoryId })
  }

  /** 导入完成后触发 */
  function enrichAfterImport(ids) {
    if (settings.settings.autoEnrichOnImport === false) return { started: false, count: 0 }
    return enrichIds(ids, { classify: settings.settings.autoClassifyOnAdd !== false })
  }

  /** 把巡检结果立即合并进内存（事件丢失时的兜底，不等待下一轮 reload）。 */
  function mergeSitePatch(id, patch) {
    const item = bm.getById(id)
    if (!item || !patch || typeof patch !== 'object') return
    const { id: _ignoredId, ok: _ignoredOk, ...rest } = patch
    try {
      const ui = useUiStore()
      if (rest.favicon) ui.clearFavicon(rest.favicon)
      ui.clearPreview(item.url)
    } catch {
      /* ignore */
    }
    applySiteInspection(item, rest)
    if (typeof window !== 'undefined') {
      // 先清缓存再通知：所有 BookmarkFavicon 立即重读新文件
      if (rest.favicon) {
        window.dispatchEvent(
          new CustomEvent('favicon-updated', { detail: { id, favicon: rest.favicon } })
        )
      }
      window.dispatchEvent(
        new CustomEvent('preview-updated', {
          detail: { id, url: item.url, previewHash: patch.previewHash || item.previewHash || '' }
        })
      )
    }
  }

  /**
   * 选中即秒检 / 手动全面刷新。
   * 轻检（视口）与完整检（含 Geo/WHOIS）分别冷却：视口轻检后点击卡片
   * 仍允许升级补拉 Geo/WHOIS，不会被 10 分钟轻检冷却锁死。
   * @param {object} bookmark
   * @param {{force?:boolean, includeWhois?:boolean, includeGeo?:boolean}} [opts]
   * @returns {Promise<object|null>}
   */
  async function inspectBookmark(bookmark, opts = {}) {
    const id = bookmark?.id
    const url = bookmark?.url
    if (!id || !url) return null
    const force = opts.force === true
    const includeWhois = opts.includeWhois !== false
    const includeGeo = opts.includeGeo !== false
    const full = includeWhois || includeGeo
    if (inspectInflight.has(id)) return null
    if (!force && (full ? fullCooling(id) : cooling(id))) return null
    const epoch = runtimeEpoch
    inspectInflight.add(id)
    try {
      const result = await window.api.invoke('site:inspect', url, id, {
        includeWhois,
        includeGeo,
        force
      })
      // 环境 / 数据目录已切换：丢弃旧环境的在途结果
      if (epoch !== runtimeEpoch) return null
      if (result?.error) {
        window.$toast?.(`站点检测失败: ${result.error}`, 'warn')
        return null
      }
      if (result) mergeSitePatch(id, result)
      return result
    } catch (err) {
      if (epoch !== runtimeEpoch) return null
      console.warn('[inspect] 站点检测失败', err)
      return null
    } finally {
      if (epoch === runtimeEpoch) {
        inspectInflight.delete(id)
        const now = Date.now()
        inspectDone.set(id, now)
        if (full) fullInspectDone.set(id, now)
      }
    }
  }

  function pumpViewportQueue() {
    while (viewportActive < VIEWPORT_CONCURRENCY && viewportQueue.length > 0) {
      const entry = viewportQueue.shift()
      viewportQueued.delete(entry.id)
      // 队列等待期间可能已被选中秒检 / 作业补齐，重新取最新状态再决定
      const latest = bm.getById(entry.id) || entry.bookmark
      if (!latest || latest.recycled || latest.archived) continue
      if (latest.status && latest.status !== 'unknown' && latest.siteInfo) continue
      if (['local_ok', 'local_offline', 'proxy_required'].includes(latest.status || '')) continue
      const epoch = runtimeEpoch
      viewportActive += 1
      inspectBookmark(latest, { includeWhois: false, includeGeo: false })
        .catch(() => null)
        .finally(() => {
          // 旧环境的在途请求不得回写 active 计数，否则队列并发会漂移
          if (epoch !== runtimeEpoch) return
          viewportActive -= 1
          pumpViewportQueue()
        })
    }
  }

  /**
   * 卡片进入视口附近的轻量补全：仅未检测 / 缺画像的书签入队，
   * 低并发、可取消，滚出视口的尚未派发项会被移除。
   * @returns {boolean} 真正入队或正在请求返回 true；因冷却 / 已有画像跳过返回 false
   */
  function queueViewportInspect(bookmark) {
    const id = bookmark?.id
    if (!id || bookmark.recycled || bookmark.archived) return false
    if (bookmark.status && bookmark.status !== 'unknown' && bookmark.siteInfo) return false
    // 本地 / 内网服务与需代理站点已有明确结论：
    // 后台反复探测只会空打本地端口或直连重试，刷新交给用户显式点击。
    if (['local_ok', 'local_offline', 'proxy_required'].includes(bookmark.status || '')) return false
    if (
      settings.settings.autoInspectOnStartup === false &&
      settings.settings.autoInspectOnSelect === false
    ) {
      return false
    }
    if (inspectInflight.has(id)) return true
    if (cooling(id) || viewportQueued.has(id)) return false
    viewportQueued.add(id)
    viewportQueue.push({ id, bookmark })
    pumpViewportQueue()
    return true
  }

  /** 卡片离开视口：撤销尚未派发的轻检请求。 */
  function cancelViewportInspect(id) {
    if (!id || !viewportQueued.delete(id)) return
    const index = viewportQueue.findIndex((entry) => entry.id === id)
    if (index >= 0) viewportQueue.splice(index, 1)
  }

  /**
   * 启动 / 切环境后的自动补齐：
   * 扫描「从未检测、缺站点画像、缺富化时间或超过 intervalDays」的书签，
   * 提交统一 inspect 后台作业；已有同类作业在跑时跳过，避免重复。
   * @returns {Promise<number>} 提交条数
   */
  async function autoInspectDue() {
    const s = settings.settings || {}
    // 新键缺失时才回退旧的 autoValidate.onStartup（兼容旧配置）
    const enabled =
      s.autoInspectOnStartup === undefined
        ? s.autoValidate?.onStartup === true
        : s.autoInspectOnStartup !== false
    if (!enabled) return 0
    // 首屏缓存可能只有 60 条：确保拿到全量再决定哪些过期
    if (bm.bootstrapped) await bm.reload()
    const days = Number(s.autoValidate?.intervalDays) || 7
    const securityEnabled = s.security?.enabled !== false
    const ids = dueInspectIds(bm.bookmarks, days, Date.now(), securityEnabled)
    if (ids.length === 0) return 0
    const running = jobs.jobs.some(
      (job) => job.kind === 'inspect' && ['running', 'paused'].includes(job.status)
    )
    if (running) return 0
    await jobs.create('inspect', { bookmarkIds: ids })
    return ids.length
  }

  return {
    enrichIds,
    enrichAfterAdd,
    enrichAfterImport,
    autoInspectDue,
    inspectBookmark,
    queueViewportInspect,
    cancelViewportInspect,
    resetEnrichmentRuntime,
    autoClassifyIds
  }
}
