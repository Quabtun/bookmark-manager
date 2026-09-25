/**
 * 为 Tauri 打包准备 Node 侧车资源
 *
 * 产物：src-tauri/resources/backend/
 *   node.exe        便携 Node 运行时（首次从当前 Node 复制）
 *   sidecar/*.mjs   侧车协议宿主 + Electron 垫片
 *   electron/main/  原主进程逻辑（零改动复用）
 *   node_modules/   运行时依赖（maxmind 等）
 *
 * tauri.conf.json 的 bundle.resources 需包含 "../resources"，
 * 运行时 Rust 会优先从资源目录的 backend/node-host.mjs 启动。
 */
import fs from 'node:fs'
import path from 'node:path'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const DEST = path.join(ROOT, 'src-tauri', 'resources', 'backend')

/**
 * 增量同步目录：只覆盖/新增源文件，并删除目标里已不存在的文件。
 * 不整目录 rmrf —— 目录内通常有数百上千个文件（node_modules、node.exe），
 * 批量删除既慢又容易触发环境的批量删除保护。
 */
function syncDir(src, dst) {
  fs.mkdirSync(dst, { recursive: true })
  const srcNames = new Set(fs.readdirSync(src))
  for (const e of fs.readdirSync(dst, { withFileTypes: true })) {
    if (srcNames.has(e.name)) continue
    const d = path.join(dst, e.name)
    if (e.isDirectory()) fs.rmSync(d, { recursive: true, force: true })
    else fs.rmSync(d, { force: true })
  }
  for (const name of srcNames) {
    const s = path.join(src, name)
    const d = path.join(dst, name)
    if (fs.statSync(s, { throwIfNoEntry: false })?.isDirectory()) syncDir(s, d)
    else fs.copyFileSync(s, d)
  }
}
const ok = (m) => console.log('  ✓ ' + m)
const warn = (m) => console.log('  ! ' + m)

console.log('[prepare-tauri] 目标目录:', DEST)
fs.mkdirSync(DEST, { recursive: true })

// 1. 侧车脚本
syncDir(path.join(ROOT, 'sidecar'), path.join(DEST, 'sidecar'))
ok('sidecar/')

// 2. 主进程逻辑
syncDir(path.join(ROOT, 'electron', 'main'), path.join(DEST, 'electron', 'main'))
ok('electron/main/')

// 3. 运行时 package.json（type: module 必须保留，主进程是 ESM）
const pkg = JSON.parse(fs.readFileSync(path.join(ROOT, 'package.json'), 'utf8'))
fs.writeFileSync(
  path.join(DEST, 'package.json'),
  JSON.stringify(
    {
      name: pkg.name + '-backend',
      version: pkg.version,
      private: true,
      type: 'module',
      dependencies: { maxmind: pkg.dependencies?.maxmind || '^4.3.20' }
    },
    null,
    2
  )
)
ok('package.json (type: module)')

// 4. 运行时依赖
//
// 优先从项目根 node_modules 直接复制依赖树（离线、秒级、不依赖 npm 可执行文件）；
// 只有在复制不到时才回退到 npm install。
const RUNTIME_DEPS = ['maxmind']
const copied = new Set()

function resolveDir(name, fromDir) {
  // 依次在 fromDir/node_modules、逐级向上查找（兼容 npm 扁平化与嵌套安装）
  let dir = fromDir
  for (;;) {
    const cand = path.join(dir, 'node_modules', name)
    if (fs.existsSync(path.join(cand, 'package.json'))) return cand
    const parent = path.dirname(dir)
    if (parent === dir) return null
    dir = parent
  }
}
function copyModule(name, fromDir) {
  const src = resolveDir(name, fromDir)
  if (!src) return false
  const key = path.resolve(src)
  if (copied.has(key)) return true
  copied.add(key)
  const dst = path.join(DEST, 'node_modules', name)
  syncDir(src, dst)
  // 递归复制运行时依赖
  const pj = JSON.parse(fs.readFileSync(path.join(src, 'package.json'), 'utf8'))
  for (const dep of Object.keys(pj.dependencies || {})) {
    if (!copyModule(dep, src)) warn(`缺失传递依赖 ${dep}（被 ${name} 依赖）`)
  }
  return true
}

let allCopied = true
for (const dep of RUNTIME_DEPS) {
  if (copyModule(dep, ROOT)) ok(`node_modules/${dep}/`)
  else {
    allCopied = false
    warn(`未找到依赖 ${dep}`)
  }
}

if (!allCopied) {
  try {
    execFileSync('npm', ['install', '--omit=dev', '--no-audit', '--no-fund', '--loglevel=error'], {
      cwd: DEST,
      stdio: 'inherit',
      shell: process.platform === 'win32'
    })
    ok('node_modules/ (npm install 回退)')
  } catch (e) {
    warn('依赖安装失败，GeoIP(mmdb) 可能不可用：' + e.message.split('\n')[0])
  }
}

// 5. 便携 Node 运行时
const nodeTarget = path.join(DEST, process.platform === 'win32' ? 'node.exe' : 'node')
if (fs.existsSync(nodeTarget)) {
  ok('node 运行时已存在，跳过复制')
} else {
  try {
    fs.copyFileSync(process.execPath, nodeTarget)
    ok('node 运行时（从 ' + process.execPath + ' 复制）')
  } catch (e) {
    warn('未能复制 Node 运行时，打包后需自备：' + nodeTarget)
  }
}

// 6. 同步 target/<profile>/resources/backend 运行时副本
//
// 背景（M2 类问题的根因）：运行时侧车目录由 bridge.rs::backend_dir() 解析，
// 候选之一是 <exe 同级>/resources/backend，也就是
// src-tauri/target/<profile>/resources/backend。这份副本是 Tauri 在构建期从
// src-tauri/resources 复制过去的，而该复制只看 Rust 侧是否重建 —— 只改了 JS
// 后端源码时副本会静默停留在旧版本，表现为「单一写入者永远不生效」且副本里
// 残留已废止的环境变量名。这里显式镜像一次代码目录，把这个 bug 类别消掉。
//
// 只镜像我们自己维护的代码（sidecar/、electron/、package.json）：
// node_modules/ 与 node.exe 是运行时依赖，不随源码改动，重复复制代价大且无收益。
const targetRoot = path.join(ROOT, 'src-tauri', 'target')
if (fs.existsSync(targetRoot)) {
  for (const entry of fs.readdirSync(targetRoot, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue
    const copy = path.join(targetRoot, entry.name, 'resources', 'backend')
    // 只处理已存在的副本，不在 target 下凭空新建 backend（避免污染构建产物）
    if (!fs.existsSync(path.join(copy, 'electron', 'main', 'store.js'))) continue
    syncDir(path.join(DEST, 'sidecar'), path.join(copy, 'sidecar'))
    syncDir(path.join(DEST, 'electron'), path.join(copy, 'electron'))
    fs.copyFileSync(path.join(DEST, 'package.json'), path.join(copy, 'package.json'))
    ok(`target/${entry.name}/resources/backend/`)
  }
}

console.log('[prepare-tauri] 完成。')
