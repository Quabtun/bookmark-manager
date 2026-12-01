/**
 * Tauri 2 环境下的 window.api 实现（纯原生后端）
 *
 * 对外仍暴露与旧 preload 一致的接口，业务代码零改动：
 *   window.api.invoke(channel, ...args) -> Promise<any>
 *   window.api.on(channel, cb)          -> () => void
 *
 * 链路：invoke → Rust 命令 bm_call → 通道分发表 → SQLite
 *       Rust emit "bm:event" → 这里按 channel 分派给 on() 的回调
 *
 * 新增：invokeTyped(command, args) 直连强类型命令
 *       （get_bookmarks_paged / upsert_bookmark / batch_move_category / query_fts）。
 */
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

/** 当前是否运行在 Tauri 外壳里 */
export function isTauri() {
  return typeof window !== 'undefined' && !!window.__TAURI_INTERNALS__
}

/** 防止热重载 / 多次 import 造成重复安装与重复事件订阅 */
let installed = false

export function installTauriApi() {
  if (typeof window === 'undefined') return false
  if (installed || window.__BM_TAURI_API__) return true
  installed = true

  /** channel -> Set<callback> */
  const listeners = new Map()

  window.api = {
    invoke: (channel, ...args) => invoke('bm_call', { channel, args }),
    invokeTyped: (command, args) => invoke(command, args || {}),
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
    __backend: 'tauri-native'
  }

  // Rust 后台事件 → 前端回调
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
  }).catch((err) => console.error('[tauriApi] 事件订阅失败', err))

  window.__BM_TAURI_API__ = true
  return true
}

// 模块被 import 即自动安装（保证早于 apiFallback 的 localStorage 兜底生效）
if (isTauri()) {
  installTauriApi()
}
