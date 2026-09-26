/**
 * T05-c「默认开关 none → all」的真实数据端到端验收。
 *
 * ⚠️ 本脚本**尚未执行过**（写好待命）。T05-c 翻转前由 team-lead 叫跑。
 *
 * ---------------------------------------------------------------------------
 * 为什么是新文件，而不是在 scripts/verify-phase2.mjs 上扩展
 * ---------------------------------------------------------------------------
 * `verify-phase2.mjs` 的宿主是 **Node 用等价实现模拟的**（见它自己的文件头：
 * 「本脚本在进程内扮演 Rust 宿主」）。这在 T02/T03 是对的 —— 那时验的是
 * 「Node 双模 store + 反向 RPC 链路」，宿主是不是真 Rust 不影响结论。
 *
 * 但 T05-c 要验的恰恰是「Rust 真的接管了这 11 个写通道」。继续用模拟宿主去验，
 * 会出现一种**假绿**：即使 `cmds.rs` 里 11 个处理器全写错，模拟宿主也会按 Node
 * 的等价实现给出同样的结果，脚本全绿。所以 `all` 这一轮必须把**真实 Rust**
 * （真实 Store + 真实分发表 + 真实落盘）拉进来 —— 两者不能混在一个脚本里。
 *
 * 分工：
 *   - Rust 侧：`src-tauri/src/qa_t05c.rs` 的 `#[ignore]` 用例
 *     `qa_t05c::t05c_all_channels_end_to_end`，由本脚本用
 *     `cargo test -- --ignored --exact <name>` 拉起。它跑的是真实侧车
 *     （`qa_e2e::start`）+ 真实 `cmds::dispatch_store`，落盘到 BM_T05C_ALL_OUT。
 *   - Node 侧：`none` 一轮、回滚验证、Electron 路径验证由本脚本自己做
 *     （`none` 下 Rust 全程不参与，用「宿主恒回 owned:false」模拟是**正确**的，
 *     因为那正是阶段一的行为）。
 *
 * 两侧跑的是**同一份 ops.json**（本脚本生成，Rust 侧回放），避免操作序列在
 * 两份实现里各写一遍而慢慢分叉。
 *
 * ---------------------------------------------------------------------------
 * 安全：绝不碰用户真实数据
 * ---------------------------------------------------------------------------
 * 所有写操作都在临时目录的**副本**上进行。脚本开头的 preflight 会断言
 * 目标目录 != 默认数据目录（且不在其下），不通过直接 exit(1)。
 *
 * 用法：
 *   node scripts/verify-t05c.mjs                 # 用 %APPDATA%\bookmark-manager 的真实数据做副本
 *   node scripts/verify-t05c.mjs --source <dir>  # 指定真实数据目录
 *   node scripts/verify-t05c.mjs --no-cargo      # 跳过 Rust 那一轮（只跑 Node 侧，调试用）
 */
import net from 'node:net'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import crypto from 'node:crypto'
import { spawn, spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const SIDECAR = path.join(ROOT, 'sidecar', 'node-host.mjs')
const NODE_BIN = process.execPath

/** 与 Rust `Kind::file_name()` 一致 */
const FILES = {
  bookmarks: 'bookmarks.json',
  categories: 'categories.json',
  settings: 'settings.json'
}

/** 真实 settings.json 里有、但不在 DEFAULT_SETTINGS 里的未知键（丢一个就是丢用户配置） */
const UNKNOWN_SETTINGS_KEYS = [
  'lockEnabled', 'lockPassword', 'organizer', 'workspaces',
  'smartFolders', 'currentWorkspace', 'customAccentColor'
]

/**
 * 每次运行必然不同的字段，比对最终文件时抹平。
 * `favicon` / `screenshot` 也在列：`all` 一轮走 `dispatch_store`（不触发富化），
 * `none` 一轮由 Node 自己 setImmediate 富化，两者天然不同步 —— 富化本身是旁路增强，
 * 不参与「通道等价」的判定。
 */
const VOLATILE_KEYS = [
  'id', 'createdAt', 'addedAt', 'updatedAt', 'recycledAt', 'favicon', 'screenshot',
  // dataDir 必须列入：每一轮都会把副本的 dataDir 指针中和成**自己那个临时目录**，
  // 所以两轮的取值天然不同 —— 它不是数据差异，是本脚本安全机制的产物。
  'dataDir'
]

let pass = 0
let fail = 0
const failures = []

function check(label, ok, detail = '') {
  if (ok) {
    pass++
    console.log(`  ✅ ${label}`)
  } else {
    fail++
    failures.push(label + (detail ? ' — ' + detail : ''))
    console.log(`  ❌ ${label}${detail ? ' — ' + detail : ''}`)
  }
}

function section(title) {
  console.log(`\n── ${title} ${'─'.repeat(Math.max(0, 60 - title.length))}`)
}

// ---------------------------------------------------------------------------
// 0. preflight：绝不碰真实数据
// ---------------------------------------------------------------------------

/** 与 Rust paths.rs::default_dir() / sidecar electron-shim.mjs::userData() 一致 */
function defaultDataDir() {
  const appdata = process.platform === 'win32'
    ? (process.env.APPDATA || path.join(os.homedir(), 'AppData', 'Roaming'))
    : path.join(os.homedir(), '.config')
  return path.join(appdata, 'bookmark-manager')
}

/** 规范化后比较：Windows 上大小写与分隔符差异都要能挡住 */
function sameDir(a, b) {
  const norm = (p) => path.resolve(p).replace(/[\\/]+$/, '').toLowerCase()
  return norm(a) === norm(b)
}

function isUnder(child, parent) {
  const c = path.resolve(child).toLowerCase()
  const p = path.resolve(parent).toLowerCase()
  return c === p || c.startsWith(p + path.sep) || c.startsWith(p + '/')
}

function assertNotRealData(label, dir) {
  const def = defaultDataDir()
  if (sameDir(dir, def)) {
    console.error(`\n[致命] ${label} 指向默认数据目录（真实数据）：${dir}`)
    console.error('       本脚本只允许在临时副本上操作。拒绝继续。')
    process.exit(1)
  }
  if (isUnder(dir, def)) {
    console.error(`\n[致命] ${label} 位于默认数据目录之内：${dir}`)
    console.error('       本脚本只允许在临时副本上操作。拒绝继续。')
    process.exit(1)
  }
  // 反向也要挡：万一有人把默认目录挂到了临时目录之下（NTFS junction / symlink）
  if (isUnder(def, dir)) {
    console.error(`\n[致命] 默认数据目录 ${def} 位于 ${label} 之下：${dir}`)
    console.error('       本脚本只允许在临时副本上操作。拒绝继续。')
    process.exit(1)
  }
}

function makeTemp(tag) {
  const dir = path.join(os.tmpdir(), `bm-t05c-${tag}-${process.pid}-${Date.now()}`)
  fs.mkdirSync(dir, { recursive: true })
  return dir
}

function readJSON(file, fallback = null) {
  try {
    if (!fs.existsSync(file)) return fallback
    const raw = fs.readFileSync(file, 'utf8')
    if (!raw.trim()) return fallback
    return JSON.parse(raw)
  } catch {
    return fallback
  }
}

function writeJSON(file, data) {
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, JSON.stringify(data, null, 2), 'utf8')
}

