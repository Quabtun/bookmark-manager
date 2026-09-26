/**
 * 带并发上限的异步任务队列（不依赖 Vue / Pinia，可单测）。
 *
 * 被 useImport（导入后补齐元数据，4 并发）与
 * useMaintenance（刷新全部图标，6 并发）共用，避免两处各写一份。
 *
 * @param {Array<Function>} tasks 无参的任务工厂，返回 Promise
 * @param {number} [limit] 并发上限
 * @returns {Promise<Array<any>>} 与 tasks 同序的结果数组（单个任务失败时该位为 undefined）
 */
export function runConcurrent(tasks, limit = 4) {
  const list = Array.isArray(tasks) ? tasks : []
  if (list.length === 0) return Promise.resolve([])
  const max = Math.max(1, Number(limit) || 1)
  return new Promise((resolve) => {
    let idx = 0
    let running = 0
    const results = []
    function pump() {
      while (running < max && idx < list.length) {
        const i = idx
        idx += 1
        running += 1
        Promise.resolve(list[i]())
          .then((r) => { results[i] = r })
          .catch(() => {})
          .finally(() => {
            running -= 1
            pump()
          })
      }
      if (running === 0 && idx >= list.length) resolve(results)
    }
    pump()
  })
}
