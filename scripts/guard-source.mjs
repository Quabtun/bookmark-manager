/**
 * 源码污染守卫（批 2 期间引入）。
 *
 * 背景：`src/stores/bookmarks.js` 已被外部进程**四次**污染，模式完全一致——
 * 在文件末尾追加多余的 `})`（第一次 1 个，第四次 2 个 + 空行），导致 rollup
 * 解析失败、`vite build --mode tauri` 挂掉、vitest 收集失败。已排除项目内
 * 脚本（scripts/ 下无任何写该文件的代码）；进程级侦查未能确凿锁定嫌疑人
 * （ZCode / Codex 无本项目痕迹，TRAE SOLO CN 活跃但无直接证据），疑似某个
 * AI 编辑器会话的「语法修复」缓存在空闲期写回 —— 它以为文件缺闭合括号，
 * 每次检查都补一个，越补越坏。
 *
 * 本守卫用**append-only 判据**精确识别这种污染并自动还原：
 *   工作区内容（规范化 CRLF→LF 后）以 git HEAD 内容为**前缀**，且多出来的
 *   尾巴只由 `})` 和空白组成 ⇒ 污染，git restore 并红字告警。
 * 任何不满足该形状的差异（真实的用户编辑、其他损坏）一律**不动**，
 * 只继续后续构建 —— 守卫绝不碰真实改动。
 *
 * 挂钩（见 package.json）：pretest:unit / prebuild* / predev* / pretauri:dev /
 * pretauri:build。注意：直接 `npx vite build` 不经过 npm 钩子，不在覆盖范围。
 *
 * 用法：node scripts/guard-source.mjs（无参数；被 pre 钩子调用，失败不阻塞）
 */
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

// CI 只做构建与测试：本地 IDE 污染恢复逻辑不应在流水线中触碰工作区
if (process.env.CI) process.exit(0)

/** 守卫名单：出现过的重灾区排最前；要加新文件往这里追加即可 */
const GUARD_FILES = ['src/stores/bookmarks.js']

/** 规范化行尾，规避 Windows CRLF 与 git autocrlf 的来回转换 */
const lf = (s) => s.replace(/\r\n/g, '\n')

/**
 * 判定工作区内容是否为「HEAD 内容 + 末尾追加垃圾」的污染形态。
 * @returns {boolean} true = 确认污染
 */
function isAppendPollution(headLf, workLf) {
  if (!workLf.startsWith(headLf)) return false
  const tail = workLf.slice(headLf.length)
  // 尾巴必须非空，且只由零个或多个「空白包裹的 })」加空白组成
  return tail.length > 0 && /^(?:\s*\}\))+\s*$/.test(tail)
}

let restored = 0
for (const rel of GUARD_FILES) {
  const abs = path.join(ROOT, rel)
  let work
  try {
    work = fs.readFileSync(abs, 'utf8')
  } catch {
    continue // 文件不存在（未创建/已改名）——不归守卫管
  }
  let head
  try {
    head = execFileSync('git', ['show', `HEAD:${rel.replace(/\\/g, '/')}`], {
      cwd: ROOT,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    })
  } catch {
    continue // 不在 HEAD（新文件）/ 非 git 环境 —— 不归守卫管
  }
  if (isAppendPollution(lf(head), lf(work))) {
    try {
      execFileSync('git', ['restore', '--', rel], { cwd: ROOT, stdio: 'ignore' })
      restored++
      const now = new Date().toISOString()
      console.error(
        `\n\x1b[31m[guard] ⚠️ 检测到 ${rel} 被外部污染（末尾追加多余的 \`}\`），已自动还原到 HEAD 版本。\x1b[39m\n` +
        `\x1b[33m[guard] 记录时间：${now}。污染源疑似某个 AI 编辑器会话在空闲期写回——\n` +
        `请检查已打开本项目的 IDE（TRAE SOLO / ZCode 等），关闭或裁决其针对该文件的未完成编辑。\x1b[39m\n`,
      )
      // 留痕：守卫日志（append-only），便于事后与 IDE 操作时间线对账
      const logDir = path.join(ROOT, '.workbuddy')
      fs.mkdirSync(logDir, { recursive: true })
      fs.appendFileSync(
        path.join(logDir, 'guard-pollution.log'),
        `${now} ${rel} restored (${Buffer.byteLength(work)}B -> HEAD)\n`,
      )
    } catch (e) {
      console.error(`[guard] 还原失败，请手动执行: git restore ${rel} —— ${e.message}`)
    }
  }
}
process.exit(0) // 守卫永不阻塞构建；真实问题由后续构建/测试自己暴露
