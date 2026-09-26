import { app } from 'electron'
import fs from 'node:fs'
import path from 'node:path'

// 路径变量（可通过 setDataDir 重载）
let DATA_DIR, PREVIEWS_DIR, IMAGES_DIR, FAVICONS_DIR
const FILES = { bookmarks: '', categories: '', settings: '', snapshots: '', credentials: '', cookies: '' }

function reloadPaths(customDir) {
  DATA_DIR = customDir || app.getPath('userData')
  PREVIEWS_DIR = path.join(DATA_DIR, 'previews')
  IMAGES_DIR = path.join(PREVIEWS_DIR, 'images')
  FAVICONS_DIR = path.join(DATA_DIR, 'favicons')
  // 原地更新 FILES 对象（保持引用一致，其他模块的 import 才能看到变化）
  Object.assign(FILES, {
    bookmarks:   path.join(DATA_DIR, 'bookmarks.json'),
    categories:  path.join(DATA_DIR, 'categories.json'),
    settings:    path.join(DATA_DIR, 'settings.json'),
    snapshots:   path.join(DATA_DIR, 'snapshots.json'),
    credentials: path.join(DATA_DIR, 'credentials.enc'),
    cookies:     path.join(DATA_DIR, 'cookies.enc')
  })
}

// 初始化默认路径（app.getPath('userData') 已包含应用名，不需要再拼接）
const DEFAULT_DATA_DIR = app.getPath('userData')
reloadPaths(DEFAULT_DATA_DIR)

// 尝试从已有设置恢复自定义数据目录
try {
  const settingsPath = path.join(DEFAULT_DATA_DIR, 'settings.json')
  if (fs.existsSync(settingsPath)) {
    const raw = fs.readFileSync(settingsPath, 'utf8')
    if (raw.trim()) {
      const s = JSON.parse(raw)
      if (s.dataDir && s.dataDir !== DEFAULT_DATA_DIR && fs.existsSync(s.dataDir)) {
        reloadPaths(s.dataDir)
      }
    }
  }
} catch { /* keep default */ }

// ---------------------------------------------------------------------------
// Tauri 双模：Rust 单一写入者 + Node 只读镜像（INV-1 ~ INV-4）
//
// Rust 启动时读 BM_RUST_DOMAINS 决定接管哪些域，并把**同一个值**连同解析后的
// 清单（BM_RUST_DOMAINS_OWNED）通过 Command::env() 传给侧车。
// 因此这里与 Rust 的判定天然同源，不可能出现「Rust 接管了但 Node 还在写」。
//
// 铁律：
//   1. saveXxx() 只在「__BM_HOST__ 可用 且 域已接管」时走 RPC；
//   2. Rust 回 owned:false（未接管）→ 静默回退 fs；
//   3. RPC 抛错 → 向上抛（由 safeHandle 捕获成 {error}），绝不再写 fs；
//   4. 任何情况下不得两边都写。
// ---------------------------------------------------------------------------
const ALL_KINDS = ['bookmarks', 'categories', 'settings']

function parseOwnedSpec(spec) {
  const s = String(spec == null ? '' : spec).trim().toLowerCase()
  if (!s || s === 'none' || s === 'off' || s === 'false' || s === '0') return []
  if (s === 'all' || s === '*') return ALL_KINDS.slice()
  return s.split(',').map((x) => x.trim()).filter((x) => ALL_KINDS.includes(x))
}

// Rust 解析后的清单一优先；缺失时（手动跑侧车 / 单测）退回自行解析原始开关值。
const OWNED_KINDS = new Set(
  process.env.BM_RUST_DOMAINS_OWNED !== undefined
    ? String(process.env.BM_RUST_DOMAINS_OWNED || '')
        .split(',')
        .map((x) => x.trim())
        .filter((x) => ALL_KINDS.includes(x))
    : parseOwnedSpec(process.env.BM_RUST_DOMAINS)
)

