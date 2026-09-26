/**
 * 用纯 Node 模拟 Rust 宿主：监听回环端口 → 启动侧车 → 收发协议帧。
 * 用于在无法启动 GUI 的环境里验证「宿主↔侧车」链路。
 */
import net from 'node:net'
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
// 可传入一个后端根目录来验证「打包后的副本」，例如：
//   node scripts/test-sidecar.mjs src-tauri/resources/backend
const BASE = process.argv[2] ? path.resolve(ROOT, process.argv[2]) : ROOT
const SCRIPT = path.join(BASE, 'sidecar', 'node-host.mjs')
// 优先用副本自带的 node 运行时，完整复现打包后的启动条件
const NODE_BIN = fs.existsSync(path.join(BASE, 'node.exe'))
  ? path.join(BASE, 'node.exe')
  : process.execPath

let child = null
const pending = new Map()
let seq = 0
let sock = null
// 侧车 ready 帧上报的通道清单（与 bm_status.channels 同源），供注册检查使用
let readyChannels = []

const ask = (channel, args = []) =>
  new Promise((resolve) => {
    const id = ++seq
    pending.set(id, resolve)
    sock.write(JSON.stringify({ type: 'req', id, channel, args }) + '\n')
  })

const server = net.createServer((s) => {
  sock = s
  console.log('[host] 侧车已连接')
  let buf = ''
  s.on('data', (d) => {
    buf += d.toString('utf8')
    let nl
    while ((nl = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, nl).trim()
      buf = buf.slice(nl + 1)
      if (!line) continue
      let msg
      try { msg = JSON.parse(line) } catch { console.log('[host] 无法解析:', line.slice(0, 120)); continue }

      if (msg.type === 'ready') {
        readyChannels = msg.channels || []
        console.log('[host] ready ok=%s 通道数=%d', msg.ok, readyChannels.length)
        run()
      } else if (msg.type === 'event') {
        console.log('[host] 事件:', msg.channel)
      } else if (msg.type === 'host') {
        console.log('[host] 宿主能力请求:', msg.method)
        s.write(JSON.stringify({ type: 'host-result', id: msg.id, result: { canceled: true, filePaths: [] } }) + '\n')
      } else if (msg.id !== undefined) {
        const r = pending.get(msg.id)
        if (r) { pending.delete(msg.id); r(msg) }
      }
    }
  })
})

async function run() {
  const show = async (label, channel, args = [], fmt) => {
    const r = await ask(channel, args)
    console.log(`[host] ${label} → ` + (r.ok ? fmt(r.result) : 'ERR: ' + r.error))
  }
  // T05-b：Rust 接管 bm:add / bm:update / bm:updateBatch 后，写盘完成会反向
  // 投递 bm:enrich 给侧车做 favicon 富化。该通道必须已注册，否则每次新增书签
  // 都会在侧车日志里留下一条「未注册的 IPC 通道」（主流程不受影响，但富化全丢）。
  for (const ch of ['bm:enrich']) {
    console.log(`[host] 通道注册检查 ${ch} → ${readyChannels.includes(ch) ? '已注册' : '缺失'}`)
  }
  await show('bm:list', 'bm:list', [], (v) => (Array.isArray(v) ? `${v.length} 条书签` : JSON.stringify(v).slice(0, 120)))
  await show('cat:list', 'cat:list', [], (v) => (Array.isArray(v) ? `${v.length} 个分类` : JSON.stringify(v).slice(0, 120)))
  await show('settings:get', 'settings:get', [], (v) => JSON.stringify(v).slice(0, 160))
  await show('snap:list', 'snap:list', [], (v) => (Array.isArray(v) ? `${v.length} 个快照` : JSON.stringify(v).slice(0, 120)))
  await show('geoip:getDbInfo', 'geoip:getDbInfo', [], (v) => JSON.stringify(v).slice(0, 160))
  await show('preview:cacheSize', 'preview:cacheSize', [], (v) => JSON.stringify(v).slice(0, 80))
  await show('browser:detect', 'browser:detect', [], (v) => JSON.stringify(v).slice(0, 160))
  await show('backup:list', 'backup:list', [], (v) => (Array.isArray(v) ? `${v.length} 个备份` : JSON.stringify(v).slice(0, 120)))
  await show('未知通道', '__no_such_channel__', [], (v) => JSON.stringify(v))
  console.log('[host] 全部完成')
  try { child.kill() } catch {}
  server.close()
  process.exit(0)
}

server.listen(0, '127.0.0.1', () => {
  const port = server.address().port
  console.log('[host] 后端目录: ' + BASE)
  console.log('[host] node: ' + NODE_BIN)
  console.log('[host] 监听 127.0.0.1:' + port)
  child = spawn(NODE_BIN, [SCRIPT], {
    cwd: BASE,
    env: { ...process.env, BM_PORT: String(port) },
    stdio: ['ignore', 'inherit', 'inherit'],
    windowsHide: true
  })
})

setTimeout(() => { console.log('[host] 超时'); process.exit(1) }, 90000)
