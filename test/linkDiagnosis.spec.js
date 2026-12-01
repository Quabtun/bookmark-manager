/**
 * Prompt L2 前端链接状态体系：
 * - statusDisplayOf 对 8 种状态的标签 / 色系映射；
 * - 工作台分流：local_* / proxy_required 绝不进入「失效异常」；
 * - deadSubFilter 对 migrated / warn / closed 的准确筛选；
 * - 白名单与 job 类型标签。
 */
import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { statusDisplayOf, SITE_INSPECT_FIELDS, applySiteInspection } from '../src/utils/siteCard.js'
import {
  useWorkbenchStore,
  QUICK_COLLECTIONS,
  DEAD_SUB_FILTERS,
  deadSubKindOf
} from '../src/stores/workbench.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useCategoriesStore } from '../src/stores/categories.js'
import { useJobsStore } from '../src/stores/jobs.js'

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
    matchMedia: () => ({
      matches: false,
      addEventListener: () => {},
      removeEventListener: () => {}
    }),
    dispatchEvent: () => {}
  }
}

beforeEach(() => {
  installWindow()
  setActivePinia(createPinia())
})

describe('statusDisplayOf 状态展示模型', () => {
  it('8 种状态映射到正确的标签与色系', () => {
    const cases = [
      [{ status: 'ok' }, 'ok', '正常', 'ok'],
      [{ status: 'local_ok' }, 'local_ok', '本地运行', 'local'],
      [{ status: 'local_offline' }, 'local_offline', '本地未启动', 'muted'],
      [{ status: 'proxy_required' }, 'proxy_required', '需代理', 'proxy'],
      [{ status: 'redirect', diagnosis: { kind: 'migrated' } }, 'redirect', '网址已转移', 'warn'],
      [{ status: 'redirect' }, 'redirect', '已跳转', 'warn'],
      [{ status: 'warn', diagnosis: { kind: 'page_gone' } }, 'warn', '页面移除', 'warn'],
      [{ status: 'warn' }, 'warn', '异常', 'warn'],
      [{ status: 'dead', diagnosis: { kind: 'closed' } }, 'dead', '已关闭', 'dead'],
      [{ status: 'dead', diagnosis: { kind: 'domain_expired' } }, 'dead', '已关闭', 'dead'],
      [{ status: 'dead', diagnosis: { kind: 'domain_parked' } }, 'dead', '已关闭', 'dead'],
      [{ status: 'dead' }, 'dead', '失效', 'dead'],
      [{ status: 'unknown' }, 'unknown', '未检测', 'unknown']
    ]
    for (const [bookmark, key, label, tone] of cases) {
      const view = statusDisplayOf(bookmark)
      expect(view.key).toBe(key)
      expect(view.label).toBe(label)
      expect(view.tone).toBe(tone)
    }
  })

  it('本地未启动与需代理都不是 "dead" 语义', () => {
    expect(statusDisplayOf({ status: 'local_offline' }).tone).not.toBe('dead')
    expect(statusDisplayOf({ status: 'proxy_required' }).tone).not.toBe('dead')
    expect(statusDisplayOf({ status: 'local_offline' }).label).toContain('未启动')
  })

  it('缺省 / 非法输入回退为未检测', () => {
    expect(statusDisplayOf(null).key).toBe('unknown')
    expect(statusDisplayOf({}).label).toBe('未检测')
  })
})

describe('智能视图分流', () => {
  const bookmarks = [
    { id: 'b-ok', url: 'https://ok.example.com/', status: 'ok', title: '正常' },
    { id: 'b-local-ok', url: 'http://127.0.0.1:8080/', status: 'local_ok', title: '本地运行' },
    { id: 'b-local-off', url: 'http://127.0.0.1:19999/', status: 'local_offline', title: '本地未启动' },
    { id: 'b-proxy', url: 'https://youtube.com/', status: 'proxy_required', title: '需代理' },
    { id: 'b-migrated', url: 'https://old.example.com/', status: 'redirect', diagnosis: { kind: 'migrated' }, title: '已转移' },
    { id: 'b-pagegone', url: 'https://gone.example.com/deep', status: 'warn', diagnosis: { kind: 'page_gone' }, title: '页面移除' },
    { id: 'b-closed', url: 'https://closed.example.com/', status: 'dead', diagnosis: { kind: 'closed' }, title: '已关闭' },
    { id: 'b-expired', url: 'https://expired.example.com/', status: 'dead', diagnosis: { kind: 'domain_expired' }, title: '域名过期' }
  ]

  function seed() {
    const bm = useBookmarksStore()
    bm.bookmarks = bookmarks.map((b) => ({ ...b, addedAt: 1 }))
    return bm
  }

  it('侧栏包含 local / proxy 独立入口，dead 仍存在', () => {
    const ids = QUICK_COLLECTIONS.map((item) => item.id)
    expect(ids).toContain('local')
    expect(ids).toContain('proxy')
    expect(ids).toContain('dead')
    const local = QUICK_COLLECTIONS.find((item) => item.id === 'local')
    const proxy = QUICK_COLLECTIONS.find((item) => item.id === 'proxy')
    const dead = QUICK_COLLECTIONS.find((item) => item.id === 'dead')
    expect(local.label).toBe('本地服务')
    expect(proxy.label).toBe('需代理访问')
    expect(dead.label).toBe('失效异常')
    // 图标必须是 FluentIcon 已注册的名字
    for (const icon of [local.icon, proxy.icon, dead.icon]) {
      expect(['home', 'inbox', 'globe', 'warning']).toContain(icon)
    }
  })

  it('local 视图只收本地服务，且 dead 视图绝不含 local_* / proxy_required', () => {
    seed()
    const wb = useWorkbenchStore()

    wb.setCollection('local')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['b-local-off', 'b-local-ok'])

    wb.setCollection('proxy')
    expect(wb.visible.map((b) => b.id)).toEqual(['b-proxy'])

    wb.setCollection('dead')
    const deadIds = wb.visible.map((b) => b.id)
    expect(deadIds).not.toContain('b-local-off')
    expect(deadIds).not.toContain('b-local-ok')
    expect(deadIds).not.toContain('b-proxy')
    expect(deadIds.sort()).toEqual(['b-closed', 'b-expired', 'b-migrated', 'b-pagegone'])
  })

  it('counts 口径与视图完全一致', () => {
    seed()
    const wb = useWorkbenchStore()
    expect(wb.counts.local).toBe(2)
    expect(wb.counts.proxy).toBe(1)
    expect(wb.counts.dead).toBe(4)
    expect(wb.counts.deadMigrated).toBe(1)
    expect(wb.counts.deadWarn).toBe(1)
    expect(wb.counts.deadClosed).toBe(2)
  })
})

