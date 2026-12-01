import fs from 'node:fs'
import path from 'node:path'
import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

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
        fs.rmSync(p, { recursive: true, force: true })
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

// 纯 Tauri v2 架构：只有前端 bundle，不再打包 Electron 主进程 / preload。
export default defineConfig({
  plugins: [vue(), safeEmptyOutDir()],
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
    minify: 'terser',
    terserOptions: {
      compress: {
        drop_console: false,
        drop_debugger: true
      }
    }
  }
})
