/**
 * 任务状态栏纯函数：单次自动续跑与按当前任务取进度。
 */

/** 当前任务的百分比（0–100），非法值回退 0，切换多任务时不再沿用主任务进度。 */
export function jobPercentOf(job) {
  const value = Number(job?.percent)
  return Math.min(100, Math.max(0, Number.isFinite(value) ? value : 0))
}

/**
 * 仅允许在首次加载后自动续跑一次。
 * 之后用户手动暂停（status 变回 paused）也绝不再被自动恢复。
 * @param {{tried:boolean, enabled?:boolean}} state
 * @param {Array<{id:string,kind:string,status:string}>} jobs
 * @param {(id:string)=>void} resume
 * @returns {object|null} 被续跑的任务
 */
export function runAutoResumeOnce(state, jobs, resume) {
  if (!state || state.tried) return null
  state.tried = true
  if (state.enabled === false) return null
  const paused = (jobs || []).find((item) => item.kind === 'inspect' && item.status === 'paused')
  if (!paused) return null
  resume?.(paused.id)
  return paused
}