// ---------------------------------------------------------------------------
// 1. 真实数据副本
// ---------------------------------------------------------------------------

/** 真实数据缺失时的兜底夹具：996 条书签 / 27 分类 / 含未知键的设置 */
function syntheticFixture() {
  console.log('  ⚠️  未找到真实数据，改用**合成**夹具（996/27/未知键）。')
  console.log('     这不是真实数据端到端，结论强度下降 —— 请在有真实数据的机器上运行。')
  const bookmarks = []
  for (let i = 0; i < 996; i++) {
    bookmarks.push({
      id: `bm-real-${i}`,
      url: `https://example.com/real/${i}`,
      title: `真实样本 ${i}`,
      categoryId: i % 27 === 0 ? 'cat-dev' : null,
      tags: ['sample'],
      favicon: null,
      // 真实数据里存在的大整数：> 2^53，一旦走 f64 会写成 13216312592000000.0
      createdAt: 13216312592000000,
      openCount: i,
      recycled: false,
      geo: i % 5 === 0 ? { country: 'CN', city: 'Beijing' } : null,
      whois: i % 7 === 0 ? { registrar: 'MarkMonitor' } : null
    })
  }
  const categories = [{ id: 'cat-dev', name: '开发', manual: true, origin: 'imported' }]
  for (let i = 1; i < 27; i++) categories.push({ id: `cat-${i}`, name: `分类 ${i}` })
  const settings = {
    theme: 'ocean',
    lockEnabled: true,
    lockPassword: 'p@ss',
    organizer: { layout: 'grid' },
    workspaces: [1, 2, 3],
    smartFolders: { x: true },
    currentWorkspace: 'w1',
    customAccentColor: '#ff0000',
    bigInt: 13216312592000000
  }
  return { bookmarks, categories, settings }
}

/**
 * 把真实数据**复制**到临时目录。只读源目录，不做任何写。
 * @returns {{dir: string, real: boolean}}
 */
function copyFixture(sourceDir) {
  const dir = makeTemp('fixture')
  assertNotRealData('夹具目录', dir)

  const src = sourceDir || defaultDataDir()
  let real = false
  let copied = 0
  for (const [kind, name] of Object.entries(FILES)) {
    const from = path.join(src, name)
    if (fs.existsSync(from)) {
      fs.copyFileSync(from, path.join(dir, name))
      copied++
    }
  }
  real = copied === 3

  if (!real) {
    const synth = syntheticFixture()
    writeJSON(path.join(dir, FILES.bookmarks), synth.bookmarks)
    writeJSON(path.join(dir, FILES.categories), synth.categories)
    writeJSON(path.join(dir, FILES.settings), synth.settings)
  }

  // ★ 关键安全步骤：掐断 `settings.dataDir` 逃逸 @@ ----
  //
  // 真实 settings.json 里可能带着 `"dataDir": "C:\Users\…\Roaming\bookmark-manager"`
  // 这样的**绝对路径**。侧车启动时 store.js:36-37 的逻辑是
  //     if (s.dataDir && s.dataDir !== DEFAULT_DATA_DIR && fs.existsSync(s.dataDir))
  //         reloadPaths(s.dataDir)
  // —— 于是即便 `BM_USER_DATA` 已经指向临时副本（`electron-shim.mjs:49` 生效），
  // 读到这个指针后 DATA_DIR 会被**重新指回真实目录**，后续所有写盘全部落在真实数据上。
  //
  // 这不是假想事故：本脚本第一次真跑就因此把真实 bookmarks.json（901 KB / 996 条）
  // 覆写成 `[]`。而且 `assertNotRealData()` 完全挡不住 —— 它只检查**路径**，
  // 检查不了进程运行起来之后自己把数据目录改到了哪里。
  //
  // 因此这里必须就地改写副本里的指针，让它指向副本自己。
  neutralizeDataDir(dir)

  return { dir, real, source: src }
}

