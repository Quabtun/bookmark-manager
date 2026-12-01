/**
 * 联网深度诊断的可诊断范围（纯函数，便于单测）。
 *
 * 只有异常 / 失效 / 需代理 / 本地未启动的书签值得联网核验：
 * 健康（ok）书签被拉去做深度诊断既慢又毫无意义，属于纯误扫。
 */
export const DIAGNOSE_STATUSES = ['dead', 'warn', 'redirect', 'proxy_required', 'local_offline']

/**
 * 从书签列表筛选出需要联网深度诊断的 id。
 * 回收站 / 归档书签永不参与。
 *
 * @param {Array<{id:string, status?:string, recycled?:boolean, archived?:boolean}>} bookmarks
 * @returns {string[]}
 */
export function diagnoseTargetIds(bookmarks) {
  return (Array.isArray(bookmarks) ? bookmarks : [])
    .filter(
      (b) =>
        b &&
        b.id &&
        !b.recycled &&
        !b.archived &&
        DIAGNOSE_STATUSES.includes(b.status || 'unknown')
    )
    .map((b) => b.id)
}

/**
 * 合并两段诊断历史：按「时间 + 状态 + 状态码 + 通道 + 原因」去重，保留最近 5 条。
 *
 * 本地的旧轨迹与后端返回的新轨迹常有重叠（同一次探测被双方各记一遍），
 * 不去重会让「历史记录」里出现两条完全一样的行。
 *
 * @param {Array} previous 本地已有历史
 * @param {Array} incoming 本次新增历史
 * @returns {Array}
 */
export function mergeHistory(previous, incoming) {
  const seen = new Set()
  const merged = []
  for (const row of [
    ...(Array.isArray(previous) ? previous : []),
    ...(Array.isArray(incoming) ? incoming : [])
  ]) {
    if (!row || typeof row !== 'object') continue
    const key = [
      Number(row.at) || 0,
      String(row.status || ''),
      Number(row.code) || 0,
      String(row.via || ''),
      String(row.reason || '')
    ].join('|')
    if (seen.has(key)) continue
    seen.add(key)
    merged.push(row)
  }
  return merged.slice(-5)
}

/**
 * 两个 URL 规范化后是否指向同一地址（尾斜杠 / 大小写主机差异不算变化）。
 * @param {string} a
 * @param {string} b
 * @returns {boolean}
 */
export function sameUrl(a, b) {
  const normalize = (value) => {
    const text = String(value || '').trim()
    if (!text) return ''
    try {
      const parsed = new URL(text)
      const path = parsed.pathname.replace(/\/+$/, '')
      return `${parsed.protocol}//${parsed.host.toLowerCase()}${path}${parsed.search}`
    } catch {
      return text.replace(/\/+$/, '').toLowerCase()
    }
  }
  const left = normalize(a)
  return !!left && left === normalize(b)
}

/**
 * 由 `validate:one` 的结果构造复检补丁（纯函数，便于单测）。
 *
 * 两条硬约束：
 * 1. 站点恢复「正常」时必须写入 `kind: 'ok'` 诊断，否则检视栏会永远挂着
 *    上一次的「网址已转移 / 确认已关闭」红色横幅；
 * 2. 写 `ok` 诊断时不能丢掉旧的 `history`，否则「历史记录」面板会突然变空。
 *
 * @param {object} target 当前书签（读取旧 history / siteInfo / title）
 * @param {object} result `validate:one` 返回值
 * @param {{now?:number, elapsedMs?:number}} [meta]
 * @returns {object} 可直接交给 bm.update 的补丁
 */
