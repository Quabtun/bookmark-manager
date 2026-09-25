/**
 * Tauri 2 环境下的 window.api 实现
 *
 * 对外暴露与 Electron preload 完全一致的接口：
 *   window.api.invoke(channel, ...args) -> Promise<any>
 *   window.api.on(channel, cb)          -> () => void  （返回取消订阅函数）
 *
 * 这样业务代码 / Pinia store 一行都不用改。
 *
 * 链路：invoke → Rust 命令 bm_call → 分发表命中则 Rust 就地处理，未命中转发侧车
 *      侧车 send() → Rust emit "bm:event" → 这里分派给 on() 注册的回调
 *
 * 另外承接「宿主反向 RPC」：侧车需要真实窗口的能力（文件对话框等）时，
 * Rust 会 emit "bm:host-request"，这里用 Tauri 插件完成再回传结果。
 */
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { open as dialogOpen, save as dialogSave, message as dialogMessage, ask as dialogAsk } from '@tauri-apps/plugin-dialog'

/** 当前是否运行在 Tauri 外壳里 */
export function isTauri() {
  return typeof window !== 'undefined' && !!window.__TAURI_INTERNALS__
}

// ---------------------------------------------------------------------------
// 宿主能力：把 Electron dialog 选项映射成 Tauri dialog 选项
// ---------------------------------------------------------------------------
function toTauriFilters(filters) {
  if (!Array.isArray(filters)) return undefined
  const list = filters
    .filter((f) => f && Array.isArray(f.extensions))
    .map((f) => ({ name: f.name || '文件', extensions: f.extensions }))
  return list.length ? list : undefined
}

async function handleHostRequest(method, params = {}) {
  if (method === 'dialog.open') {
    const props = Array.isArray(params.properties) ? params.properties : ['openFile']
    const picked = await dialogOpen({
      title: params.title || undefined,
      defaultPath: params.defaultPath || undefined,
      filters: toTauriFilters(params.filters),
      multiple: props.includes('multiSelections'),
      directory: props.includes('openDirectory'),
      recursive: props.includes('openDirectory')
    })
    const filePaths = Array.isArray(picked) ? picked : picked ? [picked] : []
    return { canceled: filePaths.length === 0, filePaths }
  }

  if (method === 'dialog.save') {
    const picked = await dialogSave({
      title: params.title || undefined,
      defaultPath: params.defaultPath || undefined,
      filters: toTauriFilters(params.filters)
    })
    return { canceled: !picked, filePath: picked || '' }
  }

  if (method === 'dialog.message') {
    const buttons = Array.isArray(params.buttons) && params.buttons.length ? params.buttons : ['确定']
    const kind = ['info', 'warning', 'error'].includes(params.type) ? params.type : 'info'
    const text = [params.message, params.detail].filter(Boolean).join('\n\n')
    if (buttons.length > 1) {
      const yes = await dialogAsk(text, { title: params.title || undefined, kind, okLabel: buttons[0], cancelLabel: buttons[buttons.length - 1] })
      return { response: yes ? (params.defaultId ?? 0) : (params.cancelId ?? buttons.length - 1), checkboxChecked: false }
    }
    await dialogMessage(text, { title: params.title || undefined, kind, okLabel: buttons[0] })
    return { response: params.defaultId ?? 0, checkboxChecked: false }
  }

  throw new Error('未实现的宿主能力: ' + method)
}

// ---------------------------------------------------------------------------
// 安装
// ---------------------------------------------------------------------------
export function installTauriApi() {
  if (typeof window === 'undefined') return false

  /** channel -> Set<callback> */
  const listeners = new Map()

  window.api = {
    invoke: (channel, ...args) => invoke('bm_call', { channel, args }),
    on: (channel, cb) => {
      if (typeof cb !== 'function') return () => {}
      let set = listeners.get(channel)
      if (!set) {
        set = new Set()
        listeners.set(channel, set)
      }
      set.add(cb)
      return () => set.delete(cb)
    },
    // 便于排查
    __backend: 'tauri'
  }

  // 主进程事件 → 前端回调
  listen('bm:event', (e) => {
    const { channel, payload } = e.payload || {}
    const set = listeners.get(channel)
    if (!set) return
    for (const cb of [...set]) {
      try {
        cb(payload)
      } catch (err) {
        console.error('[tauriApi] 事件回调异常', channel, err)
      }
    }
  })

  // 侧车反向调用宿主能力
  listen('bm:host-request', async (e) => {
    const { id, method, params } = e.payload || {}
    try {
      const result = await handleHostRequest(method, params)
      await invoke('bm_host_result', { id, result, error: null })
    } catch (err) {
      await invoke('bm_host_result', {
        id,
        result: null,
        error: (err && err.message) || String(err)
      })
    }
  })

  window.__BM_TAURI_API__ = true
  return true
}

// 模块被 import 即自动安装（保证早于 apiFallback 的 localStorage 兜底生效）
if (isTauri()) {
  installTauriApi()
}
