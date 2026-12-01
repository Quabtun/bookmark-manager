/**
 * Prompt FINAL-F 回归：
 * - P0：安全警告弹窗打开期间连点不得绕过拦截；
 * - P0：设置页 colorMode 在 theme 已锁定 dark/light 后仍能正常切回（直测 store 实现）；
 * - P1：`risky` 视图按 danger 优先 / 风险分降序；
 * - P1：保存云密钥失败不得弹成功提示，成功必须重拉掩码态清空明文（直测 useSecurityKeys）。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useOverlay } from '../src/composables/useOverlay.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useSettingsStore } from '../src/stores/settings.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'
import { useSecurityKeys } from '../src/composables/useSecurityKeys.js'

function installWindow({ invoke } = {}) {
  const storage = new Map()
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key)
  }
  const classes = new Set()
  globalThis.document = {
    documentElement: {
      classList: {
        add: (...names) => names.forEach((n) => classes.add(n)),
        remove: (...names) => names.forEach((n) => classes.delete(n)),
        contains: (n) => classes.has(n)
      },
      dataset: {},
      style: { setProperty: () => {} }
    },
    body: { style: {} }
  }
  const invokeFn = vi.fn(invoke || (async () => ({ ok: true })))
  globalThis.window = {
    api: { invoke: invokeFn, on: () => () => {} },
    $toast: vi.fn(),
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    dispatchEvent: () => {},
    addEventListener: () => {},
    removeEventListener: () => {}
  }
  return { invoke: invokeFn, storage }
}

function seedBookmarks() {
  const bm = useBookmarksStore()
  bm.bookmarks = [
    {
      id: 'danger-low',
      url: 'https://a.example.com/',
      title: 'A',
      security: { level: 'danger', score: 62 }
    },
    {
      id: 'caution-high',
      url: 'https://b.example.com/',
      title: 'B',
      security: { level: 'caution', score: 95 }
    },
    {
      id: 'danger-high',
      url: 'https://c.example.com/',
      title: 'C',
      security: { level: 'danger', score: 90 }
    }
  ]
  bm.loaded = true
  return bm
}

beforeEach(() => {
  useOverlay().closeAll()
  setActivePinia(createPinia())
})

describe('openExternal 安全拦截不可绕过', () => {
  it('警告弹窗已打开时连点书签直接丢弃，不再放行打开', async () => {
    const { invoke } = installWindow()
    seedBookmarks()
    const { useBookmarkActions } = await import('../src/composables/useBookmarkActions.js')
    const actions = useBookmarkActions()
    const overlay = useOverlay()
    const danger = { id: 'd1', url: 'https://evil.xyz/', security: { level: 'danger', score: 95 } }

    actions.openExternal(danger)
    expect(overlay.isOpen('securityWarning')).toBe(true)
    expect(invoke.mock.calls.filter(([c]) => c === 'browser:open').length).toBe(0)

    // 弹窗仍在：连点必须被丢弃，且不得叠加第二个弹窗
    actions.openExternal(danger)
    actions.openExternal({ ...danger, id: 'd2' })
    expect(invoke.mock.calls.filter(([c]) => c === 'browser:open').length).toBe(0)
    expect(overlay.stack.value.filter((item) => item.name === 'securityWarning').length).toBe(1)
  })

  it('非风险书签仍然直接打开', async () => {
    const { invoke } = installWindow()
    seedBookmarks()
    const { useBookmarkActions } = await import('../src/composables/useBookmarkActions.js')
    useBookmarkActions().openExternal({ id: 'safe-1', url: 'https://safe.example.com/' })
    expect(invoke.mock.calls.some(([c]) => c === 'browser:open')).toBe(true)
  })

  it('trustDomain 失败时返回 false 且不写内存书签', async () => {
    installWindow({
      invoke: async (channel) => (channel === 'security:trust' ? { error: '书签不存在' } : {})
    })
    const bm = seedBookmarks()
    const { useBookmarkActions } = await import('../src/composables/useBookmarkActions.js')
    const actions = useBookmarkActions()
    const target = bm.getById('danger-low')
    const trusted = await actions.trustDomain(target)
    expect(trusted).toBe(false)
    expect(target.security.trusted).toBeUndefined()
  })
})

describe('设置页 colorMode 分段切换（直测 store）', () => {
  it('theme 已锁定 dark 时仍能切回 light / system', async () => {
    installWindow()
    const settings = useSettingsStore()
    // 模拟顶栏切过暗色：theme 与 colorMode 同时为 dark
    settings.settings.theme = 'dark'
    settings.settings.colorMode = 'dark'
    expect(settings.isDark).toBe(true)

    expect(await settings.setColorMode('light')).toBe(true)
    expect(settings.settings.theme).toBe('light')
    expect(settings.settings.colorMode).toBe('light')
    expect(settings.isDark).toBe(false)

    await settings.setColorMode('system')
    expect(settings.settings.theme).toBe('system')
    expect(settings.settings.colorMode).toBe('system')
    expect(settings.isDark).toBe(false)
  })

  it('彩色预设下切换 colorMode 不覆盖 theme', async () => {
    installWindow()
    const settings = useSettingsStore()
    settings.settings.theme = 'ocean'
    settings.settings.colorMode = 'light'

    await settings.setColorMode('dark')
    expect(settings.settings.theme).toBe('ocean')
    expect(settings.isDark).toBe(true)
  })

  it('非法 mode 被拒绝', async () => {
    installWindow()
    const settings = useSettingsStore()
    settings.settings.theme = 'dark'
    expect(await settings.setColorMode('purple')).toBe(false)
    expect(settings.settings.theme).toBe('dark')
  })
})

describe('安全风险视图排序', () => {
  it('danger 优先于 caution，同级按风险分降序', () => {
    installWindow()
    seedBookmarks()
    const wb = useWorkbenchStore()
    wb.setCollection('risky')
    expect(wb.visible.map((b) => b.id)).toEqual(['danger-high', 'danger-low', 'caution-high'])
  })
})

describe('云密钥保存 / 清空（直测 useSecurityKeys）', () => {
  it('保存失败不弹成功提示，且保留输入供重试', async () => {
    installWindow({
      invoke: async (channel) => (channel === 'settings:save' ? { error: '磁盘只读' } : {})
    })
    const settings = useSettingsStore()
    settings.loaded = true
    const toast = vi.fn()
    const { keys, saveKeys } = useSecurityKeys(settings, toast)

    keys.value.safeBrowsing = 'plain-key'
    const ok = await saveKeys()

    expect(ok).toBe(false)
    expect(toast).not.toHaveBeenCalledWith(expect.anything(), 'success')
    // 失败时保留用户输入
    expect(keys.value.safeBrowsing).toBe('plain-key')
  })

  it('保存成功后重拉掩码态，明文 Key 与 clear 标记都不残留', async () => {
    const { invoke } = installWindow({
      invoke: async (channel) => {
        if (channel === 'settings:save') return { ok: true }
        if (channel === 'settings:get') {
          return {
            security: {
              enabled: true,
              enableLocalFeeds: true,
              enableSafeBrowsing: true,
              enableVirusTotal: false,
              safeBrowsingKey: '',
              hasSafeBrowsingKey: true,
              virusTotalKey: '',
              hasVirusTotalKey: false,
              trustedDomains: []
            }
          }
        }
        return {}
      }
    })
    const settings = useSettingsStore()
    settings.loaded = true
    const toast = vi.fn()
    const { keys, saveKeys } = useSecurityKeys(settings, toast)

    keys.value.safeBrowsing = 'plain-key'
    const ok = await saveKeys()

    expect(ok).toBe(true)
    expect(invoke.mock.calls.some(([c]) => c === 'settings:get')).toBe(true)
    // 输入框已清空
    expect(keys.value.safeBrowsing).toBe('')
    const security = settings.settings.security
    expect(security.safeBrowsingKey).toBe('')
    expect(security.hasSafeBrowsingKey).toBe(true)
    expect('clearSafeBrowsingKey' in security).toBe(false)
    expect(toast).toHaveBeenCalledWith('云查 API Key 已保存', 'success')
  })

  it('清空 Key 成功后同样重拉掩码态，clear 标记不残留在内存', async () => {
    const savedPayloads = []
    const { invoke } = installWindow({
      invoke: async (channel, payload) => {
        if (channel === 'settings:save') {
          savedPayloads.push(payload)
          return { ok: true }
        }
        if (channel === 'settings:get') {
          return {
            security: {
              enabled: true,
              safeBrowsingKey: '',
              hasSafeBrowsingKey: false,
              virusTotalKey: '',
              hasVirusTotalKey: false,
              trustedDomains: []
            }
          }
        }
        return {}
      }
    })
    const settings = useSettingsStore()
    settings.loaded = true
    const toast = vi.fn()
    const { clearKey } = useSecurityKeys(settings, toast)

    const ok = await clearKey('safeBrowsing')

    expect(ok).toBe(true)
    // 提交对象里带有 clear 标记（后端据此删除密文）
    expect(savedPayloads[0].security.clearSafeBrowsingKey).toBe(true)
    // 重拉后内存里不再有该标记
    expect(invoke.mock.calls.some(([c]) => c === 'settings:get')).toBe(true)
    expect('clearSafeBrowsingKey' in settings.settings.security).toBe(false)
    expect(settings.settings.security.hasSafeBrowsingKey).toBe(false)
    expect(toast).toHaveBeenCalledWith('API Key 已清除', 'info')
  })
})