export function recheckPatchOf(target, result, meta = {}) {
  const current = target && typeof target === 'object' ? target : {}
  const source = result && typeof result === 'object' ? result : {}
  const now = Number(meta.now) || Date.now()
  const elapsed = Number(source.ms) || Number(meta.elapsedMs) || 0
  const message = source.statusMessage || source.message || ''
  // `ok` 与 `redirect` 语义完全不同，不能合并成 recovered：
  // - ok 才是「恢复正常」，可以清掉旧建议地址；
  // - redirect 只是跳转，旧 diagnosis / suggestedUrl 仍可能需要保留供用户确认。
  const isOk = source.status === 'ok'
  const isRedirect = source.status === 'redirect'
  const bookmarkUrl = String(current.url || '')
  const remoteTitle = source.remoteTitle || ''
  const titleText = String(current.title || '').trim()
  // 标题为空或本身就是 URL 时不算「标题变更」，避免把用户没改过的标题标脏
  const titleIsUrlLike =
    !titleText || titleText.replace(/\/+$/, '').toLowerCase() === bookmarkUrl.replace(/\/+$/, '').toLowerCase()
  const titleChanged =
    !!remoteTitle &&
    !titleIsUrlLike &&
    titleText.replace(/\s+/g, '').toLowerCase() !== String(remoteTitle).replace(/\s+/g, '').toLowerCase()

  const patch = {
    // IPC 是系统边界：缺 status 时保留原值，绝不把书签状态写成 undefined
    status: source.status || current.status || 'unknown',
    statusCheckedAt: now,
    statusCode: source.code ?? 0,
    responseTime: elapsed,
    statusMessage: message,
    finalUrl: source.finalUrl || bookmarkUrl,
    redirected: source.redirected === true,
    domainChanged: source.domainChanged === true,
    remoteTitle,
    titleChanged,
    serverHeader: source.serverHeader || '',
    remoteIp: source.remoteIp || '',
    lastEnrichedAt: now
  }

  if (source.diagnosis && typeof source.diagnosis === 'object') {
    // 后端 `validate:one` 不带 bookmarkId，返回的 diagnosis 没有历史记录：
    // 直接替换会把本地 `history` 整段清空，必须把旧轨迹合并回来。
    const probeRow = {
      at: now,
      status: patch.status,
      code: Number(patch.statusCode) || 0,
      ms: elapsed,
      via: source.diagnosis.via || 'direct',
      reason: source.diagnosis.kind || patch.status
    }
    const incoming = Array.isArray(source.diagnosis.history) ? source.diagnosis.history : [probeRow]
    patch.diagnosis = {
      ...source.diagnosis,
      history: mergeHistory(current.diagnosis?.history, incoming)
    }
  } else if (isOk) {
    // 真正恢复「正常」：写 ok 诊断并保留旧轨迹
    patch.diagnosis = {
      kind: 'ok',
      via: 'direct',
      summary: message || '正常',
      history: mergeHistory(current.diagnosis?.history, [
        { at: now, status: source.status, code: Number(source.code) || 0, ms: elapsed, via: 'direct', reason: 'ok' }
      ])
    }
  } else if (isRedirect) {
    // 跳转不得伪造成 ok。这里构造**干净**的新诊断对象，而不是展开
    // `...current.diagnosis`：旧 dead / closed 的 summary、waybackUrl、
    // checkAttempts 会一并泄漏到「网址已转移」横幅上，看起来自相矛盾。
    const finalUrl = String(source.finalUrl || patch.finalUrl || '').trim()
    // 建议地址必须真的换了地方：与当前 URL 规范化后相同就没有「更新」的意义
    const suggested = finalUrl && !sameUrl(finalUrl, bookmarkUrl) ? finalUrl : ''
    patch.diagnosis = {
      kind: 'migrated',
      via: 'direct',
      message: message || '已重定向',
      ...(suggested ? { suggestedUrl: suggested } : {}),
      history: mergeHistory(current.diagnosis?.history, [
        { at: now, status: source.status, code: Number(source.code) || 0, ms: elapsed, via: 'direct', reason: 'migrated' }
      ])
    }
    // 顶层建议地址同步：没有有效新址时显式置 null，避免残留上一次的建议
    patch.suggestedUrl = suggested || null
  }

  // 只有真正恢复「正常」才清旧建议地址：跳转态的建议地址在上面的分支里单独处理
  if (isOk) patch.suggestedUrl = null
  if (source.checkAttempts !== undefined) patch.checkAttempts = source.checkAttempts
  if (source.consecutiveFailures !== undefined) patch.consecutiveFailures = source.consecutiveFailures
  if (source.siteProfile && typeof source.siteProfile === 'object') {
    patch.siteInfo = { ...(current.siteInfo || {}), ...source.siteProfile }
  }
  return patch
}

