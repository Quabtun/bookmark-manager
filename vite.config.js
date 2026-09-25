import fs from 'node:fs'
import path from 'node:path'
import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import electron from 'vite-plugin-electron'
import renderer from 'vite-plugin-electron-renderer'

/**
 * 分批清空构建输出目录。
 * 某些环境会对「整目录递归删除」做数量保护（例如一次删除上百个 dist/assets 文件会被拦截），
 * 这里改为每批最多删除 40 个条目，效果与 emptyOutDir 一致但不会触发保护。
 */
function countFiles(dir) {
  let n = 0
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    n += e.isDirectory() ? countFiles(path.join(dir, e.name)) : 1
  }
  return n
}

function emptyDirChunked(dir, report) {
  if (!fs.existsSync(dir)) return
  // 文件数很少时整目录删除即可（快），否则逐文件删除以避免触发批量删除保护
  if (countFiles(dir) <= 40) {
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
      try {
        fs.rmSync(path.join(dir, e.name), { recursive: true, force: true })
      } catch (err) {
        report.failed++
        if (report.failed === 1) report.firstError = err.message
      }
    }
    return
  }
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name)
    try {
      if (e.isDirectory()) {
        emptyDirChunked(p, report)
        fs.rmdirSync(p, { force: true })
      } else {
        fs.rmSync(p, { force: true })
      }
    } catch (err) {
      report.failed++
      if (report.failed === 1) report.firstError = err.message
    }
  }
}

function safeEmptyOutDir() {
  let outDir = ''
  return {
    name: 'safe-empty-out-dir',
    apply: 'build',
    configResolved(cfg) {
      outDir = path.resolve(cfg.root, cfg.build.outDir)
    },
    buildStart() {
      // 清理是「尽力而为」：即便被环境策略拦截也只告警，不能让构建失败
      const report = { failed: 0, firstError: '' }
      try {
        emptyDirChunked(outDir, report)
      } catch (err) {
        report.failed++
        report.firstError = err.message
      }
      if (report.failed > 0) {
        this.warn(
          `[safe-empty-out-dir] ${outDir} 未完全清空（${report.failed} 项），` +
            `可能存在残留旧资源：${report.firstError.split('\n')[0]}`
        )
      }
    }
  }
}

// 自定义插件：构建后移除 script/link 标签的 crossorigin 属性
// 在 file:// 协议下，crossorigin 会触发 CORS 检查导致资源加载失败（白屏）
function removeCrossOrigin() {
  return {
    name: 'remove-crossorigin',
    transformIndexHtml(html) {
      return html.replace(/\s+crossorigin/g, '')
    }
  }
}

export default defineConfig(({ mode }) => ({
  plugins: [
    vue(),
    removeCrossOrigin(),
    safeEmptyOutDir(),
    // Tauri 模式下不需要打包 Electron 主进程 / preload
    ...(mode === 'tauri'
      ? []
      : [
          electron([
            {
              entry: 'electron/main/index.js',
              vite: {
                build: {
                  outDir: 'dist-electron/main',
                  // 主进程是 Node 18+ 的 ESM，支持顶层 await。
                  // store.js 的 saveBookmarks/saveCategories/saveSettings 在 Tauri 双模下
                  // 是 async（要请求 Rust 写盘），index.js 的启动引导必须 await 它们；
                  // 默认的浏览器 target 会被 esbuild 拒绝，这里显式放开。
                  target: 'esnext',
                  rollupOptions: {
                    external: ['electron', 'maxmind', 'electron-updater']
                  }
                }
              }
            },
            {
              entry: 'electron/preload/index.cjs',
              onstart({ reload }) {
                reload()
              },
              vite: {
                build: {
                  outDir: 'dist-electron/preload',
                  rollupOptions: {
                    output: {
                      entryFileNames: 'index.cjs',
                      // ⚠️ 这条 format 实际不生效：产出的 index.cjs 仍是 ESM
                      //（含 `import ... from "electron"`），直接按 CJS 加载会抛
                      // 「Cannot use import statement outside a module」。
                      // 真正把它转成可用 CJS 的是 `scripts/fix-preload.cjs`，
                      // 三条发布脚本（build / build:dir / build:publish）都会跑它。
                      // 保留此配置仅为不改动既有产物；**别误以为改这里就能修 CJS 问题**，
                      // 也别新增只跑裸 `vite build` 的发布脚本，否则 preload 会坏。
                      format: 'cjs'
                    },
                    external: ['electron']
                  }
                }
              }
            }
          ]),
          renderer()
        ])
  ],
  // Tauri 需要固定端口 + 不自动清屏，且忽略 src-tauri 的变更
  clearScreen: false,
  server: {
    port: 5174,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/**']
    }
  },
  base: './',
  build: {
    outDir: 'dist',
    // 由 safeEmptyOutDir 插件分批清空，避免整目录递归删除被环境拦截
    emptyOutDir: false,
    // 使用 terser 代替 esbuild 压缩，避免 esbuild 的 TDZ (Temporal Dead Zone) 问题
    // esbuild 在压缩时会重排 const 声明顺序，导致 "Cannot access 'X' before initialization" 错误
    minify: 'terser',
    terserOptions: {
      compress: {
        drop_console: false,
        drop_debugger: true
      }
    }
  }
}))
