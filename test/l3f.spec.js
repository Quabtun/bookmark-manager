/**
 * Prompt L3-F 前端回归：
 * - `securityModel.trustedByDomain` + `securityTrustScope`：单书签信任与域名白名单并存时，
 *   一次「取消信任」必须同时撤掉（发 domain 作用域），不能点两次；
 * - `diagnosisBannerOf`：更新建议地址 / 复检恢复 normal 后旧横幅立即消失；
 * - `diagnoseTargetIds`：全库诊断只挑异常书签，健康 ok 绝不被误扫；
 * - `setCategory` 重置 `deadSubFilter`，切文件夹不再残留失效细分；
 * - 右键菜单在缺 security 报告、仅命中域名白名单时仍给「取消信任」入口。
 */
import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { securityModel, securityTrustScope } from '../src/utils/siteCard.js'
import { diagnosisBannerOf, diagnoseTargetIds, recheckPatchOf } from '../src/utils/linkDiagnosis.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { buildBookmarkMenu } from '../src/composables/useAppContextMenu.js'

function installWindow() {
  const storage = new Map()
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key)
  }
  globalThis.window = {
    api: { invoke: async () => ({}), on: () => () => {} },
    $toast: () => {},
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    dispatchEvent: () => {}
  }
}

const findItem = (items, id) => {
  for (const item of items) {
    if (item.id === id) return item
    if (Array.isArray(item.children)) {
      const found = findItem(item.children, id)
      if (found) return found
    }
  }
  return null
}

beforeEach(() => {
  installWindow()
  setActivePinia(createPinia())
})

describe('securityTrustScope · 双重信任单次取消', () => {
  it('单书签已信任 + 域名已白名单时，一次取消即发 domain', () => {
    const bookmark = {
      url: 'https://login.evil.xyz/a',
      security: { level: 'danger', trusted: true }
    }
    const model = securityModel(bookmark, ['evil.xyz'])
    expect(model.trusted).toBe(true)
    expect(model.trustedByDomain).toBe(true)
    // nextTrusted = false（取消）→ 必须清域名白名单，否则会残留一半
    expect(securityTrustScope(model, false)).toBe('domain')
    // 信任时只作用于单书签
    expect(securityTrustScope(model, true)).toBe('bookmark')
  })

  it('仅单书签信任（无域名白名单）时取消只需 bookmark 作用域', () => {
    const model = securityModel(
      { url: 'https://a.example.com/', security: { level: 'danger', trusted: true } },
      []
    )
    expect(model.trustedByDomain).toBe(false)
    expect(securityTrustScope(model, false)).toBe('bookmark')
  })

  it('仅域名白名单命中时也走 domain，且 trustedByDomain 与 rawTrusted 独立', () => {
    const model = securityModel(
      { url: 'https://www.example.com/x', security: { level: 'safe', trusted: false } },
      ['example.com']
    )
    expect(model.trusted).toBe(true)
    expect(model.trustedByDomain).toBe(true)
    expect(securityTrustScope(model, false)).toBe('domain')
  })

  it('空模型传入时不抛错', () => {
    expect(securityTrustScope(null, false)).toBe('bookmark')
    expect(securityTrustScope(undefined, true)).toBe('bookmark')
  })
})

