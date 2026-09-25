/**
 * 导出侧车真实注册的全部 IPC 通道（运行时权威数据，非静态猜测）。
 *
 * 用法：
 *   node scripts/dump-channels.mjs [后端目录] [-o 输出文件]
 */
import net from 'node:net'
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

const args = process.argv.slice(2)
let base = ROOT
let out = null
for (let i = 0; i < args.length; i++) {
  if (args[i] === '-o') out = args[++i]
  else base = path.resolve(ROOT, args[i])
}

const SCRIPT = path.join(base, 'sidecar', 'node-host.mjs')
const NODE_BIN = fs.existsSync(path.join(base, 'node.exe')) ? path.join(base, 'node.exe') : process.execPath

let child = null
const server = net.createServer((sock) => {
  let buf = ''
  sock.on('data', (d) => {
    buf += d.toString('utf8')
    let nl
    while ((nl = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, nl).trim()
      buf = buf.slice(nl + 1)
      if (!line) continue
      let msg
      try {
        msg = JSON.parse(line)
      } catch {
        continue
      }
      if (msg.type === 'ready') {
        const channels = (msg.channels || []).slice().sort()
        const text = channels.join('\n')
        if (out) {
          fs.writeFileSync(out, text + '\n', 'utf8')
          console.log(`已写入 ${channels.length} 个通道 → ${out}`)
        } else {
          console.log(text)
          console.log(`\n共 ${channels.length} 个通道`)
        }
        try {
          child.kill()
        } catch {}
        server.close()
        process.exit(0)
      }
    }
  })
})

server.listen(0, '127.0.0.1', () => {
  const port = server.address().port
  child = spawn(NODE_BIN, [SCRIPT], {
    cwd: base,
    env: { ...process.env, BM_PORT: String(port) },
    stdio: ['ignore', 'ignore', 'inherit'],
    windowsHide: true
  })
})

setTimeout(() => {
  console.error('超时：未收到 ready 帧')
  process.exit(1)
}, 60000)