/**
 * 把数据目录下的 `settings.dataDir` 改写为指向目录自身。
 *
 * 副本继承来的绝对路径会抵消 `BM_USER_DATA`，必须在副本落地后立刻掐断。
 * 写完立即回读校验，防止 JSON 结构意外改变导致 Neutralize 静默失效。
 *
 * @param {string} dir 数据目录（必须是临时副本）
 */
function neutralizeDataDir(dir) {
  const file = path.join(dir, FILES.settings)
  if (!fs.existsSync(file)) return
  const settings = readJSON(file, {})
  if (!settings || typeof settings !== 'object') return
  const before = settings.dataDir
  if (!before) return
  settings.dataDir = dir
  writeJSON(file, settings)
  const after = readJSON(file, {})
  if (!after || after.dataDir !== dir) {
    console.error(`\n[致命] 无法掐断 ${file} 里的 dataDir 指针（原值 ${before}）`)
    console.error('       继续运行会把写盘导向真实数据目录。拒绝继续。')
    process.exit(1)
  }
  console.log(`  ⚠️  已掐断夹具继承的 dataDir 逃逸：${before} → ${dir}`)
}

// ---------------------------------------------------------------------------
// 2. 操作序列（两侧共用同一份 ops.json）
// ---------------------------------------------------------------------------

function buildOps(fixtureDir) {
  const bookmarks = readJSON(path.join(fixtureDir, FILES.bookmarks), [])
  const categories = readJSON(path.join(fixtureDir, FILES.categories), [])
  const first = bookmarks[0]
  const second = bookmarks[1]
  const ids = bookmarks.slice(10, 15).map((b) => b && b.id).filter(Boolean)

  // 参考列表：`bm:save` 用它做 996 条全量往返，最后再用它收尾，
  // 使最终状态确定（否则最后一击是 clearAll，两边都变 []，比对就失去意义了）。
  const reference = bookmarks.map((b, i) => (i === 0 ? { ...b, title: '往返后标题' } : b))
  // 收尾那次 bm:save 在 bm:clearAll 之后执行，current 为空 → 只能用合法 URL 的列表
  const referenceValid = reference.filter((b) => {
    try { return ['http:', 'https:'].includes(new URL(b && b.url).protocol) } catch { return false }
  })

  const ops = [
    { channel: 'bm:list', args: [], kind: 'bookmarks', write: false },
    { channel: 'cat:list', args: [], kind: 'categories', write: false },
    { channel: 'settings:get', args: [], kind: 'settings', write: false },
    { channel: 'dataDir:get', args: [], kind: null, write: false },

    { channel: 'bm:add', args: [{ url: 'https://example.com/t05c-new', title: 'T05-c 新增', description: '', categoryId: 'cat-t05c', tags: ['t05c'], notes: '', pinned: false, readStatus: 'read' }], kind: 'bookmarks', write: true },
    { channel: 'bm:update', args: [first && first.id, { title: 'T05-c 改标题', tags: ['updated'] }], kind: 'bookmarks', write: true },
    // ⚠️ bm:updateBatch(items) 是**单个数组**参数（ipc.js:265），不是多参数
    { channel: 'bm:updateBatch', args: [[
      { id: first && first.id, data: { notes: 'batch-1' } },
      { id: second && second.id, data: { notes: 'batch-2' } },
      { id: '__not_exist__', data: { notes: 'nope' } }
    ]], kind: 'bookmarks', write: true },
    { channel: 'bm:save', args: [reference], kind: 'bookmarks', write: true },
    // ⚠️ bm:reorder(orders) 是**单个数组**参数（ipc.js:345），不是单个对象
    { channel: 'bm:reorder', args: [[{ id: first && first.id, order: 999 }]], kind: 'bookmarks', write: true },
    { channel: 'bm:recycleBatch', args: [ids], kind: 'bookmarks', write: true },
    { channel: 'bm:removeDuplicates', args: [], kind: 'bookmarks', write: true },
    { channel: 'bm:delete', args: [ids[0]], kind: 'bookmarks', write: true },
    { channel: 'bm:deleteBatch', args: [ids.slice(1, 3)], kind: 'bookmarks', write: true },
    { channel: 'cat:save', args: [[...categories, { id: 'cat-t05c', name: 'T05-c 新分类' }]], kind: 'categories', write: true },
    // settings:save 刻意未迁（ipc.js:1050 还要调 clearProxyCache），
    // 它必须**转发侧车** —— 用来验证「未接管的通道不会误命中 Rust 分发表」。
    // settings:save 是**全量替换**，载荷必须包含全部 7 个未知键，否则会被判「丢失」。
    { channel: 'settings:save', args: [{ theme: 'ocean', lockEnabled: true, lockPassword: 'p@ss', organizer: { layout: 'grid' }, workspaces: [1, 2, 3], smartFolders: { x: true }, currentWorkspace: 'w1', customAccentColor: '#ff0000' }], kind: 'settings', write: true, forwarded: true },
    { channel: 'bm:clearAll', args: [], kind: 'bookmarks', write: true },
    // 收尾：恢复参考列表，让最终状态确定且非空。
    //
    // ⚠️ 这里必须用**剔除非法 URL 后**的参考列表，不能用全量 reference：
    // 本步排在 bm:clearAll 之后，此刻 current 为空，bm:save 的放宽规则
    //（「已存在的条目不校验 URL」）对任何条目都不成立 —— 真实数据里那条
    // javascript: 书签小工具会触发整批拒绝，两侧都停在 0 条，比对就失去意义了。
    // 996 条**全量往返**由上面第 4 步那次 bm:save（current 非空）完成。
    { channel: 'bm:save', args: [referenceValid], kind: 'bookmarks', write: true }
  ]
  return ops
}