describe('diagnosisBannerOf · 旧诊断横幅必须消失', () => {
  it('更新为建议地址后（diagnosis 清空）不再渲染横幅', () => {
    expect(diagnosisBannerOf({ status: 'redirect', diagnosis: { kind: 'migrated', suggestedUrl: 'https://new.example.com/' } }))
      .toMatchObject({ tone: 'warn', title: '网址已转移' })
    // 一键更新后会写 diagnosis: null
    expect(diagnosisBannerOf({ status: 'ok', diagnosis: null })).toBeNull()
  })

  it('复检恢复为 ok 诊断时横幅消失', () => {
    expect(diagnosisBannerOf({ status: 'ok', diagnosis: { kind: 'ok', via: 'direct', summary: '正常' } })).toBeNull()
  })

  it('只有 dead + closed 才用红色「确认已关闭」', () => {
    expect(diagnosisBannerOf({ status: 'dead', diagnosis: { kind: 'closed' } })).toMatchObject({
      tone: 'dead',
      title: '确认已关闭'
    })
    // 5xx 等 warn 态即便 kind 是 closed，也只能是警告色
    expect(diagnosisBannerOf({ status: 'warn', diagnosis: { kind: 'closed' } }).tone).toBe('warn')
  })

  // L4 P1：dead 态下的 domain_expired / domain_parked 同样是确定死亡，必须红色
  it('dead + domain_expired / domain_parked 必须显示红色 tone 与专属标题', () => {
    for (const [kind, title] of [
      ['domain_expired', '域名已过期或注销'],
      ['domain_parked', '域名处于停放 / 出售状态']
    ]) {
      const banner = diagnosisBannerOf({ status: 'dead', diagnosis: { kind } })
      expect(banner.tone).toBe('dead')
      expect(banner.title).toBe(title)
    }
  })

  // L4 P1：warn + closed 的标题不能写「确认已关闭」
  it('warn + closed 标题降级为「站点暂时不可达」', () => {
    const banner = diagnosisBannerOf({ status: 'warn', diagnosis: { kind: 'closed' } })
    expect(banner.tone).toBe('warn')
    expect(banner.title).toBe('站点暂时不可达')
    expect(banner.title).not.toBe('确认已关闭')
  })

  // L4 P1：warn 态下的 domain_expired / domain_parked 也不能变红
  it('warn 态下 domain_expired / domain_parked 保持警告色', () => {
    for (const kind of ['domain_expired', 'domain_parked']) {
      expect(diagnosisBannerOf({ status: 'warn', diagnosis: { kind } }).tone).toBe('warn')
    }
  })

  it('建议地址只存在顶层 suggestedUrl 时也能渲染更新按钮', () => {
    const banner = diagnosisBannerOf({
      status: 'redirect',
      suggestedUrl: 'https://new.example.com/',
      diagnosis: { kind: 'migrated', message: '已迁移' }
    })
    expect(banner.actions.map((a) => a.id)).toEqual(['updateToSuggested', 'openSuggested'])
    expect(banner.detail).toContain('https://new.example.com/')
  })

  it('空输入返回 null', () => {
    expect(diagnosisBannerOf(null)).toBeNull()
    expect(diagnosisBannerOf({})).toBeNull()
  })
})