describe('deadSubFilter 失效细分', () => {
  function seedAndOpenDead() {
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'm1', url: 'https://a.com/', status: 'redirect', diagnosis: { kind: 'migrated' } },
      { id: 'm2', url: 'https://b.com/', status: 'redirect' },
      { id: 'w1', url: 'https://c.com/', status: 'warn', diagnosis: { kind: 'page_gone' } },
      { id: 'w2', url: 'https://d.com/', status: 'warn' },
      { id: 'c1', url: 'https://e.com/', status: 'dead', diagnosis: { kind: 'closed' } },
      { id: 'c2', url: 'https://f.com/', status: 'dead', diagnosis: { kind: 'domain_parked' } },
      // 干扰项：绝不能出现在任何细分类里
      { id: 'x1', url: 'http://127.0.0.1:1/', status: 'local_offline' },
      { id: 'x2', url: 'https://youtube.com/', status: 'proxy_required' }
    ].map((b) => ({ ...b, addedAt: 1 }))
    const wb = useWorkbenchStore()
    wb.setCollection('dead')
    return wb
  }

  it('子筛选常量覆盖 4 个类别', () => {
    expect(DEAD_SUB_FILTERS.map((item) => item.id)).toEqual(['all', 'migrated', 'warn', 'closed'])
  })

  it('migrated / warn / closed 各自筛选准确', () => {
    const wb = seedAndOpenDead()

    wb.setDeadSubFilter('migrated')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['m1', 'm2'])

    wb.setDeadSubFilter('warn')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['w1', 'w2'])

    wb.setDeadSubFilter('closed')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['c1', 'c2'])

    wb.setDeadSubFilter('all')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['c1', 'c2', 'm1', 'm2', 'w1', 'w2'])
  })

  it('细分结果里永远不出现本地 / 需代理书签', () => {
    const wb = seedAndOpenDead()
    for (const id of ['all', 'migrated', 'warn', 'closed']) {
      wb.setDeadSubFilter(id)
      const ids = wb.visible.map((b) => b.id)
      expect(ids).not.toContain('x1')
      expect(ids).not.toContain('x2')
    }
  })

  it('离开失效视图会重置细分，避免下次进入看到被过滤的空列表', () => {
    const wb = seedAndOpenDead()
    wb.setDeadSubFilter('closed')
    expect(wb.deadSubFilter).toBe('closed')
    wb.setCollection('all')
    expect(wb.deadSubFilter).toBe('all')
  })

  it('deadSubKindOf 分类口径', () => {
    expect(deadSubKindOf({ status: 'redirect' })).toBe('migrated')
    expect(deadSubKindOf({ status: 'ok', diagnosis: { kind: 'migrated' } })).toBe('migrated')
    expect(deadSubKindOf({ status: 'warn' })).toBe('warn')
    expect(deadSubKindOf({ status: 'dead' })).toBe('closed')
    expect(deadSubKindOf({ status: 'local_offline' })).toBe('')
    expect(deadSubKindOf({ status: 'proxy_required' })).toBe('')
  })
})

describe('数据白名单与任务类型', () => {
  it('SITE_INSPECT_FIELDS 覆盖诊断字段', () => {
    for (const field of ['diagnosis', 'suggestedUrl', 'checkAttempts', 'consecutiveFailures']) {
      expect(SITE_INSPECT_FIELDS).toContain(field)
    }
  })

  it('jobs 任务类型标签包含联网深度诊断', () => {
    const jobs = useJobsStore()
    expect(jobs.labelOf('diagnose')).toBe('联网深度诊断')
  })

  it('分类 store 不参与诊断分流（确保未污染）', () => {
    const cats = useCategoriesStore()
    expect(cats.categories).toEqual([])
  })
})

describe('applySiteInspection 诊断字段合并', () => {
  it('诊断补丁能写回内存书签，且不夹带未知字段', () => {
    const bookmark = { id: 'b1', url: 'https://a.com/', status: 'unknown' }
    applySiteInspection(bookmark, {
      status: 'proxy_required',
      diagnosis: { kind: 'proxy_confirmed', via: 'proxy' },
      checkAttempts: 3,
      consecutiveFailures: 0,
      suggestedUrl: 'https://a.com/new',
      evilField: 'should-not-merge'
    })
    expect(bookmark.status).toBe('proxy_required')
    expect(bookmark.diagnosis.kind).toBe('proxy_confirmed')
    expect(bookmark.checkAttempts).toBe(3)
    expect(bookmark.consecutiveFailures).toBe(0)
    expect(bookmark.suggestedUrl).toBe('https://a.com/new')
    expect(bookmark.evilField).toBeUndefined()
  })
})