// ---------------------------------------------------------------------------
// 3. Node 侧会话（`none` 一轮 / 回滚 / Electron 路径）
// ---------------------------------------------------------------------------

/**
 * 起一次「宿主 + 侧车」会话。
 *
 * @param {object} opts
 * @param {string} opts.userData      数据目录（必须是临时副本）
 * @param {string|null} opts.domains  BM_RUST_DOMAINS 取值；null = 不设（Electron 路径）
 *
 * 宿主**恒定应答 `owned:false`**：这不是偷懒，而是本脚本三个场景的正确语义 ——
 * `none` 一轮、回滚、Electron 路径下 Rust 本来就不该接管任何域，Node 侧收到
 * `owned:false` 会静默回退 fs 写，那正是阶段一行为。宿主有没有被真的请求到，
 * 靠 `hostFrames` 计数证明（这三个场景都要求**零** host 帧）。
 */
function session({ userData, domains }) {
  return new Promise((resolve, reject) => {
    const pending = new Map()
    const hostFrames = []
    let seq = 0
    let sock = null
    let child = null

    const server = net.createServer((s) => {
      sock = s
      s.on('error', () => {})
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

          if (msg.type === 'ready') {
            resolve({
              channels: msg.channels || [],
              ask: (channel, args = []) => new Promise((r) => {
                const id = ++seq
                pending.set(id, r)
                sock.write(JSON.stringify({ type: 'req', id, channel, args }) + '\n')
              }),
              hostFrames,
              close: () => { try { child.kill() } catch {} server.close() }
            })
          } else if (msg.type === 'host') {
            hostFrames.push({ method: msg.method, params: msg.params })
            s.write(JSON.stringify({ type: 'host-result', id: msg.id, result: reply(msg) }) + '\n')
          } else if (msg.type === 'event') {
            /* ignore */
          } else if (msg.id !== undefined) {
            const r = pending.get(msg.id)
            if (r) { pending.delete(msg.id); r(msg) }
          }
        }
      })
    })

    /** 宿主应答。`owned=false` 时 store.write / store.patch 一律回未接管，Node 侧静默回退 fs 写。 */
    function reply(msg) {
      const { method, params = {} } = msg
      if (method === 'store.getDataDir') return { current: userData, default: userData }
      if (method === 'store.setDataDir') return { ok: true, current: String(params.path || userData) }
      if (method === 'store.read') return { owned: false, data: null }
      if (method === 'store.write') return { owned: false, ok: false }
      if (method === 'store.patch') return { owned: false, ok: false, item: null }
      return { canceled: true, filePaths: [] }
    }

    server.on('error', () => {})
    server.listen(0, '127.0.0.1', () => {
      const port = server.address().port
      const env = { ...process.env, BM_PORT: String(port), BM_USER_DATA: userData }
      if (domains === null) {
        // Electron 路径：两个开关变量都不能出现（否则 Node 侧会以为 Rust 接管了）
        delete env.BM_RUST_DOMAINS
        delete env.BM_RUST_DOMAINS_OWNED
      } else {
        env.BM_RUST_DOMAINS = domains
      }

      child = spawn(NODE_BIN, [SIDECAR], {
        cwd: ROOT, env, stdio: ['ignore', 'ignore', 'pipe'], windowsHide: true
      })
      let stderr = ''
      child.stderr.on('data', (d) => {
        stderr += d.toString('utf8')
        process.stderr.write(d)
      })
      child.on('exit', () => { if (!sock) reject(new Error('侧车启动失败: ' + stderr.slice(-800))) })
    })

    setTimeout(() => reject(new Error('等待侧车就绪超时')), 60000)
  })
}

/** 重放 ops.json，返回每个通道的返回值 */
async function replay(sessionObj, ops) {
  const results = []
  for (const op of ops) {
    const frame = await sessionObj.ask(op.channel, op.args)
    results.push({ channel: op.channel, ok: !!frame.ok, result: frame.result, error: frame.error })
  }
  return results
}

// ---------------------------------------------------------------------------
// 4. Rust 一轮（真实 Store + 真实分发表）
// ---------------------------------------------------------------------------

/**
 * 给真实数据目录拍一次快照（mtime + sha256）。
 *
 * 为什么需要它：`assertNotRealData()` 是**静态**证明（路径不是真实目录），
 * 证明不了「跑起来之后真实目录真的没被动过」。这份脚本长期未执行，
 * 静态审得再细也替代不了一次实测。所以每次运行都在开头拍一次、结尾再拍一次，
 * 把「绝不碰真实数据」变成**每次运行都会被验证一次**的断言，
 * 而不是依赖人工快照或 Code Review。
 */
function snapshotRealData() {
  const dir = defaultDataDir()
  return {
    dir,
    exists: fs.existsSync(dir),
    files: Object.values(FILES).map((name) => {
      const file = path.join(dir, name)
      let mtimeMs = null
      let sha256 = null
      let size = null
      try {
        const st = fs.statSync(file)
        mtimeMs = st.mtimeMs
        size = st.size
        sha256 = crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex')
      } catch {
        // 文件不存在或被占用：记 null，比对时按「缺失」处理
      }
      return { name, mtimeMs, size, sha256 }
    })
  }
}

