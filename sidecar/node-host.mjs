/**
 * Tauri 侧车：Node 版主进程宿主
 *
 * 协议（换行分隔 JSON）：
 *   宿主 → 侧车
 *     { "type":"req", "id":1, "channel":"bm:list", "args":[...] }
 *     { "type":"host-result", "id":7, "result":{...} }
 *     { "type":"host-result", "id":7, "error":"..." }
 *   侧车 → 宿主
 *     { "type":"ready", "channels":[...] }
 *     { "type":"event", "channel":"validate:progress", "payload":{...} }
 *     { "type":"host", "id":7, "method":"dialog.open", "params":{...} }
 *     { "id":1, "ok":true, "result":{...} } / { "id":1, "ok":false, "error":"..." }
 *
 * 传输层：
 *   默认 TCP 回环（环境变量 BM_PORT 指定端口，由 Rust 宿主监听、侧车连回）。
 *   未设置 BM_PORT 时退回 stdin/stdout，方便命令行单独调试。
 *   stdout 严格只承载协议帧：console.log 等全部重定向到 stderr。
 */
import path from 'node:path'
import readline from 'node:readline'
import { createRequire, register } from 'node:module'
import { fileURLToPath } from 'node:url'

// 必须在加载 electron/main/*.js 之前注册解析钩子（把 'electron' 指向垫片）。
// 放在本模块体内、动态 import 之前即可生效，不需要外部 --import 参数。
register('./loader.mjs', import.meta.url)

const HERE = path.dirname(fileURLToPath(import.meta.url))
const PROJECT_ROOT = path.resolve(HERE, '..')

// ---------------------------------------------------------------------------
// 0. stdout 独占协议通道
// ---------------------------------------------------------------------------
const stderrWrite = (s) => { try { process.stderr.write(s) } catch { /* ignore */ } }
const fmt = (a) => a.map((x) => (typeof x === 'string' ? x : (() => { try { return JSON.stringify(x) } catch { return String(x) } })())).join(' ')
for (const k of ['log', 'info', 'debug', 'warn', 'trace', 'dir', 'table']) {
  if (typeof console[k] === 'function') console[k] = (...a) => stderrWrite(fmt(a) + '\n')
}

// electron/main/plugins.js 在 ESM 里用了 require('./store.js')，补上 CJS require
if (typeof globalThis.require !== 'function') {
  globalThis.require = createRequire(path.join(PROJECT_ROOT, 'sidecar', 'noop.cjs'))
}

// ---------------------------------------------------------------------------
// 1. 传输层
// ---------------------------------------------------------------------------
let input = process.stdin
let output = process.stdout

if (process.env.BM_PORT) {
  const net = await import('node:net')
  const port = Number(process.env.BM_PORT)
  const sock = net.createConnection({ port, host: '127.0.0.1' })
  await new Promise((resolve, reject) => {
    sock.once('connect', resolve)
    sock.once('error', reject)
  })
  sock.setNoDelay(true)
  sock.on('close', () => process.exit(0))
  input = sock
  output = sock
  stderrWrite(`[node-host] 已连接宿主 127.0.0.1:${port}\n`)
}

function out(obj) {
  try { output.write(JSON.stringify(obj) + '\n') } catch { /* ignore */ }
}

globalThis.__BM_EMIT__ = (channel, payload) => out({ type: 'event', channel, payload })

let hostSeq = 0
const hostPending = new Map()
globalThis.__BM_HOST__ = (method, params = {}) => new Promise((resolve, reject) => {
  const id = ++hostSeq
  hostPending.set(id, { resolve, reject })
  out({ type: 'host', id, method, params })
})

// ---------------------------------------------------------------------------
// 2. 加载真实主进程逻辑（零改动复用全部 IPC 通道）
// ---------------------------------------------------------------------------
let HANDLERS = new Map()
let bootError = null

try {
  const shim = await import('./electron-shim.mjs')
  const ipc = await import('../electron/main/ipc.js')

  // ipc.js 的 send() 通过 getMainWindow().webContents.send() 推事件，
  // 这里塞一个垫片窗口，事件即可回流到前端。
  ipc.setMainWindow(new shim.BrowserWindow({ title: 'bookmark-manager' }))

  ipc.registerIpc()

  // 补注册不在 ipc.js 里、而在窗口模块内联注册的通道
  try {
    const uw = await import('../electron/main/updater-window.js')
    uw.registerUpdaterWindowIpc()
  } catch (e) {
    stderrWrite('[node-host] updater-window 通道注册失败（可忽略）: ' + e.message + '\n')
  }

  // lock:check 原本由 index.js 在创建锁屏窗口时内联注册。
  // Tauri 阶段一没有独立锁屏窗口，这里给等价实现：密码正确即解锁。
  try {
    const lockscreen = await import('../electron/main/lockscreen.js')
    const { loadSettings } = await import('../electron/main/store.js')
    shim.ipcMain.handle('lock:check', async (_e, input) => {
      const s = loadSettings() || {}
      if (!s.lockEnabled || !s.lockPassword) return { ok: true }
      return { ok: lockscreen.checkPassword(String(input || ''), s.lockPassword) }
    })
  } catch (e) {
    stderrWrite('[node-host] lock:check 注册失败（可忽略）: ' + e.message + '\n')
  }

  HANDLERS = shim.getHandlers()
} catch (e) {
  bootError = e
  stderrWrite('[node-host] 主进程模块加载失败: ' + (e && e.stack ? e.stack : e) + '\n')
}

const EVT = { sender: { send: (ch, p) => globalThis.__BM_EMIT__(ch, p) }, senderId: 0, ports: [] }

// ---------------------------------------------------------------------------
// 3. 请求分发（必须在 registerIpc 之后挂载，保证 handler 已就绪）
// ---------------------------------------------------------------------------
const rl = readline.createInterface({ input, crlfDelay: Infinity, terminal: false })

rl.on('line', (line) => {
  const text = String(line || '').trim()
  if (!text) return
  let msg
  try { msg = JSON.parse(text) } catch { return }

  // 宿主能力回调
  if (msg.type === 'host-result') {
    const p = hostPending.get(msg.id)
    if (!p) return
    hostPending.delete(msg.id)
    if (msg.error) p.reject(new Error(msg.error))
    else p.resolve(msg.result)
    return
  }

  if (msg.type !== 'req') return

  const fn = HANDLERS.get(msg.channel)
  if (!fn) {
    out({ id: msg.id, ok: false, error: bootError ? ('侧车启动失败: ' + bootError.message) : ('未注册的 IPC 通道: ' + msg.channel) })
    return
  }

  Promise.resolve()
    .then(() => fn(EVT, ...(Array.isArray(msg.args) ? msg.args : [])))
    .then((result) => { out({ id: msg.id, ok: true, result: result === undefined ? null : result }) })
    .catch((e) => { out({ id: msg.id, ok: false, error: (e && e.message) || String(e) }) })
})

out({
  type: 'ready',
  ok: !bootError,
  channels: [...HANDLERS.keys()],
  userData: process.env.BM_USER_DATA || null,
  error: bootError ? bootError.message : null
})

process.on('uncaughtException', (e) => stderrWrite('[node-host] uncaughtException: ' + (e && e.stack) + '\n'))
process.on('unhandledRejection', (e) => stderrWrite('[node-host] unhandledRejection: ' + (e && e.stack) + '\n'))
process.on('SIGTERM', () => process.exit(0))
process.on('SIGINT', () => process.exit(0))