describe('recheckPatchOf · 复检后状态与历史同步', () => {
  const deadBookmark = {
    id: 'b1',
    url: 'https://old.example.com/',
    title: '旧站点',
    status: 'dead',
    diagnosis: {
      kind: 'closed',
      via: 'direct',
      history: [{ at: 1, status: 'dead', code: 0, ms: 0, via: 'direct', reason: 'closed' }]
    },
    suggestedUrl: 'https://new.example.com/',
    checkAttempts: 3,
    consecutiveFailures: 2
  }

  it('恢复 ok 时写入 ok 诊断 + 清 suggestedUrl，旧横幅立即消失', () => {
    const patch = recheckPatchOf(
      deadBookmark,
      { status: 'ok', code: 200, ms: 120, statusMessage: '正常' },
      { now: 1000 }
    )
    expect(patch.status).toBe('ok')
    expect(patch.statusCode).toBe(200)
    expect(patch.responseTime).toBe(120)
    expect(patch.suggestedUrl).toBeNull()
    expect(patch.diagnosis.kind).toBe('ok')
    // 合进书签后横幅必须消失
    expect(diagnosisBannerOf({ ...deadBookmark, ...patch })).toBeNull()
  })

  it('恢复时必须保留旧历史轨迹并追加本次结果', () => {
    const patch = recheckPatchOf(
      deadBookmark,
      { status: 'ok', code: 200, ms: 120, statusMessage: '正常' },
      { now: 1000 }
    )
    expect(patch.diagnosis.history).toHaveLength(2)
    expect(patch.diagnosis.history[0]).toMatchObject({ at: 1, reason: 'closed' })
    expect(patch.diagnosis.history[1]).toMatchObject({ at: 1000, status: 'ok', reason: 'ok' })
  })

  it('历史最多保留 5 条，不无限膨胀', () => {
    const many = {
      ...deadBookmark,
      diagnosis: {
        kind: 'closed',
        history: Array.from({ length: 5 }, (_, i) => ({ at: i + 1, status: 'dead', reason: 'closed' }))
      }
    }
    const patch = recheckPatchOf(many, { status: 'ok', code: 200 }, { now: 9999 })
    expect(patch.diagnosis.history).toHaveLength(5)
    expect(patch.diagnosis.history[4]).toMatchObject({ at: 9999, reason: 'ok' })
  })

  it('后端返回 diagnosis 时优先采纳，不覆盖成 ok', () => {
    const patch = recheckPatchOf(deadBookmark, {
      status: 'warn',
      code: 503,
      diagnosis: { kind: 'transient', via: 'direct', message: '服务暂时不可用' }
    })
    expect(patch.diagnosis.kind).toBe('transient')
    expect(patch.suggestedUrl).toBeUndefined()
    expect(diagnosisBannerOf({ ...deadBookmark, ...patch })).toBeNull()
  })

  // L4 P1：后端 diagnosis 不含 history 时不能把本地轨迹清空
  it('source.diagnosis 缺 history 时合入本地旧轨迹 + 本次探测一条', () => {
    const patch = recheckPatchOf(deadBookmark, {
      status: 'dead',
      code: 0,
      ms: 88,
      diagnosis: { kind: 'domain_expired', via: 'direct', message: '域名已过期' }
    })
    expect(patch.diagnosis.kind).toBe('domain_expired')
    expect(patch.diagnosis.history).toHaveLength(2)
    expect(patch.diagnosis.history[0]).toMatchObject({ at: 1, reason: 'closed' })
    expect(patch.diagnosis.history[1]).toMatchObject({
      status: 'dead',
      ms: 88,
      reason: 'domain_expired',
      via: 'direct'
    })
  })

  // L4 P1：后端带 history 时与本地轨迹合并，且不重复丢失
  it('source.diagnosis 带 history 时与本地轨迹合并并裁到 5 条', () => {
    const withRemote = {
      status: 'dead',
      code: 0,
      diagnosis: {
        kind: 'closed',
        via: 'direct',
        history: [{ at: 50, status: 'dead', code: 0, ms: 0, via: 'direct', reason: 'closed' }]
      }
    }
    const patch = recheckPatchOf(deadBookmark, withRemote)
    expect(patch.diagnosis.history).toHaveLength(2)
    expect(patch.diagnosis.history[0]).toMatchObject({ at: 1 })
    expect(patch.diagnosis.history[1]).toMatchObject({ at: 50 })

    // 本地已有 5 条时，合并后只保留最近 5 条
    const many = {
      ...deadBookmark,
      diagnosis: {
        kind: 'closed',
        history: Array.from({ length: 5 }, (_, i) => ({ at: i + 1, status: 'dead', reason: 'closed' }))
      }
    }
    const patch2 = recheckPatchOf(many, withRemote)
    expect(patch2.diagnosis.history).toHaveLength(5)
    // 最新的远端那条必须在末尾
    expect(patch2.diagnosis.history[4]).toMatchObject({ at: 50 })
  })

  // L4 P1：redirect 不能被伪造成 ok，也不该清掉建议地址
  it('redirect 且无 source.diagnosis 时不写 ok，建议地址同步到顶层', () => {
    const patch = recheckPatchOf(deadBookmark, {
      status: 'redirect',
      code: 301,
      ms: 200,
      finalUrl: 'https://brand-new.example.com/'
    })
    expect(patch.diagnosis.kind).toBe('migrated')
    expect(patch.diagnosis.kind).not.toBe('ok')
    expect(patch.diagnosis.suggestedUrl).toBe('https://brand-new.example.com/')
    // L5：顶层同样要同步，前端「一键更新」读的是顶层字段
    expect(patch.suggestedUrl).toBe('https://brand-new.example.com/')
    // 横幅应显示为迁移提示而非"已恢复"
    const banner = diagnosisBannerOf({ ...deadBookmark, ...patch })
    expect(banner).toMatchObject({ tone: 'warn', title: '网址已转移' })
  })

  it('redirect 保留本地旧轨迹，reason 记为 migrated', () => {
    const patch = recheckPatchOf(deadBookmark, {
      status: 'redirect',
      code: 301,
      finalUrl: 'https://brand-new.example.com/'
    })
    expect(patch.diagnosis.history).toHaveLength(2)
    expect(patch.diagnosis.history[0]).toMatchObject({ at: 1, reason: 'closed' })
    expect(patch.diagnosis.history[1]).toMatchObject({ status: 'redirect', reason: 'migrated' })
  })

  // L5-4：redirect 分支不能把旧 dead/closed 的摘要与 Wayback 泄漏到新横幅
  it('redirect 诊断对象不携带旧 dead/closed 的 summary 与 waybackUrl', () => {
    const deadWithExtras = {
      ...deadBookmark,
      diagnosis: {
        kind: 'closed',
        via: 'direct',
        summary: '多次检测确认已关闭',
        message: '站点已关闭',
        waybackUrl: 'https://web.archive.org/web/2020/https://old.example.com/',
        rounds: 3,
        history: [{ at: 1, status: 'dead', code: 0, ms: 0, via: 'direct', reason: 'closed' }]
      }
    }
    const patch = recheckPatchOf(deadWithExtras, {
      status: 'redirect',
      code: 301,
      finalUrl: 'https://brand-new.example.com/'
    })
    expect(patch.diagnosis.kind).toBe('migrated')
    // 旧摘要 / 快照地址 / 轮次都不能被带出来
    expect(patch.diagnosis.summary).toBeUndefined()
    expect(patch.diagnosis.waybackUrl).toBeUndefined()
    expect(patch.diagnosis.rounds).toBeUndefined()
    expect(patch.diagnosis.message).toBeTruthy()
    // 横幅正文只应有本次迁移信息
    const banner = diagnosisBannerOf({ ...deadWithExtras, ...patch })
    expect(banner.detail).toContain('https://brand-new.example.com/')
    expect(banner.detail).not.toContain('多次检测确认已关闭')
  })

  // L5-4：跳转目标与当前 URL 相同（仅尾斜杠差异）时不把自身当建议地址
  it('redirect 目标与当前 URL 规范化后相同时不自荐', () => {
    const patch = recheckPatchOf(deadBookmark, {
      status: 'redirect',
      code: 301,
      finalUrl: 'https://old.example.com'
    })
    expect(patch.diagnosis.suggestedUrl).toBeUndefined()
    expect(patch.suggestedUrl).toBeNull()
  })

  it('redirect 缺少 finalUrl 时顶层建议地址显式置 null', () => {
    const patch = recheckPatchOf(deadBookmark, { status: 'redirect', code: 302 })
    expect(patch.suggestedUrl).toBeNull()
    expect(patch.diagnosis.suggestedUrl).toBeUndefined()
  })

  it('statusCode 为 0 时保留 0，不回落成旧值', () => {
    const patch = recheckPatchOf(deadBookmark, { status: 'local_offline', code: 0, ms: 0 })
    expect(patch.statusCode).toBe(0)
    expect(patch.responseTime).toBe(0)
  })

  // L5-3：本地旧轨迹与后端新轨迹重叠时必须去重，不能写出两行一样的记录
  it('历史合并按 at+status+code+via+reason 去重', () => {
    const same = { at: 500, status: 'redirect', code: 301, ms: 100, via: 'direct', reason: 'migrated' }
    const bookmark = {
      ...deadBookmark,
      diagnosis: { kind: 'closed', history: [same] }
    }
    const patch = recheckPatchOf(bookmark, {
      status: 'dead',
      code: 0,
      diagnosis: { kind: 'domain_expired', via: 'direct', history: [same] }
    })
    // 重复的那条只保留一份
    expect(patch.diagnosis.history).toHaveLength(1)
    expect(patch.diagnosis.history[0]).toMatchObject({ at: 500, reason: 'migrated' })
  })

  it('历史合并保留不重叠记录并裁剪到 5 条', () => {
    // 5 条旧 + 1 条新 = 6 条，必须裁成 5 条且保留最新
    const oldRows = Array.from({ length: 5 }, (_, i) => ({
      at: i + 1,
      status: 'dead',
      code: 0,
      ms: 0,
      via: 'direct',
      reason: 'closed'
    }))
    const bookmark = { ...deadBookmark, diagnosis: { kind: 'closed', history: oldRows } }
    const patch = recheckPatchOf(bookmark, {
      status: 'warn',
      code: 503,
      diagnosis: {
        kind: 'transient',
        via: 'direct',
        history: [{ at: 9, status: 'warn', code: 503, ms: 50, via: 'direct', reason: 'transient' }]
      }
    })
    expect(patch.diagnosis.history).toHaveLength(5)
    // 最早的 at=1 已滚出，最新那条在末尾
    expect(patch.diagnosis.history[0]).toMatchObject({ at: 2 })
    expect(patch.diagnosis.history[4]).toMatchObject({ at: 9, reason: 'transient' })
  })

  it('计数与站点画像透传，标题未变时不标脏', () => {
    const patch = recheckPatchOf(
      { ...deadBookmark, title: 'https://old.example.com/' },
      {
        status: 'ok',
        code: 200,
        remoteTitle: 'New Title',
        checkAttempts: 4,
        consecutiveFailures: 0,
        siteProfile: { siteType: 'blog' },
        siteInfo: { siteType: 'old' }
      }
    )
    expect(patch.checkAttempts).toBe(4)
    expect(patch.consecutiveFailures).toBe(0)
    expect(patch.siteInfo).toEqual({ siteType: 'blog' })
    // 标题原本就是 URL：不应判定为「标题变更」
    expect(patch.titleChanged).toBe(false)
  })

  it('后端漏传 status 时保留原状态，不写成 undefined', () => {
    const patch = recheckPatchOf(deadBookmark, { code: 200 })
    expect(patch.status).toBe('dead')
    expect(recheckPatchOf({}, {}).status).toBe('unknown')
  })
})