/**
 * 宿主反向 RPC 是否可用（Electron 路径恒为 false → 行为逐字不变）。
 *
 * 导出给 screenshot.js 做「Tauri 侧车下截图不可用」的止损判定：
 * 侧车的 `capturePage()` 返回空 Buffer，`image.toPNG()` 会抛 TypeError，
 * 与其白等 3 秒再失败，不如在入口直接返回不可用。
 */
export function hostAvailable() {
  return typeof globalThis.__BM_HOST__ === 'function'
}

/** 该域是否已由 Rust 接管写盘权 */
export function isDomainOwnedByRust(kind) {
  return OWNED_KINDS.has(kind)
}

/** 已接管域清单（诊断用） */
export function getRustOwnedDomains() {
  return [...OWNED_KINDS]
}

/**
 * 请求 Rust 写盘。
 * @returns {Promise<boolean>} true=Rust 已写入；false=Rust 未接管该域，调用方应回退 fs
 */
async function hostWrite(kind, data) {
  const r = await globalThis.__BM_HOST__('store.write', { kind, data })
  if (r && r.owned === true) {
    if (r.ok !== true) throw new Error('Rust 写入失败: ' + kind)
    return true
  }
  return false
}

/**
 * 通用宿主反向 RPC（批 2）。
 *
 * hostWrite 只覆盖「整域替换」一种形态；导入/快照恢复的复合操作
 * （去重 → 建分类 → 追加 / 整表替换 / 按 mapping 改 categoryId）必须整体
 * 在 Rust 域锁内完成，否则「Node 读镜像 → 改 → Rust 写」与 Rust 侧并发写
 * 互相覆盖（见 qa_e2e::t05b_host_path_fork_is_real）。侧车据此调用
 * `io.importBatch` / `io.importReplace` / `snap.restoreCategories` 三个方法
 * （cmds.rs handle_host），由调用方保证「域已接管」——未接管时走各自的
 * 旧路径（Node 域锁自洽），不经过本函数。
 *
 * @param {string} method cmds.rs handle_host 分发表里的方法名
 * @param {object} params
 * @returns {Promise<any>} Rust 的返回值（业务失败是 {error}，与 IPC 语义一致）
 */
export async function hostCall(method, params) {
  if (!hostAvailable()) throw new Error('宿主反向 RPC 不可用（非侧车环境）')
  return globalThis.__BM_HOST__(method, params)
}

// ---- 域级事务锁 ----
//
// saveXxx() 改成 async 后，「loadXxx() → mutate → await saveXxx()」这个读-改-写序列里
// 出现了一个 yield 点：并发的 IPC handler 会各自基于同一份**旧快照**做全量覆盖写，
// 后写的覆盖先写的 → 静默丢更新。改动之前 saveXxx 是同步的，整段在同一个 tick 内
// 原子完成，不存在这个窗口。
//
// 这里用「按域串行的 Promise 链」把整段读-改-写重新变回临界区。
// 注：锁不可重入 —— 同一域的临界区内不得再 await 本域的另一个事务
// （fire-and-forget 的富化回调除外，它们不 await，只会排队等待，不会死锁）。
const DOMAIN_ORDER = ['bookmarks', 'categories', 'settings']

/** 极简异步互斥量（Promise 链实现，不引入依赖） */
class AsyncMutex {
  constructor() {
    this.tail = Promise.resolve()
  }

  /** 取得锁；返回 release 函数，调用方必须用 try/finally 保证释放 */
  async lock() {
    const prev = this.tail
    let release = () => {}
    const gate = new Promise((resolve) => { release = resolve })
    // 前一个事务失败也要放行后一个，故两个回调都返回 gate
    this.tail = prev.then(() => gate, () => gate)
    await prev.catch(() => {})
    return release
  }
}

const DOMAIN_MUTEXES = new Map(DOMAIN_ORDER.map((k) => [k, new AsyncMutex()]))