/** 比对两次快照，返回差异描述列表（空数组 = 未被改动）。 */
function diffRealData(before, after) {
  const diffs = []
  if (before.exists !== after.exists) {
    diffs.push(`真实数据目录存在性变化：${before.exists} → ${after.exists}`)
  }
  for (let i = 0; i < before.files.length; i++) {
    const b = before.files[i]
    const a = after.files[i]
    if (b.sha256 !== a.sha256) {
      diffs.push(`${b.name} 内容变化（sha256 ${b.sha256 || '缺失'} → ${a.sha256 || '缺失'}）`)
    } else if (b.mtimeMs !== a.mtimeMs) {
      diffs.push(`${b.name} mtime 变化但内容相同（${b.mtimeMs} → ${a.mtimeMs}）`)
    }
  }
  return diffs
}

/**
 * 跑一次 cargo。Windows 上 `cargo` 可能是 `cargo.exe` 也可能是 `cargo.cmd`
 * （后者不经 shell 起不来），逐个试，别让「找不到 cargo」伪装成验收失败。
 */
function runCargo(args, env) {
  const attempts = process.platform === 'win32'
    ? [
        { command: 'cargo.exe', shell: false },
        { command: 'cargo', shell: false },
        { command: 'cargo.cmd', shell: true }
      ]
    : [{ command: 'cargo', shell: false }]
  let last = null
  for (const attempt of attempts) {
    const res = spawnSync(attempt.command, args, {
      cwd: path.join(ROOT, 'src-tauri'),
      env,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      shell: attempt.shell
    })
    if (!res.error) return { ...res, command: attempt.command }
    last = res
  }
  return { ...(last || { error: new Error('cargo 不可用') }), status: 1 }
}

function runRustScenario({ fixtureDir, opsFile, outDir, reportFile }) {
  section('Rust 一轮（BM_RUST_DOMAINS=all，真实 Store + 真实分发表）')

  // 前置检查：`qa_t05c` 模块必须已挂进 lib.rs，否则下面的 cargo test 会
  // 「0 个用例」并静默通过 —— 那正是最危险的假绿。
  const libRs = path.join(ROOT, 'src-tauri', 'src', 'lib.rs')
  const wired = fs.existsSync(libRs) && /mod\s+qa_t05c\s*;/.test(fs.readFileSync(libRs, 'utf8'))
  if (!wired) {
    console.log('  ❌ src-tauri/src/lib.rs 里没有 `mod qa_t05c;` —— Rust 一轮无法执行')
    console.log('     挂载方式：在 lib.rs 的 `#[cfg(test)] mod qa_e2e;` 旁加一行')
    console.log('     `#[cfg(test)] mod qa_t05c;`，然后跑一次 cargo test 确认编译通过。')
    fail++
    failures.push('Rust 一轮：qa_t05c 模块未挂载')
    return null
  }

  const args = [
    'test', '--', '--ignored', '--exact',
    'qa_t05c::t05c_all_channels_end_to_end', '--nocapture'
  ]
  const env = {
    ...process.env,
    BM_T05C_FIXTURE_DIR: fixtureDir,
    BM_T05C_OPS_FILE: opsFile,
    BM_T05C_ALL_OUT: outDir,
    BM_T05C_REPORT: reportFile
  }
  const res = runCargo(args, env)
  console.log(`  $ cargo ${args.join(' ')}（resolved: ${res.command || 'cargo'}）`)
  if (res.stdout) process.stdout.write(res.stdout)
  if (res.stderr) process.stderr.write(res.stderr)
  if (res.status !== 0) {
    check('cargo test qa_t05c::t05c_all_channels_end_to_end', false,
      res.error ? `无法启动 cargo：${res.error.message}` : `退出码 ${res.status}`)
    return null
  }
  check('cargo test qa_t05c::t05c_all_channels_end_to_end', true)
  return readJSON(reportFile, null)
}

// ---------------------------------------------------------------------------
// 5. 比对
// ---------------------------------------------------------------------------

function maskVolatile(value) {
  if (Array.isArray(value)) return value.map(maskVolatile)
  if (value && typeof value === 'object') {
    const out = {}
    for (const [k, v] of Object.entries(value)) {
      out[k] = VOLATILE_KEYS.includes(k) ? '<volatile>' : maskVolatile(v)
    }
    return out
  }
  return value
}

function deepEqual(a, b) {
  if (a === b) return true
  if (typeof a !== typeof b) return false
  if (a === null || b === null) return false
  if (Array.isArray(a) !== Array.isArray(b)) return false
  if (Array.isArray(a)) {
    if (a.length !== b.length) return false
    return a.every((v, i) => deepEqual(v, b[i]))
  }
  if (typeof a === 'object') {
    const ka = Object.keys(a).sort()
    const kb = Object.keys(b).sort()
    if (ka.length !== kb.length) return false
    if (ka.join(' ') !== kb.join(' ')) return false
    return ka.every((k) => deepEqual(a[k], b[k]))
  }
  return false
}