describe('diagnoseTargetIds · 全库诊断不误扫健康书签', () => {
  it('只挑 dead / warn / redirect / proxy_required / local_offline', () => {
    const ids = diagnoseTargetIds([
      { id: 'ok', status: 'ok' },
      { id: 'dead', status: 'dead' },
      { id: 'warn', status: 'warn' },
      { id: 'redirect', status: 'redirect' },
      { id: 'proxy', status: 'proxy_required' },
      { id: 'local_off', status: 'local_offline' },
      // 本地运行中不是异常，不该被深度诊断
      { id: 'local_ok', status: 'local_ok' },
      { id: 'unknown', status: 'unknown' }
    ])
    expect(ids).toEqual(['dead', 'warn', 'redirect', 'proxy', 'local_off'])
  })

  it('回收站与归档永不参与，非法输入安全回退', () => {
    expect(
      diagnoseTargetIds([
        { id: 'a', status: 'dead', recycled: true },
        { id: 'b', status: 'dead', archived: true },
        { id: 'c', status: 'dead' }
      ])
    ).toEqual(['c'])
    expect(diagnoseTargetIds(null)).toEqual([])
    expect(diagnoseTargetIds(undefined)).toEqual([])
  })

  it('全部健康时返回空数组（调用方据此弹「没有需要诊断的链接」）', () => {
    expect(diagnoseTargetIds([{ id: 'a', status: 'ok' }, { id: 'b', status: 'ok' }])).toEqual([])
  })
})