/**
 * 域事务锁的「开发/验收旁路开关」变量名。
 *
 * 这是一个**会关掉全部写事务锁**的开关（一旦生效，B1 的并发丢更新会原样复现），
 * 因此命名必须与生产语义区隔（BM_DEV_*），且生效时必须打 stderr 告警 ——
 * 静默失效比没有开关危险得多。
 */
const ENV_TX_LOCK_BYPASS = 'BM_DEV_DISABLE_TX_LOCK'
let txLockBypassWarned = false

/** 是否旁路事务锁（仅验收用；生产环境不应设置该变量） */
function txLockBypassed() {
  if (process.env[ENV_TX_LOCK_BYPASS] !== '1') return false
  if (!txLockBypassWarned) {
    txLockBypassWarned = true
    console.error(
      `[store][WARN] ${ENV_TX_LOCK_BYPASS}=1 —— 域事务锁已旁路，并发写会丢更新！` +
      '该开关仅用于验收复现，切勿在生产环境设置。'
    )
  }
  return true
}

/**
 * 在域事务锁内执行 task —— 凡「读全量 → 改 → 写全量」的代码段都必须包在这里。
 *
 * @param {string|string[]} kinds 涉及的域；多域时按 DOMAIN_ORDER 固定顺序加锁，避免死锁
 * @param {() => (Promise<any>|any)} task 临界区
 * @returns {Promise<any>} task 的返回值
 */
export async function withDomainTx(kinds, task) {
  const ordered = [...new Set(
    (Array.isArray(kinds) ? kinds : [kinds]).filter((k) => DOMAIN_MUTEXES.has(k))
  )].sort((a, b) => DOMAIN_ORDER.indexOf(a) - DOMAIN_ORDER.indexOf(b))
  const releases = []
  try {
    // 旁路开关仅用于验收：关掉锁以复现「修复前」的丢更新
    // （scripts/verify-phase2.mjs 场景 C 会从 20/20 掉到 2/20），
    // 证明该回归用例确实有效。生效时会打 stderr 告警，不会静默失效。
    if (!txLockBypassed()) {
      for (const kind of ordered) releases.push(await DOMAIN_MUTEXES.get(kind).lock())
    }
    return await task()
  } finally {
    // 逆序释放
    for (let i = releases.length - 1; i >= 0; i--) releases[i]()
  }
}

/**
 * 双模 JSON 写：
 *   - Tauri 且域已接管且目标文件正是该域文件 → 请求 Rust 写
 *   - 否则（Electron / 未接管 / 目标文件不是域文件，如默认目录下的 settings 指针）→ fs 写
 */
async function writeJsonDual(kind, filePath, data) {
  if (hostAvailable() && OWNED_KINDS.has(kind) && filePath === FILES[kind]) {
    // owned:false 时 Rust 未接管 → 静默回退 fs，不构成双写
    if (await hostWrite(kind, data)) return
  }
  writeJSON(filePath, data)
}

/**
 * 把当前数据目录同步给 Rust（切换 dataDir 后必须调用，否则两侧写到不同目录）。
 *
 * Electron 路径（无宿主）直接返回 null，保持原行为。
 * 宿主可用但同步失败时**必须向上抛**：若静默吞掉，Rust 会继续指向旧目录，
 * 而 Node 已经切到新目录 —— 两侧分叉且前端还收到 {ok:true}，属于静默数据错位。
 * 抛出后由 safeHandle 转成 {error}，调用方（dataDir:set/reset）不会继续写盘。
 */
export async function syncDataDirToHost(target = DATA_DIR) {
  if (!hostAvailable()) return null
  return await globalThis.__BM_HOST__('store.setDataDir', { path: target })
}

