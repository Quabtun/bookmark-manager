/**
 * Vitest 配置（P2-05）。
 *
 * 约束：
 *  - 只收集 `test/*.spec.js`（现有的 `test/*.test.mjs` 走 `node --test`，
 *    两者语法不同，不能混在同一个 runner 里）。
 *  - `environment: 'node'`：被测对象是纯函数与 Pinia store，不需要 DOM。
 *  - **不触碰 `vite.config.js`**，因此 `npx vite build` 的产物不受任何影响。
 */
import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
  // 仅用于把 .vue 组件编译进测试（现有纯函数测试不受影响）
  plugins: [vue()],
  // 缓存目录固定到仓库内：CI / 受限环境的临时目录可能不可写
  cacheDir: 'node_modules/.vitest-cache',
  test: {
    include: [
      'test/workbench.spec.js',
      'test/workspace.spec.js',
      'test/folderState.spec.js',
      'test/virtualList.spec.js',
      'test/folderDrop.spec.js',
      'test/security.spec.js',
      'test/bookmarksReload.spec.js',
      'test/regression.spec.js',
      'test/dragDrop.spec.js',
      'test/contextMenu.spec.js',
      'test/enrichment.spec.js',
      'test/proxySettings.spec.js',
      'test/siteInspect.spec.js',
      'test/frontendU2.spec.js',
      'test/frontendU4.spec.js',
      'test/themeToggle.spec.js',
      'test/securityModel.spec.js',
      'test/finalF.spec.js',
      'test/sFix.spec.js',
      'test/linkDiagnosis.spec.js',
      'test/l3f.spec.js',
      'test/batchOps.spec.js',
      'test/browserSync.spec.js'
    ],
    environment: 'node',
    reporters: ['default'],
    // 单 worker 串行：并行 worker 会并发写 vite-node 的结果缓存，
    // 在受限环境（临时目录不可写）下会抛 EPERM 并吞掉整个文件的测试结果
    fileParallelism: false
  }
})
