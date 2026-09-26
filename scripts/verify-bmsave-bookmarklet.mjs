/**
 * 验证「bm:save 放宽校验」这条修复真的生效 —— 用**真实数据**跑，不是夹具。
 *
 * 背景（两个真实缺陷，都已被同一处修复解决）：
 *   1. 用户书签库里有 1 条 javascript: 书签小工具（浏览器导入进来的）。
 *      bm:save 原本对列表**每一条**做 isValidHttpUrl 校验 → 一条不过整批不写盘。
 *   2. 调用方 persistAll()（src/stores/bookmarks.js）吞掉返回值 → 看起来成功。
 *      后果：批量校验（useValidation.js）的结果从来没存进去过，弹窗却提示成功。
 *
 * 修复：bm:save 的 URL 校验只针对**新增**条目，已存在的条目放行。
 *
 * 本脚本要证明三件事：
 *   A. 整份真实列表（含那条 javascript: 书签）现在能存进去，且落盘 996 条不丢
 *   B. **新增**一条 javascript: 书签仍然被拒绝（护栏没被拆掉）
 *   C. 新增一条合法 http 书签正常接受
 *
 * 安全：所有写操作都在 os.tmpdir() 下的临时目录里；settings.json 的 dataDir
 * 会被改写成指向副本自身（否则侧车 store.js 会 reloadPaths 回真实目录 —— 这正是
 * 「verify-t05c 首次运行覆盖真实数据」那次事故的逃逸路径）。
 * 另外对真实数据目录做 sha256 前后快照，任何变化立即报错。
 */

import net from 'node:net'
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import crypto from 'node:crypto'
import { fileURLToPath } from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const REAL_DIR = path.join(process.env.APPDATA || '', 'bookmark-manager')
const WATCH = ['bookmarks.json', 'categories.json', 'settings.json', 'snapshots.json']

function sha(file) {
  try {
    return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex')
  } catch {
    return null
  }
}

// ---- 0. 真实数据目录 sha256 快照（机制无关的兜底）----
const before = {}
for (const f of WATCH) before[f] = sha(path.join(REAL_DIR, f))
console.log('[快照] 真实数据目录 sha256 已记录：')
for (const f of WATCH) console.log('   ', f, '=', (before[f] || '(缺失)').slice(0, 16) + '…')

function assertRealDataUntouched() {
  let bad = false
  for (const f of WATCH) {
    const now = sha(path.join(REAL_DIR, f))
    if (now !== before[f]) {
      console.error(`\n🔴 真实数据被改动：${f}\n   前: ${before[f]}\n   后: ${now}`)
      bad = true
    }
  }
  if (bad) {
    console.error('\n立即停止。真实数据已被污染，请从备份恢复。')
    process.exit(1)
  }
  console.log('[快照] ✓ 真实数据目录全程未被改动')
}

if (!fs.existsSync(path.join(REAL_DIR, 'bookmarks.json'))) {
  console.error('找不到真实数据目录：' + REAL_DIR)
  process.exit(1)
}

// ---- 1. 建临时副本，并中和 dataDir ----
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), 'bm-bmsave-'))
for (const f of ['bookmarks.json', 'categories.json', 'settings.json']) {
  fs.copyFileSync(path.join(REAL_DIR, f), path.join(TMP, f))
}
const settingsPath = path.join(TMP, 'settings.json')
const settings = JSON.parse(fs.readFileSync(settingsPath, 'utf8'))
const origDataDir = settings.dataDir
settings.dataDir = TMP // ★ 中和逃逸路径
fs.writeFileSync(settingsPath, JSON.stringify(settings, null, 2))
if (JSON.parse(fs.readFileSync(settingsPath, 'utf8')).dataDir !== TMP) {
  console.error('dataDir 中和失败')
  process.exit(1)
}
console.log(`[夹具] 临时目录 ${TMP}`)
console.log(`[夹具] settings.dataDir 原值 ${JSON.stringify(origDataDir)} → 已改写为副本自身`)

