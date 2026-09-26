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

export default defineConfig({
  // 缓存目录固定到仓库内：CI / 受限环境的临时目录可能不可写
  cacheDir: 'node_modules/.vitest-cache',
  test: {
    include: ['test/paneFilter.spec.js', 'test/bookmarksPane.spec.js'],
    environment: 'node',
    reporters: ['default'],
    // 单 worker 串行：并行 worker 会并发写 vite-node 的结果缓存，
    // 在受限环境（临时目录不可写）下会抛 EPERM 并吞掉整个文件的测试结果
    fileParallelism: false
  }
})
