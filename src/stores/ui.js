import { defineStore } from 'pinia'
import { ref } from 'vue'
import { useSettingsStore } from './settings.js'

const CACHE_LIMIT = 200

/** 预览生成并发上限（视口优先队列；避免滚动时请求风暴） */
const PREVIEW_CONCURRENCY = 4
/** 未命中预览的短时冷却（5 分钟），而不是永久负缓存 */
const PREVIEW_COOLDOWN_MS = 5 * 60 * 1000

/** 写入并维持 LRU 上限（Map 按插入顺序淘汰最旧项） */
function setCapped(map, key, value) {
  if (map.has(key)) map.delete(key)
  map.set(key, value)
  while (map.size > CACHE_LIMIT) {
    const oldest = map.keys().next().value
    map.delete(oldest)
  }
}

export const useUiStore = defineStore('ui', () => {
  const faviconCache = ref(new Map())
  const previewCache = ref(new Map())
  /** url → 冷却截止时间（短时负缓存） */
  const previewCooldown = new Map()
  /** url → 进行中的生成 Promise（防重复提交） */
  const previewInflight = new Map()
  /** 预览生成队列（最多 4 个并发，按优先级 + 入队顺序） */
  const previewQueue = []
  let previewActive = 0
  let previewSeq = 0

  async function getFavicon(fileName) {
    if (!fileName) return null
    if (faviconCache.value.has(fileName)) return faviconCache.value.get(fileName)
    const dataUrl = await window.api.invoke('favicon:path', fileName)
    setCapped(faviconCache.value, fileName, dataUrl)
    return dataUrl
  }

  function clearFavicon(fileName) {
    if (fileName) faviconCache.value.delete(fileName)
    else faviconCache.value.clear()
  }

  async function getPreview(url) {
    if (previewCache.value.has(url)) return previewCache.value.get(url)
    const preview = await window.api.invoke('preview:get', url)
    let imageDataUrl = null
    if (preview && preview.image) imageDataUrl = await window.api.invoke('preview:image', url)
    const entry = { preview, imageDataUrl }
    // 只缓存成功结果：未命中不写永久 null，交给 ensurePreview 的短时冷却
    if (preview) setCapped(previewCache.value, url, entry)
    else previewCache.value.delete(url)
    return entry
  }

  /**
   * 预览生成队列：并发 4，优先级高的先派发（视口内的卡片优先）。
   * @param {Function} task
   * @param {{url?:string, priority?:number}} [meta]
   */
  function enqueuePreview(task, meta = {}) {
    return new Promise((resolve, reject) => {
      previewQueue.push({
        task,
        resolve,
        reject,
        url: meta.url || '',
        priority: Number(meta.priority) || 0,
        seq: ++previewSeq
      })
      previewQueue.sort((a, b) => b.priority - a.priority || a.seq - b.seq)
      pumpPreviewQueue()
    })
  }

  /** 卡片滚出视口：尚未派发的队列项直接移出，名额让给当前可见书签。 */
  function cancelQueued(url) {
    if (!url) return 0
    let removed = 0
    for (let i = previewQueue.length - 1; i >= 0; i -= 1) {
      if (previewQueue[i].url !== url) continue
      const [entry] = previewQueue.splice(i, 1)
      entry.resolve(null)
      removed += 1
    }
    if (removed > 0) previewInflight.delete(url)
    return removed
  }

  function pumpPreviewQueue() {
    while (previewActive < PREVIEW_CONCURRENCY && previewQueue.length > 0) {
      const job = previewQueue.shift()
      previewActive += 1
      Promise.resolve()
        .then(() => job.task())
        .then(job.resolve, job.reject)
        .finally(() => {
          previewActive -= 1
          pumpPreviewQueue()
        })
    }
  }

  /**
   * 按需预览：先读缓存；未命中且允许时在后台排队生成。
   * 未命中只做 5 分钟内存冷却，绝不再永久写 `{ preview: null }`；
   * 生成成功后由 `bm:preview-updated` 事件驱动卡片刷新。
   * @param {string} url
   * @param {{generateIfMissing?:boolean, bookmarkId?:string, priority?:number}} [opts]
   */
  async function ensurePreview(url, opts = {}) {
    if (!url) return { preview: null, imageDataUrl: null }
    if (previewCache.value.has(url)) return previewCache.value.get(url)
    const cached = await getPreview(url)
    if (cached?.preview) return cached

    const now = Date.now()
    if ((previewCooldown.get(url) || 0) > now) return cached
    let autoPreview = true
    try {
      autoPreview = useSettingsStore().settings.autoPreview !== false
    } catch {
      /* Pinia 尚未初始化时按开启处理 */
    }
    if (!autoPreview || opts.generateIfMissing === false) {
      previewCooldown.set(url, now + PREVIEW_COOLDOWN_MS)
      return cached
    }
    if (previewInflight.has(url)) return cached

    const job = enqueuePreview(
      async () => {
        try {
          // 透传 bookmarkId：后端生成预览时同步回填摘要 / 站点画像
          await window.api.invoke('preview:generate', url, opts.bookmarkId || '')
        } catch {
          /* 生成失败走冷却，稍后可重试 */
        }
        previewCache.value.delete(url)
        const fresh = await getPreview(url)
        if (fresh?.preview) {
          previewCooldown.delete(url)
          // 通知已挂载卡片（后端作业另有 bm:preview-updated 事件）
          if (typeof window !== 'undefined') {
            window.dispatchEvent(
              new CustomEvent('preview-updated', {
                detail: { url, previewHash: fresh.preview.hash || '' }
              })
            )
          }
        } else {
          previewCooldown.set(url, Date.now() + PREVIEW_COOLDOWN_MS)
        }
        return fresh
      },
      { url, priority: opts.priority }
    )
      .catch(() => null)
      .finally(() => previewInflight.delete(url))
    previewInflight.set(url, job)
    // 不阻塞调用方：本次先返回负缓存，事件到达后卡片自行刷新
    return cached
  }

  function clearPreview(url) {
    if (url) {
      previewCache.value.delete(url)
      previewCooldown.delete(url)
    } else {
      previewCache.value.clear()
      previewCooldown.clear()
    }
  }

  return {
    faviconCache, previewCache,
    getFavicon, clearFavicon, getPreview, ensurePreview, clearPreview, cancelQueued
  }
})