function firstDiffPath(a, b, trail = '$') {
  if (Array.isArray(a) && Array.isArray(b)) {
    const n = Math.min(a.length, b.length)
    for (let i = 0; i < n; i++) {
      const r = firstDiffPath(a[i], b[i], `${trail}[${i}]`)
      if (r) return r
    }
    return a.length !== b.length ? `${trail}.length(${a.length} vs ${b.length})` : null
  }
  if (a && b && typeof a === 'object' && typeof b === 'object') {
    for (const k of Object.keys(a)) {
      if (!(k in b)) return `${trail}.${k}(仅 Rust 一侧有)`
      const r = firstDiffPath(a[k], b[k], `${trail}.${k}`)
      if (r) return r
    }
    for (const k of Object.keys(b)) if (!(k in a)) return `${trail}.${k}(仅 Node 一侧有)`
    return null
  }
  return a === b ? null : `${trail}(${JSON.stringify(a)} vs ${JSON.stringify(b)})`
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

async function main() {
  const argv = process.argv.slice(2)
  const sourceIdx = argv.indexOf('--source')
  const source = sourceIdx >= 0 ? argv[sourceIdx + 1] : null
  const noCargo = argv.includes('--no-cargo')

  console.log('T05-c 真实数据端到端验收（尚未执行过，T05-c 翻转前的准出条件）')
  console.log(`根目录：${ROOT}`)

  section('0. preflight：绝不碰真实数据')
  const def = defaultDataDir()
  console.log(`  默认数据目录：${def}`)
  console.log(`  系统临时目录：${os.tmpdir()}`)
  // 前置确认：默认数据目录本身不能就在临时目录下（否则后面「临时目录 != 默认目录」
  // 的断言会互相打架，脚本会在自相矛盾中放行写入真实数据）。
  if (isUnder(def, os.tmpdir())) {
    console.error(`\n[致命] 默认数据目录位于系统临时目录之下：${def}`)
    console.error('       无法用「位于临时目录」来区分副本与真实数据。拒绝继续。')
    process.exit(1)
  }
  console.log('  ✅ 默认数据目录与临时目录可明确区分，后续所有写入都将在临时副本上进行')

  // 拍一次真实数据目录的基线快照，结尾再拍一次比对。
  // 这是「绝不碰真实数据」的**动态**证明 —— 静态的 assertNotRealData 只能证明
  // 路径不是真实目录，证明不了跑完之后真实目录没被动过。
  const realBefore = snapshotRealData()
  console.log(`  真实数据基线：${realBefore.exists ? '目录存在' : '目录不存在'}，` +
    realBefore.files.map((f) => `${f.name}=${f.sha256 ? f.sha256.slice(0, 8) + '…' : '缺失'}`).join(' '))
  if (!realBefore.exists) {
    console.log('  ⚠️  真实数据目录不存在 —— 结尾的「未被改动」断言会退化为「仍不存在」，证明力下降')
  }

  const fixture = copyFixture(source)
  console.log(`  夹具来源：${fixture.source}（${fixture.real ? '真实数据' : '合成数据'}）`)
  console.log(`  夹具副本：${fixture.dir}`)
  check('夹具是真实数据的只读副本', fixture.real,
    fixture.real ? '' : '真实数据缺失，结论强度下降')
  assertNotRealData('夹具副本', fixture.dir)
  // 二次确认：夹具目录必须在系统临时目录下
  if (!isUnder(fixture.dir, os.tmpdir())) {
    console.error(`\n[致命] 夹具目录不在系统临时目录下：${fixture.dir}`)
    process.exit(1)
  }
  check('夹具目录位于系统临时目录下', true)

  const bookmarks = readJSON(path.join(fixture.dir, FILES.bookmarks), [])
  const categories = readJSON(path.join(fixture.dir, FILES.categories), [])
  const settings = readJSON(path.join(fixture.dir, FILES.settings), {})
  console.log(`  夹具规模：${bookmarks.length} 书签 / ${categories.length} 分类 / ${Object.keys(settings).length} 设置键`)

  section('1. 真实数据的关键特征（必须先成立，否则后面的比对没有意义）')
  const big = bookmarks.find((b) => b && typeof b.createdAt === 'number' && b.createdAt > 2 ** 53)
    || (typeof settings.bigInt === 'number' && settings.bigInt > 2 ** 53 ? { createdAt: settings.bigInt } : null)
  if (big) {
    check('夹具含 > 2^53 的大整数（可被 f64 写成 …0.0）', true, `样本值 ${big.createdAt}`)
  } else {
    // 真实数据的 createdAt 是 13 位毫秒时间戳（约 1.8e12），远小于 2^53（约 9.0e15），
    // 所以「真实数据」这条路上本来就没有大整数 —— 不该判失败，但也不能假装验过了。
    // 该性质由 store.rs::disk_roundtrip_is_lossless（996 条 + 13216312592000000）单测覆盖。
    console.log('  ⊘ 夹具不含 > 2^53 的大整数（真实数据 createdAt 是 13 位毫秒时间戳）→ 本脚本不适用')
    console.log('     该性质由 store.rs::disk_roundtrip_is_lossless（996 条 + 13216312592000000）单测覆盖')
  }
  const nested = bookmarks.find((b) => b && b.geo && b.whois)
  check('夹具含嵌套对象（geo / whois）', !!nested, nested ? '' : '夹具里没有同时含 geo 与 whois 的条目')
  const missing = UNKNOWN_SETTINGS_KEYS.filter((k) => !(k in settings))
  check('settings 的 7 个未知键都在夹具里', missing.length === 0,
    missing.length ? `缺失 ${missing.join(', ')}` : '')
  const manualCat = categories.find((c) => c && (c.manual !== undefined || c.origin !== undefined))
  check('分类含非默认字段（manual / origin）', !!manualCat, manualCat ? '' : '夹具分类没有 manual/origin')

  section('2. 生成共用操作序列 ops.json')
  const ops = buildOps(fixture.dir)
  const opsFile = path.join(fixture.dir, 'ops.json')
  writeJSON(opsFile, ops)
  const writeChannels = [...new Set(ops.filter((o) => o.write).map((o) => o.channel))]
  const readChannels = [...new Set(ops.filter((o) => !o.write).map((o) => o.channel))]
  console.log(`  ${ops.length} 步：写通道 ${writeChannels.length} 个 [${writeChannels.join(', ')}]`)
  console.log(`           读通道 ${readChannels.length} 个 [${readChannels.join(', ')}]`)

  // ---- Rust 一轮（all） ----
  // allOut 不是摆设：它以 BM_T05C_ALL_OUT 传给 cargo test 子进程，就是 Rust 那一轮的
  // 数据目录，是真实写目标 —— 必须与其余四个写目标一样过守卫（纵深防御不能有潜伏缺口）。
  const allOut = makeTemp('all-out')
  assertNotRealData('Rust 一轮输出目录', allOut)
  const reportFile = path.join(fixture.dir, 'report-all.json')
  let report = null
  if (noCargo) {
    section('Rust 一轮（--no-cargo 已跳过）')
    console.log('  ⚠️  跳过了 Rust 一轮：下面的开关对照与回滚结论**不完整**')
  } else {
    report = runRustScenario({ fixtureDir: fixture.dir, opsFile, outDir: allOut, reportFile })
  }

  if (report) {
    section('3. Rust 一轮逐通道断言（返回值 / 落盘 / 磁盘==缓存）')
    for (const step of report.steps || []) {
      const label = `${step.channel}${step.forwarded ? '（转发侧车）' : ''}`
      check(`${label} 返回值非 error`, !step.errorValue,
        step.errorValue ? `Rust 返回 ${JSON.stringify(step.errorValue).slice(0, 120)}` : '')
      if (step.kind === 'bookmarks') {
        check(`${label} 磁盘 == Rust 缓存`, step.cacheEqualsDisk === true,
          step.cacheEqualsDisk === true ? '' : '落盘与缓存不一致（INV-2 被破坏）')
      }
    }
    const ownedCount = (report.steps || []).filter((s) => !s.forwarded).length
    const fwdCount = (report.steps || []).filter((s) => s.forwarded).length
    console.log(`  Rust 就地处理 ${ownedCount} 步 / 转发侧车 ${fwdCount} 步`)
    check('settings:save 确实转发侧车（未被误接管）',
      (report.steps || []).some((s) => s.channel === 'settings:save' && s.forwarded))
  }

  // ---- Node 一轮（none） ----
  section('4. Node 一轮（BM_RUST_DOMAINS=none，行为应等同阶段一）')
  const noneDir = makeTemp('none')
  assertNotRealData('none 一轮目录', noneDir)
  for (const name of Object.values(FILES)) {
    const from = path.join(fixture.dir, name)
    if (fs.existsSync(from)) fs.copyFileSync(from, path.join(noneDir, name))
  }
  // 从夹具派生 → 继承的 dataDir 指针仍指著夹具目录，必须改指自己
  neutralizeDataDir(noneDir)
  const noneSession = await session({ userData: noneDir, domains: 'none' })
  const noneResults = await replay(noneSession, ops)
  noneSession.close()
  const noneHostFrames = noneSession.hostFrames.length
  check('none 模式下零 host 帧（Node 全程 fs 写）', noneHostFrames === 0,
    noneHostFrames ? `收到 ${noneHostFrames} 个 host 帧` : '')
  const noneErrors = noneResults.filter((r) => !r.ok || (r.result && r.result.error))
  check('none 一轮无通道报错', noneErrors.length === 0,
    noneErrors.map((e) => `${e.channel}: ${e.error || JSON.stringify(e.result)}`).join('; '))

  // ---- 开关对照 ----
  if (report) {
    section('5. 开关对照：all 与 none 的最终文件 JSON 深度相等')
    for (const [kind, name] of Object.entries(FILES)) {
      const a = readJSON(path.join(allOut, name), null)
      const b = readJSON(path.join(noneDir, name), null)
      const ma = maskVolatile(a)
      const mb = maskVolatile(b)
      const eq = deepEqual(ma, mb)
      check(`${name}：all 与 none 最终一致`, eq,
        eq ? '' : `首处分歧 ${firstDiffPath(ma, mb)}`)
    }
    // 未知键与大整数：直接在 all 一轮的产物上验（这才是 Rust 落盘后的真实形态）
    section('6. 真实数据特征在 Rust 落盘后仍保真')
    const allBookmarks = readJSON(path.join(allOut, FILES.bookmarks), [])
    const allSettings = readJSON(path.join(allOut, FILES.settings), {})
    const stillMissing = UNKNOWN_SETTINGS_KEYS.filter((k) => !(k in allSettings))
    check('settings 的 7 个未知键原样保留', stillMissing.length === 0,
      stillMissing.length ? `丢失 ${stillMissing.join(', ')}` : '')
    const rawAll = fs.readFileSync(path.join(allOut, FILES.bookmarks), 'utf8')
    // 只盯 **≥16 位整数**（> 2^53 ≈ 9.007e15 必然是 16 位起）被写成 `…0.0` 的情况。
    // 不能用「任意 \d\.0」：`5.0` / `0.0` 这类本就是合法小数，会被误判。
    check('大整数未被写成 …0.0（磁盘文本里没有 ≥16 位整数带 .0 后缀）',
      !/\d{16,}\.0(?=[,\s}\]])/.test(rawAll),
      (rawAll.match(/\d{16,}\.0(?=[,\s}\]])/g) || []).slice(0, 3).join(' '))
    // 证明这条检查有牙齿：17 位大整数的 `…0.0` 必须被抓到，而合法小数 `5.0` 不得误报
    const RE_BIG_FLOAT = /\d{16,}\.0(?=[,\s}\]])/
    check('（自检）大整数检查既能抓到 …0.0，又不误报合法小数',
      RE_BIG_FLOAT.test('{"n":13216312592000000.0}') && !RE_BIG_FLOAT.test('{"v":5.0}'),
      '正向/负向探针未同时成立')
    const allCats = readJSON(path.join(allOut, FILES.categories), [])
    // 分类的 `manual` / `origin` 是非默认字段：normalize 只补 tags，不该吃掉它们
    const probe = categories.find((c) => c && c.manual !== undefined) ||
      categories.find((c) => c && c.origin !== undefined)
    if (probe) {
      const got = allCats.find((c) => c && c.id === probe.id)
      check('分类的 manual / origin 未被归一化吃掉',
        !!got && got.manual === probe.manual && got.origin === probe.origin,
        got ? `期望 ${JSON.stringify(probe)} / 实际 ${JSON.stringify(got)}` : `落盘后找不到 ${probe.id}`)
    } else {
      console.log('  ⚠️  夹具分类里没有 manual / origin，跳过该断言')
    }
    console.log(`  Rust 落盘：${allBookmarks.length} 书签 / ${allCats.length} 分类`)
  }

  // ---- 回滚验证（真的起进程） ----
  section('7. 回滚验证：BM_RUST_DOMAINS=none 重启后回到阶段一')
  const rbDir = makeTemp('rollback')
  assertNotRealData('回滚目录', rbDir)
  for (const name of Object.values(FILES)) {
    const from = path.join(fixture.dir, name)
    if (fs.existsSync(from)) fs.copyFileSync(from, path.join(rbDir, name))
  }
  neutralizeDataDir(rbDir)
  const rbBefore = fs.statSync(path.join(rbDir, FILES.bookmarks)).mtimeMs
  const rb = await session({ userData: rbDir, domains: 'none' })
  const rbId = (readJSON(path.join(rbDir, FILES.bookmarks), [])[0] || {}).id
  const rbRes = await rb.ask('bm:delete', [rbId])
  const rbAfter = fs.statSync(path.join(rbDir, FILES.bookmarks)).mtimeMs
  rb.close()
  const rbList = readJSON(path.join(rbDir, FILES.bookmarks), [])
  // 用「内容确实变了」判定，而不是只看 mtime —— mtime 在毫秒分辨率下可能相等
  check('none 重启后 bm:delete 生效（阶段一行为未失效）',
    !!rbRes.ok && !rbList.some((b) => b && b.id === rbId),
    `ok=${rbRes.ok} mtime ${rbBefore} → ${rbAfter}`)
  check('none 重启后不产生任何 host 帧（Rust 完全不参与）', rb.hostFrames.length === 0,
    `收到 ${rb.hostFrames.length} 个`)

  // ---- Electron 路径 ----
  section('8. Electron 路径不受影响（BM_RUST_DOMAINS 未设置）')
  const elDir = makeTemp('electron')
  assertNotRealData('Electron 对照目录', elDir)
  for (const name of Object.values(FILES)) {
    const from = path.join(fixture.dir, name)
    if (fs.existsSync(from)) fs.copyFileSync(from, path.join(elDir, name))
  }
  neutralizeDataDir(elDir)
  const el = await session({ userData: elDir, domains: null })
  const elId = (readJSON(path.join(elDir, FILES.bookmarks), [])[0] || {}).id
  const elBefore = fs.statSync(path.join(elDir, FILES.bookmarks)).mtimeMs
  const elRes = await el.ask('bm:delete', [elId])
  const elAfter = fs.statSync(path.join(elDir, FILES.bookmarks)).mtimeMs
  const elList = readJSON(path.join(elDir, FILES.bookmarks), [])
  el.close()
  // 用「内容确实变了」判定，而不是只看 mtime —— mtime 在毫秒分辨率下可能相等
  check('未设 BM_RUST_DOMAINS 时写入正常（Electron/fs 路径生效）',
    !!elRes.ok && !elList.some((b) => b && b.id === elId),
    `ok=${elRes.ok} mtime ${elBefore} → ${elAfter}`)
  check('未设 BM_RUST_DOMAINS 时零 host 帧（走 Electron/fs 路径）', el.hostFrames.length === 0,
    `收到 ${el.hostFrames.length} 个`)
  console.log('  说明：`BM_RUST_DOMAINS` 未设置 → `hostAvailable()` 恒为 false → store.js 走 fs 写，')
  console.log('        与阶段一逐字一致。这条由 87 个 `node --test` 用例（npm test）兜底，')
  console.log('        上面的进程级断言只负责证明「未设开关时不会误触发 Rust 路径」。')

  // ---- 收尾：真实数据必须原封不动 ----
  section('9. 真实数据未被改动（动态证明，与开头基线比对）')
  const realAfter = snapshotRealData()
  const realDiffs = diffRealData(realBefore, realAfter)
  check('真实数据目录未被改动（mtime + sha256 与基线一致）', realDiffs.length === 0,
    realDiffs.join('; '))
  console.log(`  基线目录 ${realBefore.dir}`)
  for (const f of realAfter.files) {
    const b = realBefore.files.find((x) => x.name === f.name)
    console.log(`    ${f.name}: ${f.sha256 ? f.sha256.slice(0, 16) + '…' : '缺失'}` +
      (f.sha256 === b.sha256 ? '  （与基线一致）' : '  ⚠️ 与基线不一致'))
  }

  // ---- 汇总 ----
  console.log(`\n${'='.repeat(64)}`)
  console.log(`通过 ${pass} / 失败 ${fail}`)
  if (failures.length) {
    console.log('\n失败项：')
    for (const f of failures) console.log(`  - ${f}`)
  }
  console.log('='.repeat(64))
  process.exit(fail === 0 ? 0 : 1)
}

main().catch((e) => {
  console.error('\n[致命] ' + (e && e.stack ? e.stack : String(e)))
  process.exit(1)
})