const real = JSON.parse(fs.readFileSync(path.join(TMP, 'bookmarks.json'), 'utf8'))
const bookmarklet = real.find((b) => {
  try { return !['http:', 'https:'].includes(new URL(b.url).protocol) } catch { return true }
})
console.log(`[夹具] 真实书签 ${real.length} 条，其中非 http(s)：${bookmarklet ? 1 : 0} 条`)
if (bookmarklet) console.log(`       → ${bookmarklet.title} | ${String(bookmarklet.url).slice(0, 60)}…`)

// ---- 2. 起侧车 ----
const SCRIPT = path.join(ROOT, 'sidecar', 'node-host.mjs')
const pending = new Map()
let seq = 0
let sock = null

const ask = (channel, args = []) =>
  new Promise((resolve) => {
    const id = ++seq
    pending.set(id, resolve)
    sock.write(JSON.stringify({ type: 'req', id, channel, args }) + '\n')
  })

const results = []
const server = net.createServer((s) => {
  sock = s
  let buf = ''
  s.on('data', (d) => {
    buf += d.toString('utf8')
    let nl
    while ((nl = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, nl).trim()
      buf = buf.slice(nl + 1)
      if (!line) continue
      let msg
      try { msg = JSON.parse(line) } catch { continue }
      if (msg.type === 'ready') { run() } else if (msg.type === 'host') {
        s.write(JSON.stringify({ type: 'host-result', id: msg.id, result: { canceled: true, filePaths: [] } }) + '\n')
      } else if (msg.id !== undefined) {
        const r = pending.get(msg.id)
        if (r) { pending.delete(msg.id); r(msg) }
      }
    }
  })
})

async function run() {
  console.log('\n===== A. 整份真实列表（含 javascript: 书签小工具）能否存进去 =====')
  const rA = (await ask('bm:save', [real])).result
  console.log('   bm:save 返回:', JSON.stringify(rA))
  const after = JSON.parse(fs.readFileSync(path.join(TMP, 'bookmarks.json'), 'utf8'))
  console.log('   落盘条数:', after.length, '(期望', real.length, ')')
  results.push(['A 整份真实列表可存', rA === true && after.length === real.length])

  console.log('\n===== B. 新增一条 javascript: 书签是否仍被拒绝（护栏没拆） =====')
  const evil = { id: 'bm-evil-1', url: 'javascript:alert(1)', title: 'evil' }
  const rB = (await ask('bm:save', [[...real, evil]])).result
  console.log('   bm:save 返回:', JSON.stringify(rB))
  const afterB = JSON.parse(fs.readFileSync(path.join(TMP, 'bookmarks.json'), 'utf8'))
  const evilLanded = afterB.some((b) => b.id === 'bm-evil-1')
  console.log('   evil 是否落盘:', evilLanded, '(期望 false)')
  results.push(['B 新增 javascript: 被拒', !!(rB && rB.error) && !evilLanded])

  console.log('\n===== C. 新增一条合法 http 书签是否正常接受 =====')
  const good = { id: 'bm-good-1', url: 'https://example.com/x', title: 'good' }
  const rC = (await ask('bm:save', [[...real, good]])).result
  const afterC = JSON.parse(fs.readFileSync(path.join(TMP, 'bookmarks.json'), 'utf8'))
  const goodLanded = afterC.some((b) => b.id === 'bm-good-1')
  console.log('   bm:save 返回:', JSON.stringify(rC), '| good 落盘:', goodLanded, '(期望 true)')
  results.push(['C 新增合法书签被接受', rC === true && goodLanded])

  console.log('\n===== 结果 =====')
  let fail = 0
  for (const [name, ok] of results) {
    console.log(`   ${ok ? '✅' : '❌'} ${name}`)
    if (!ok) fail++
  }
  assertRealDataUntouched()
  console.log(`\n${fail === 0 ? '全部通过' : fail + ' 项失败'}（临时目录 ${TMP}）`)
  process.exit(fail === 0 ? 0 : 1)
}

server.listen(0, '127.0.0.1', () => {
  const port = server.address().port
  spawn(process.execPath, [SCRIPT], {
    cwd: ROOT,
    env: { ...process.env, BM_PORT: String(port), BM_USER_DATA: TMP },
    stdio: ['ignore', 'inherit', 'inherit'],
    windowsHide: true
  })
})

setTimeout(() => { console.error('[超时]'); assertRealDataUntouched(); process.exit(1) }, 60000)