/**
 * 诊断结论横幅模型：只在存在非 `ok` 结论时返回，`ok`（恢复正常）必须彻底不渲染。
 *
 * 抽成纯函数的原因：`recheck()` / 更新建议地址后是否正确清掉旧横幅，
 * 只能靠直接断言模型来保证，组件内部 computed 无法单测。
 *
 * @param {object} bookmark
 * @returns {null | {tone:string, icon:string, title:string, detail:string, summary:string, actions:Array}}
 */
export function diagnosisBannerOf(bookmark) {
  const current = bookmark && typeof bookmark === 'object' ? bookmark : null
  if (!current) return null
  const diagnosis = current.diagnosis
  const kind = String(diagnosis?.kind || '')
  // `ok` = 已恢复正常：横幅必须消失，否则旧的红条会永远挂在检视栏里
  if (!kind || kind === 'ok') return null
  const suggested = String(diagnosis?.suggestedUrl || current.suggestedUrl || '').trim()
  const waybackUrl = String(diagnosis?.waybackUrl || '').trim()
  const summary = String(diagnosis?.summary || '').trim()
  const message = String(diagnosis?.message || '').trim()

  if (kind === 'migrated' || kind === 'page_gone') {
    const title = kind === 'migrated' ? '网址已转移' : '原页面已移除，主站仍存活'
    const actions = []
    if (suggested) {
      actions.push({
        id: 'updateToSuggested',
        label: kind === 'migrated' ? '一键更新为此地址' : '改为根地址',
        primary: true
      })
      actions.push({ id: 'openSuggested', label: '打开建议地址' })
    }
    return {
      tone: 'warn',
      icon: kind === 'migrated' ? 'external' : 'warning',
      title,
      detail: suggested ? `${message}\n${suggested}` : message,
      summary,
      actions
    }
  }

  if (kind === 'proxy_confirmed' || kind === 'proxy_suspected') {
    return {
      tone: 'proxy',
      icon: 'globe',
      title: kind === 'proxy_confirmed' ? '直连受阻，经代理可正常访问' : '直连受阻，疑似需要代理访问',
      detail: message,
      summary,
      actions: [
        { id: 'openProxySettings', label: '打开代理设置', primary: true },
        { id: 'diagnoseAgain', label: '用代理复测' }
      ]
    }
  }

  if (kind === 'local_ok' || kind === 'local_offline') {
    return {
      tone: kind === 'local_ok' ? 'local' : 'muted',
      icon: 'home',
      title: kind === 'local_ok' ? '本地 / 内网服务运行中' : '本地 / 内网服务未启动',
      detail: '本地服务探活结果，不计入失效链接',
      summary,
      actions: [{ id: 'probeAgain', label: '重新探活', primary: true }]
    }
  }

  if (kind === 'closed' || kind === 'domain_expired' || kind === 'domain_parked') {
    const actions = []
    if (waybackUrl) actions.push({ id: 'openWayback', label: '打开互联网档案馆快照', primary: true })
    actions.push({ id: 'diagnoseAgain', label: '再次联网诊断' })
    // tone 只取决于 status 是否为 dead：
    // `domain_expired` / `domain_parked` 同样是站点已死的确定结论，必须红色，
    // 早前只把 `closed` 判红会把这两种 dead 结论误降级成琥珀色。
    const status = String(current.status || 'unknown')
    const isDead = status === 'dead'
    // 标题只在真正 dead 时才说「确认已关闭」：
    // warn 态（如 5xx 临时故障）写「确认已关闭」与琥珀色矛盾。
    let title
    if (kind === 'domain_expired') {
      title = '域名已过期或注销'
    } else if (kind === 'domain_parked') {
      title = '域名处于停放 / 出售状态'
    } else {
      title = isDead ? '确认已关闭' : '站点暂时不可达'
    }
    return {
      tone: isDead ? 'dead' : 'warn',
      icon: 'warning',
      title,
      detail: message,
      summary,
      actions
    }
  }

  return null
}
