/**
 * 锁屏空闲计时守卫（纯函数，便于单测）。
 *
 * 语义：只有「锁屏已启用 + 已设置密码 + 当前处于解锁态」才启动 5 分钟空闲计时。
 * 旧实现误判 `settings.lockActive`（解锁时为 false），导致自动锁 100% 失效。
 */
export function shouldStartIdleLock(config, lockUnlocked) {
  if (!config) return false
  return config.lockEnabled === true && !!config.lockPassword && lockUnlocked === true
}
