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
      if (channel === 'settings:get') return { theme: 'light', previewCacheLimitMB: 200, organizer: null }
      return {}
    },
    on: noop
  }
}

const app = createApp(App)
app.use(createPinia())
app.use(router)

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
    box.innerHTML = `<b>Vue error @ ${info}</b><br>` + (err && (err.stack || err.message || String(err))).toString().replace(/</g, '&lt;')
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
