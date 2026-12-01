import { defineStore } from 'pinia'
import { computed, reactive, ref } from 'vue'
import { useBookmarksStore } from './bookmarks.js'
import { useUiStore } from './ui.js'

const KIND_LABEL = {
  favicon: '抓取图标',
  preview: '抓取预览',
  validate: '批量体检',
  geo: '解析位置',
  whois: '查询 WHOIS',
  inspect: '全维站点体检',
  security: '站点安全扫描',
  diagnose: '联网深度诊断'
}

const FINISHED = ['completed', 'canceled', 'failed']

function labelOf(kind) {
  return KIND_LABEL[kind] || kind || '后台任务'
}

/**
 * 后台作业状态（前端侧）。
 *
 * 数据来源：
 * - 初始化时 `job:list` 拉取最近 30 个任务（含上次进程遗留的 paused）；
 * - 运行中通过 `job:update` / `job:log` 事件增量更新；
 * - 所有控制动作走 `job:pause|resume|cancel|clear`。
 */
export const useJobsStore = defineStore('jobs', () => {
  const jobs = ref([])
  const logs = reactive({})
  const expanded = ref(false)
  const hidden = ref(false)
  /** 最近创建的任务 id：JobStatusBar 依赖它把焦点切到新任务 */
  const lastCreatedId = ref('')

  let inited = false
  const offs = []

  function upsert(job) {
    if (!job || !job.id) return
    const index = jobs.value.findIndex((item) => item.id === job.id)
    if (index === -1) jobs.value = [job, ...jobs.value]
    else jobs.value[index] = { ...jobs.value[index], ...job }
  }

  async function init() {
    if (inited) return
    if (!window.api?.on) return
    inited = true

    offs.push(window.api.on('job:update', upsert))
    offs.push(
      window.api.on('job:log', (entry) => {
        if (!entry?.jobId) return
        const list = logs[entry.jobId] || (logs[entry.jobId] = [])
        list.push(entry)
        if (list.length > 300) list.splice(0, list.length - 300)
      })
    )
    offs.push(
      window.api.on('job:finished', (job) => {
        upsert(job)
        if (job.status === 'completed') {
          window.$toast?.(`${labelOf(job.kind)}完成`, 'success')
          // 后台任务会改写书签字段（图标/预览/体检/位置），完成后必须刷新前端状态
          refreshAfterJob(job.kind)
        } else if (job.status === 'canceled') {
          window.$toast?.(`${labelOf(job.kind)}已取消`, 'info')
        }
      })
    )

    await load()
  }

  /**
   * 任务完成后刷新受影响的缓存：
   * - favicon 任务会重写图标文件 → 清空 favicon 内存缓存；
   * - preview 任务会重写预览图 → 清空 preview 缓存；
   * - 所有已完成任务都可能更新书签行（status/geo/icon 字段）→ 全量重载。
   */
  function refreshAfterJob(kind) {
    try {
      const ui = useUiStore()
      if (kind === 'favicon') ui.clearFavicon()
      else if (kind === 'preview') ui.clearPreview()
      else if (kind === 'inspect') {
        // 巡检会同时改写图标、封面与站点画像
        ui.clearFavicon()
        ui.clearPreview()
      }
    } catch {
      /* store 尚未初始化时忽略缓存清理 */
    }
    useBookmarksStore()
      .reload()
      .catch((err) => console.warn('[jobs] 任务完成后刷新书签失败', err))
  }

  async function load() {
    try {
      const list = await window.api.invoke('job:list')
      if (Array.isArray(list)) jobs.value = list
    } catch {
      /* 首次启动无任务表或后端忙碌时忽略 */
    }
    return jobs.value
  }

  const activeJobs = computed(() =>
    jobs.value.filter((job) => ['pending', 'running', 'paused'].includes(job.status))
  )

  const primary = computed(() => activeJobs.value[0] || jobs.value[0] || null)

  const percent = computed(() => {
    if (!primary.value) return 0
    return Math.min(100, Math.max(0, Number(primary.value.percent) || 0))
  })

  const primaryLabel = computed(() => (primary.value ? labelOf(primary.value.kind) : ''))
  const primaryLogs = computed(() => (primary.value ? logs[primary.value.id] || [] : []))

  async function create(kind, options = {}) {
    // 事件订阅必须先就绪：否则创建早期进度 / 完成事件会丢失，界面看起来毫无反应
    if (!inited) await init()
    const result = await window.api.invoke('job:create', { kind, ...options })
    if (result?.error) {
      window.$toast?.(`任务创建失败: ${result.error}`, 'error')
      return null
    }
    upsert(result)
    // 新任务必须可见：用户可能之前手动隐藏过状态栏
    hidden.value = false
    lastCreatedId.value = result?.id || ''
    return result
  }

  async function control(channel, id) {
    if (!id) return null
    const result = await window.api.invoke(channel, id)
    if (result?.error) {
      window.$toast?.(result.error, 'error')
      return null
    }
    upsert(result)
    return result
  }

  function pause(id) {
    return control('job:pause', id)
  }

  async function resume(id) {
    // 事件订阅必须先就绪：否则续跑的进度事件全丢，状态栏会停在旧进度
    if (!inited) await init()
    return control('job:resume', id)
  }

  function cancel(id) {
    return control('job:cancel', id)
  }

  async function clearFinished() {
    const result = await window.api.invoke('job:clear')
    if (result?.error) {
      window.$toast?.(result.error, 'error')
      return
    }
    jobs.value = jobs.value.filter((job) => !FINISHED.includes(job.status))
    // 已移除任务的日志一并清空，避免 logs 无限累积
    for (const id of Object.keys(logs)) {
      if (!jobs.value.some((job) => job.id === id)) delete logs[id]
    }
  }

  /** 内存中没有日志（如重启后）时从 SQLite 拉取持久化日志 */
  async function ensureLogs(id) {
    if (!id) return []
    const cached = logs[id]
    if (cached?.length) return cached
    try {
      const list = await window.api.invoke('job:logs', id)
      if (Array.isArray(list) && list.length) logs[id] = list
    } catch {
      /* 浏览器演示模式没有该通道 */
    }
    return logs[id] || []
  }

  function dispose() {
    offs.forEach((off) => {
      try {
        off()
      } catch {
        /* ignore */
      }
    })
    offs.length = 0
    for (const id of Object.keys(logs)) delete logs[id]
    inited = false
  }

  return {
    jobs,
    logs,
    expanded,
    hidden,
    lastCreatedId,
    activeJobs,
    primary,
    percent,
    primaryLabel,
    primaryLogs,
    init,
    load,
    create,
    pause,
    resume,
    cancel,
    clearFinished,
    ensureLogs,
    labelOf,
    dispose
  }
})
