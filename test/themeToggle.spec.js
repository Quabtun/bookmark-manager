/**
 * Prompt T1 主题切换回归：
 * - 明暗基底 colorMode 与强调色主题 theme 解耦；
 * - ocean / custom 预设切暗色时保留原 theme 与强调色；
 * - light / dark / system 正常互切，系统偏好实时响应；
 * - 顶栏按钮在浅色态渲染「暗色」，切换后渲染「浅色」。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createSSRApp } from 'vue'
import { renderToString } from '@vue/server-renderer'
import { createPinia, setActivePinia } from 'pinia'
import { useSettingsStore } from '../src/stores/settings.js'
import WorkbenchTopBar from '../src/components/workbench/WorkbenchTopBar.vue'

function installDom({ systemDark = false } = {}) {
  const classes = new Set()
  const dataset = {}
  const cssVars = new Map()
  const mediaListeners = []
  const root = {
    classList: {
      add: (...names) => names.forEach((name) => classes.add(name)),
      remove: (...names) => names.forEach((name) => classes.delete(name)),
      contains: (name) => classes.has(name),
      toggle: (name, force) => {
        const on = force === undefined ? !classes.has(name) : !!force
        if (on) classes.add(name)
        else classes.delete(name)
        return on
      }
    },
    dataset,
    style: { setProperty: (key, value) => cssVars.set(key, value) },
    get className() {
      return [...classes].join(' ')
    }
  }
  const storage = new Map()
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key)
  }
  globalThis.document = { documentElement: root, body: { style: {} } }
  const media = {
    matches: systemDark,
    addEventListener: (_event, cb) => mediaListeners.push(cb),
    removeEventListener: vi.fn()
  }
  globalThis.window = {
    api: {
      invoke: vi.fn(async (channel) => (channel === 'settings:save' ? { ok: true } : {})),
      on: () => () => {}
    },
    $toast: vi.fn(),
    matchMedia: vi.fn(() => media),
    dispatchEvent: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn()
  }
  return {
    classes,
    dataset,
    cssVars,
    media,
    setSystemDark(value) {
      media.matches = value
      mediaListeners.forEach((cb) => cb({ matches: value }))
    },
    cached: () => JSON.parse(storage.get('bm.settings.bootstrap.v1') || 'null')
  }
}

describe('主题切换 · colorMode 与 theme 解耦', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('ocean 预设切暗色：保留 theme 与青蓝强调色，并持久化 colorMode', async () => {
    const dom = installDom()
    const store = useSettingsStore()
    store.settings.theme = 'ocean'
    store.settings.colorMode = 'light'
    store.applyTheme()
    expect(dom.classes.has('dark')).toBe(false)
    expect(dom.classes.has('theme-ocean')).toBe(true)

    await store.toggleDarkMode()

    expect(store.settings.theme).toBe('ocean')
    expect(store.settings.colorMode).toBe('dark')
    expect(store.isDark).toBe(true)
    expect(dom.classes.has('dark')).toBe(true)
    expect(dom.classes.has('theme-ocean')).toBe(true)
    expect(dom.dataset.colorMode).toBe('dark')
    expect(dom.cssVars.get('--accent-500')).toBe('#0891b2')
    expect(dom.cssVars.get('--accent-50')).toBe('#0891b229')
    expect(dom.cached()).toMatchObject({ theme: 'ocean', colorMode: 'dark' })

    // 再切回浅色，同样不覆盖配色
    await store.toggleDarkMode()
    expect(store.settings.theme).toBe('ocean')
    expect(store.settings.colorMode).toBe('light')
    expect(dom.classes.has('dark')).toBe(false)
    expect(dom.cssVars.get('--accent-500')).toBe('#0891b2')
  })

  it('custom 预设切暗色：保留自定义强调色，accent-50 使用半透明暗色底', async () => {
    const dom = installDom()
    const store = useSettingsStore()
    store.settings.theme = 'custom'
    store.settings.customAccentColor = '#ff6600'
    store.settings.colorMode = 'light'
    store.applyTheme()

    await store.toggleDarkMode()

    expect(store.settings.theme).toBe('custom')
    expect(store.settings.colorMode).toBe('dark')
    expect(dom.classes.has('dark')).toBe(true)
    expect(dom.cssVars.get('--accent-500')).toBe('#ff6600')
    expect(dom.cssVars.get('--accent-50')).toBe('#ff660029')
  })

  it('light / dark / system 互切并同步 theme 与 colorMode', async () => {
    const dom = installDom({ systemDark: false })
    const store = useSettingsStore()
    store.settings.theme = 'light'
    store.settings.colorMode = 'light'
    store.applyTheme()
    expect(store.isDark).toBe(false)

    await store.toggleDarkMode()
    expect(store.settings.theme).toBe('dark')
    expect(store.settings.colorMode).toBe('dark')
    expect(dom.classes.has('dark')).toBe(true)

    await store.toggleDarkMode()
    expect(store.settings.theme).toBe('light')
    expect(store.settings.colorMode).toBe('light')
    expect(dom.classes.has('dark')).toBe(false)

    // system：colorMode=system 时跟随 matchMedia，系统变暗立即生效
    store.settings.theme = 'system'
    store.settings.colorMode = 'system'
    store.applyTheme()
    expect(dom.classes.has('dark')).toBe(false)
    dom.setSystemDark(true)
    expect(store.isDark).toBe(true)
    expect(dom.classes.has('dark')).toBe(true)
    expect(dom.dataset.colorMode).toBe('dark')
  })

  it('theme 为 light/dark 时优先锁定明暗，不受 colorMode 干扰', () => {
    installDom({ systemDark: true })
    const store = useSettingsStore()
    store.settings.theme = 'light'
    store.settings.colorMode = 'dark'
    expect(store.isDark).toBe(false)
    store.settings.theme = 'dark'
    store.settings.colorMode = 'light'
    expect(store.isDark).toBe(true)
  })

  it('设置页 setColorMode 在 theme 锁定 dark 后能真正移除 html.dark', async () => {
    const dom = installDom()
    const store = useSettingsStore()
    // 模拟顶栏「暗色」按钮：theme 与 colorMode 同时锁定为 dark
    store.settings.theme = 'dark'
    store.settings.colorMode = 'dark'
    store.applyTheme()
    expect(dom.classes.has('dark')).toBe(true)

    // 设置页点「浅色」：必须同步改写 theme，页面才真的变亮
    expect(await store.setColorMode('light')).toBe(true)
    expect(store.settings.theme).toBe('light')
    expect(dom.classes.has('dark')).toBe(false)

    // 再切回「暗色」，随后点「跟随系统」也要即时生效
    await store.setColorMode('dark')
    expect(dom.classes.has('dark')).toBe(true)
    await store.setColorMode('system')
    expect(store.settings.theme).toBe('system')
    // 本用例系统偏好为浅色
    expect(dom.classes.has('dark')).toBe(false)
  })
})

describe('顶栏主题按钮 · 目标动作语义', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('浅色态渲染「暗色 + moon」，切换后渲染「浅色 + sun」', async () => {
    installDom()
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useSettingsStore()
    store.settings.theme = 'ocean'
    store.settings.colorMode = 'light'
    store.applyTheme()

    const app = createSSRApp(WorkbenchTopBar)
    app.use(pinia)
    const lightHtml = await renderToString(app)
    expect(lightHtml).toContain('暗色')
    expect(lightHtml).toContain('切换为暗色模式')
    expect(lightHtml).toContain('M21 12.79A9 9 0 1 1 11.21 3')
    expect(lightHtml).toContain('aria-pressed="false"')

    await store.toggleDarkMode()
    expect(store.settings.theme).toBe('ocean')

    const darkApp = createSSRApp(WorkbenchTopBar)
    darkApp.use(pinia)
    const darkHtml = await renderToString(darkApp)
    expect(darkHtml).toContain('浅色')
    expect(darkHtml).toContain('切换为浅色模式')
    expect(darkHtml).toContain('M12 2v2')
    expect(darkHtml).toContain('aria-pressed="true"')
  })
})
