// 必须首行：Tauri 2 外壳下安装 window.api（invoke/on）真 IPC 桥接。
// ES import 按书写顺序求值，放在最前才能保证早于 apiFallback 的演示兜底生效。
import './utils/tauriApi.js'
// 浏览器演示模式的 localStorage 版 window.api 兜底（非 Tauri 环境才会激活）。
import './utils/apiFallback.js'
import { createApp } from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import router from './router.js'
import './style.css'

// 浏览器环境兜底：mock window.api，避免 pinia store 初始化时因 undefined 报错
if (typeof window !== 'undefined' && !window.api) {
  const noop = () => () => {}
  window.api = {
    invoke: async (channel) => {
      // 给常见的 list 查询返回空数组，避免 store 计算属性 .filter 报错
      if (channel === 'bm:list') return []
      if (channel === 'cat:list') return []
      if (channel === 'settings:get') return { theme: 'light', previewCacheLimitMB: 200 }
      return {}
    },
    on: noop
  }
}

const app = createApp(App)
app.use(createPinia())
app.use(router)

// 冷启动指标：timeOrigin = WebView 导航开始的 epoch 毫秒。
// 与 Rust 侧记录的进程启动时刻相减，即可得到「进程启动 → 导航 → 挂载」的端到端耗时。
const bootNavStart = (typeof performance !== 'undefined' && performance.timeOrigin)
  ? performance.timeOrigin
  : Date.now() - (typeof performance !== 'undefined' ? performance.now() : 0)

// 全局错误收集器：把 Vue 渲染错误直接显示到页面上，方便排查空白
app.config.errorHandler = (err, instance, info) => {
  // 浏览器演示模式下未实现的 IPC 通道会拒绝为 NOT_IMPLEMENTED_IN_WEB，
  // apiFallback 已用 toast 提示过，这里不再弹红色错误横幅。
  if (err && typeof err.message === 'string' && err.message.startsWith('NOT_IMPLEMENTED_IN_WEB:')) {
    console.warn('[Vue error] 演示模式未实现通道：', err.message.slice('NOT_IMPLEMENTED_IN_WEB:'.length))
    return
  }
  console.error('[Vue error]', info, err)
  const root = document.getElementById('app')
  if (root) {
    const box = document.createElement('div')
    box.style.cssText = 'position:fixed;top:0;left:0;right:0;z-index:99999;background:#fee;border:2px solid #c00;color:#600;font:12px/1.5 monospace;padding:8px 12px;max-height:50vh;overflow:auto;'
    const title = document.createElement('b')
    title.textContent = `Vue error @ ${info}`
    const detail = document.createElement('pre')
    detail.style.cssText = 'margin:4px 0 0;white-space:pre-wrap;word-break:break-word;'
    detail.textContent = (err && (err.stack || err.message || String(err))).toString()
    box.appendChild(title)
    box.appendChild(document.createElement('br'))
    box.appendChild(detail)
    root.appendChild(box)
  }
}
window.addEventListener('error', (e) => {
  console.error('[window error]', e.error || e.message)
})
window.addEventListener('unhandledrejection', (e) => {
  console.error('[unhandledrejection]', e.reason)
})

app.mount('#app')
// 同步记录挂载完成的时刻（不受后续空闲调度影响）
const mountAt = typeof performance !== 'undefined' ? performance.now() : 0

// 首帧可见时刻（骨架屏）：Performance API 的 paint 条目，相对导航开始
function readFirstPaint() {
  try {
    const entries = performance.getEntriesByType('paint')
    const fcp = entries.find((e) => e.name === 'first-contentful-paint')
    const fp = entries.find((e) => e.name === 'first-paint')
    return (fcp || fp) ? (fcp || fp).startTime : null
  } catch {
    return null
  }
}

// 首帧已挂载后再上报，绝不占用冷启动关键路径。
// 放到空闲期读取 paint 条目，确保 first-paint 已经产生。
function reportBoot() {
  if (typeof performance === 'undefined' || !window.api || typeof window.api.invoke !== 'function') return
  window.api.invoke('boot:report', {
    navStartMs: bootNavStart,
    mountMs: mountAt,
    firstPaintMs: readFirstPaint()
  }).catch(() => {})
}

if (typeof window.requestIdleCallback === 'function') {
  window.requestIdleCallback(reportBoot, { timeout: 500 })
} else {
  queueMicrotask(reportBoot)
}