describe('setCategory · 切文件夹重置失效细分', () => {
  it('从失效异常切到文件夹后 deadSubFilter 归位 all', () => {
    const wb = useWorkbenchStore()
    wb.setCollection('dead')
    wb.setDeadSubFilter('closed')
    expect(wb.deadSubFilter).toBe('closed')

    wb.setCategory('cat-1')
    expect(wb.collection).toBe('all')
    expect(wb.categoryId).toBe('cat-1')
    expect(wb.deadSubFilter).toBe('all')
  })

  it('切回失效视图时列表不会被残留细分过滤成空', () => {
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'w1', url: 'https://a.example.com/', title: 'A', status: 'warn', categoryId: 'cat-1' },
      { id: 'c1', url: 'https://b.example.com/', title: 'B', status: 'dead', diagnosis: { kind: 'closed' }, categoryId: 'cat-1' }
    ]
    const wb = useWorkbenchStore()
    wb.setCollection('dead')
    wb.setDeadSubFilter('closed')
    wb.setCategory('cat-1')
    wb.setCollection('dead')
    expect(wb.deadSubFilter).toBe('all')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['c1', 'w1'])
  })

  // L4 P2：任何路径直接改写 collection 都要清掉失效细分，不能只靠 setCollection
  it('直接赋值 collection 离开 dead 时 watch 兜底重置 deadSubFilter', async () => {
    const wb = useWorkbenchStore()
    wb.setCollection('dead')
    wb.setDeadSubFilter('migrated')
    expect(wb.deadSubFilter).toBe('migrated')

    // 绕过 setCollection，直接改 state（模拟第三方 / 未来新增路径）
    wb.collection = 'all'
    // watch 是异步刷新的：等一个微任务队列
    await Promise.resolve()
    await Promise.resolve()
    expect(wb.deadSubFilter).toBe('all')
  })

  it('仍停留在 dead 视图时 watch 不清细分', async () => {
    const wb = useWorkbenchStore()
    wb.setCollection('dead')
    wb.setDeadSubFilter('closed')
    wb.collection = 'dead'
    await Promise.resolve()
    await Promise.resolve()
    expect(wb.deadSubFilter).toBe('closed')
  })
})

describe('右键信任入口 · 未扫描但命中域名白名单', () => {
  it('缺 security 报告时仍显示「取消信任」，不再提前退出', () => {
    const bookmark = { id: 'b1', url: 'https://www.example.com/path', title: '示例' }
    const menu = buildBookmarkMenu(bookmark, {
      categories: [],
      trustedDomains: ['example.com']
    })
    const item = findItem(menu, 'security-trust')
    expect(item).toBeTruthy()
    expect(item.label).toBe('取消信任')

    // 既无报告也无白名单：不应出现信任菜单项（避免菜单噪音）
    const plain = buildBookmarkMenu(bookmark, { categories: [], trustedDomains: [] })
    expect(findItem(plain, 'security-trust')).toBeNull()
  })
})