export function getDataDir() { return DATA_DIR }
export async function saveDataDirPreference(dataDir = DATA_DIR) {
  const settingsPath = path.join(DEFAULT_DATA_DIR, 'settings.json')
  const current = readJSON(settingsPath, {})
  // DEFAULT_DATA_DIR === DATA_DIR 时该路径就是被接管的 settings.json，
  // 走双模；自定义目录时它是「默认目录下的指针文件」，Rust 不碰，走 fs。
  await writeJsonDual('settings', settingsPath, {
    ...current,
    dataDir: dataDir === DEFAULT_DATA_DIR ? '' : dataDir
  })
}
export async function setDataDir(newPath) {
  if (!newPath) return false
  const parent = path.dirname(newPath)
  if (!fs.existsSync(parent)) {
    try { fs.mkdirSync(parent, { recursive: true }) } catch { return false }
  }
  if (!fs.existsSync(newPath)) {
    try { fs.mkdirSync(newPath, { recursive: true }) } catch { return false }
  }
  reloadPaths(newPath)
  await syncDataDirToHost(newPath)
  return true
}

function ensureDirs() {
  for (const d of [DATA_DIR, PREVIEWS_DIR, IMAGES_DIR, FAVICONS_DIR]) {
    if (!fs.existsSync(d)) fs.mkdirSync(d, { recursive: true })
  }
}

export { ensureDirs }

export function writeFileAtomic(filePath, content) {
  ensureDirs()
  const dir = path.dirname(filePath)
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true })
  const tmp = filePath + '.tmp-' + process.pid + '-' + Date.now() + '-' + Math.random().toString(36).slice(2, 8)
  const fd = fs.openSync(tmp, 'w')
  try {
    fs.writeSync(fd, content, null, 'utf8')
    fs.fsyncSync(fd)
  } finally {
    fs.closeSync(fd)
  }
  // Windows 上 rename 可能因文件被其他进程占用而失败，回退为 copy + unlink
  try {
    fs.renameSync(tmp, filePath)
  } catch {
    fs.copyFileSync(tmp, filePath)
    try { fs.unlinkSync(tmp) } catch { /* ignore cleanup failure */ }
  }
}

export function readJSON(filePath, fallback) {
  try {
    if (!fs.existsSync(filePath)) return fallback
    const raw = fs.readFileSync(filePath, 'utf8')
    if (!raw.trim()) return fallback
    return JSON.parse(raw)
  } catch (e) {
    console.error('readJSON error', filePath, e.message)
    try {
      const corruptPath = `${filePath}.corrupt-${Date.now()}`
      fs.copyFileSync(filePath, corruptPath)
      console.error('readJSON backup created', corruptPath)
    } catch { /* preserve the original failure if backup is unavailable */ }
    return fallback
  }
}

export function writeJSON(filePath, data) {
  writeFileAtomic(filePath, JSON.stringify(data, null, 2))
}

export { DATA_DIR, PREVIEWS_DIR, IMAGES_DIR, FAVICONS_DIR, FILES, DEFAULT_DATA_DIR }

// ---- 默认值 ----
const DEFAULT_SETTINGS = {
  theme: 'system',
  defaultBrowser: { preset: 'system', path: '' },
  previewCacheLimitMB: 200,
  geoip: {
    cityMmdbPath: '',
    asnMmdbPath: '',
    allowOnlineFallback: true
  },
  autoValidate: {
    onStartup: false,
    intervalDays: 7
  },
  proxy: {
    enabled: false,
    host: '',
    port: '',
    type: 'http',  // http | socks5
    username: '',
    password: ''
  },
  whois: {
    onlineFallback: true
  },
  backup: {
    enabled: false,
    intervalMinutes: 60,  // 60 = 1小时
    dir: ''
  },
  autoCheckUpdate: true,
  silentDownload: false,
  dataDir: ''
}

const DEFAULT_CATEGORIES = [
  { id: 'cat-dev',     name: '开发',   icon: '💻', color: '#3563ff', order: 0, parentId: null, tags: ['GitHub', '开源', '编程', '前端', '后端', 'API', '框架', '代码'] },
  { id: 'cat-design',  name: '设计',   icon: '🎨', color: '#ec4899', order: 1, parentId: null, tags: ['UI', 'UX', '图标', '配色', '素材', 'Figma', 'Sketch', '灵感'] },
  { id: 'cat-study',   name: '学习',   icon: '📚', color: '#10b981', order: 2, parentId: null, tags: ['教程', '课程', '文档', '百科', '考试', '笔记'] },
  { id: 'cat-tools',   name: '工具',   icon: '🛠️', color: '#f59e0b', order: 3, parentId: null, tags: ['在线工具', '转换', '生成器', '下载', '效率', '网盘'] },
  { id: 'cat-social',  name: '社交',   icon: '💬', color: '#06b6d4', order: 4, parentId: null, tags: ['社区', '论坛', '微博', 'Twitter', 'Discord', 'Telegram'] },
  { id: 'cat-news',    name: '新闻',   icon: '📰', color: '#ef4444', order: 5, parentId: null, tags: ['资讯', '头条', '日报', '科技', '财经'] },
  { id: 'cat-shop',    name: '购物',   icon: '🛒', color: '#8b5cf6', order: 6, parentId: null, tags: ['淘宝', '京东', '拼多多', '亚马逊', '优惠', '折扣'] },
  { id: 'cat-fun',     name: '娱乐',   icon: '🎮', color: '#f43f5e', order: 7, parentId: null, tags: ['游戏', '视频', '电影', '音乐', '动漫', '直播', '小说'] },
  { id: 'cat-other',   name: '其他',   icon: '📦', color: '#64748b', order: 8, parentId: null, tags: [] }
]

// ---- 业务存取 ----
// 读：保持 fs 同步读，一行不改（INV-3 只读镜像 —— 磁盘永远是 Rust 刚写完的最新快照）
export function loadBookmarks() {
  return readJSON(FILES.bookmarks, [])
}
// 写：双模 async（Tauri 且域已接管 → 请求 Rust 写；否则 fs 写）
export async function saveBookmarks(list) {
  await writeJsonDual('bookmarks', FILES.bookmarks, list)
}

export function loadCategories() {
  const cats = readJSON(FILES.categories, null)
  // 仅当分类文件不存在或格式非法时才使用默认分类；
  // 若文件存在但用户已清空/删除所有分类，则尊重用户选择，不再自动重建默认分类
  if (cats === null || !Array.isArray(cats)) return DEFAULT_CATEGORIES
  // 合并预设标签：如果旧分类没有 tags 字段，从默认值补充
  return cats.map((c) => {
    const def = DEFAULT_CATEGORIES.find((d) => d.id === c.id)
    return { ...c, tags: c.tags || (def ? def.tags : []) }
  })
}
export async function saveCategories(cats) {
  await writeJsonDual('categories', FILES.categories, cats)
}

export function loadSettings() {
  const s = readJSON(FILES.settings, {})
  return {
    ...DEFAULT_SETTINGS,
    ...s,
    defaultBrowser: { ...DEFAULT_SETTINGS.defaultBrowser, ...(s.defaultBrowser || {}) },
    geoip: { ...DEFAULT_SETTINGS.geoip, ...(s.geoip || {}) },
    autoValidate: { ...DEFAULT_SETTINGS.autoValidate, ...(s.autoValidate || {}) },
    proxy: { ...DEFAULT_SETTINGS.proxy, ...(s.proxy || {}) }
  }
}
export async function saveSettings(settings) {
  // 确保 dataDir 被记录（用于下次启动恢复自定义目录）
  settings.dataDir = DATA_DIR
  await writeJsonDual('settings', FILES.settings, settings)
}

export function loadSnapshots() {
  return readJSON(FILES.snapshots, [])
}
export function saveSnapshots(list) {
  writeJSON(FILES.snapshots, list)
}
