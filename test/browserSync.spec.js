/**
 * Prompt E3 前端回归：强制新建环境导入向导 + 浏览器同步中心。
 *
 * 覆盖：
 * - `overlayRegistry` 正确注册 `browserSync`；
 * - `ImportWizardDialog` 只展示新环境名称（不再有旧文件夹下拉），apply 携带 envName；
 * - `useImportWizard` 收到 `env.id` 时自动切换工作区；
 * - `BrowserSyncDialog` 在 Chromium 运行中禁用直写，且切换模式触发 dry-run 预览。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createRenderer, createSSRApp } from 'vue'
import { renderToString } from '@vue/server-renderer'
import { createPinia, setActivePinia } from 'pinia'
import { useImportWizard } from '../src/composables/useImportWizard.js'
import { useOverlay } from '../src/composables/useOverlay.js'
import { useWorkspaceStore } from '../src/stores/workspace.js'
import {
  hasOverlay,
  isSelfHosted,
  overlayType,
  usesVModel
} from '../src/composables/overlayRegistry.js'
import ImportWizardDialog from '../src/components/dialogs/ImportWizardDialog.vue'
import BrowserSyncDialog from '../src/components/dialogs/BrowserSyncDialog.vue'

/** 最小 window / localStorage 桩：Pinia store、toast 与 invoke 都依赖它 */
function installWindow(invoke) {
  const storage = new Map()
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key)
  }
  const toast = vi.fn()
  globalThis.window = {
    api: { invoke, on: () => () => {} },
    $toast: toast,
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    dispatchEvent: () => {},
    addEventListener: () => {},
    removeEventListener: () => {}
  }
  return { toast, storage }
}

/**
 * 无 DOM 环境下拿到组件实例：Vitest 在 node 下按 SSR 编译 .vue，
 * plugin-vue 的 setup 外壳会读取 `ssrContext.modules`（Symbol.for('v-scx')），
 * 因此补一个最小 SSR 上下文并覆写 render。
 */
function mountHeadless(Component, props) {
  const renderer = createRenderer({
    createElement: (type) => ({ type, children: [] }),
    createText: (text) => ({ type: '#text', text }),
    createComment: (text) => ({ type: '#comment', text }),
    setText: () => {},
    setElementText: () => {},
    insert: (child, parent) => {
      child.parent = parent
      parent.children.push(child)
    },
    remove: () => {},
    parentNode: (node) => node.parent || null,
    nextSibling: (node) => {
      const siblings = node.parent?.children || []
      return siblings[siblings.indexOf(node) + 1] || null
    },
    patchProp: () => {}
  })
  const app = renderer.createApp({ ...Component, render: () => null }, props)
  app.provide(Symbol.for('v-scx'), { modules: new Set() })
  app.mount({ type: 'root', children: [] })
  return app._instance.setupState
}

/** 等待挂载后的异步 onMounted / invoke 微任务完成 */
const flush = () => new Promise((resolve) => setTimeout(resolve, 0))

beforeEach(() => {
  setActivePinia(createPinia())
  useOverlay().closeAll()
})

describe('E3 · overlayRegistry', () => {
  it('browserSync 注册为受管模态浮层', () => {
    expect(hasOverlay('browserSync')).toBe(true)
    expect(overlayType('browserSync')).toBe('modal')
    expect(usesVModel('browserSync')).toBe(false)
    expect(isSelfHosted('browserSync')).toBe(false)
  })
})

describe('E3 · ImportWizardDialog 强制新环境', () => {
  const plan = {
    source: 'html',
    token: 'tk-1',
    total: 3,
    newCount: 2,
    exactCount: 1,
    similarCount: 0,
    categoryCount: 1,
    suggestedEnvName: 'Chrome 书签 · 12-01',
    conflicts: []
  }

  it('只展示新环境名称输入，不再出现「导入到文件夹」下拉', async () => {
    const app = createSSRApp(ImportWizardDialog, { plan })
    const html = await renderToString(app)
    expect(html).toContain('自动创建新环境')
    expect(html).toContain('新环境名称')
    expect(html).toContain('Chrome 书签 · 12-01')
    expect(html).not.toContain('导入到文件夹')
    expect(html).not.toContain('wb-select-tree')
  })

  it('apply 调用 io:applyImport 时携带裁剪后的 envName 与主题色', async () => {
    const invoke = vi.fn(async () => ({
      imported: 2,
      categoriesCreated: 1,
      env: { id: 'env-2', name: '我的环境' }
    }))
    installWindow(invoke)
    const dialog = mountHeadless(ImportWizardDialog, { plan })
    expect(dialog.envName).toBe('Chrome 书签 · 12-01')

    dialog.envName = '  我的环境  '
    await dialog.apply()

    expect(invoke).toHaveBeenCalledWith(
      'io:applyImport',
      expect.objectContaining({
        token: 'tk-1',
        policy: 'skip',
        envName: '我的环境',
        envColor: '#2563eb'
      })
    )
    expect(dialog.result.env).toEqual({ id: 'env-2', name: '我的环境' })
  })

  it('环境名为空时禁止提交', () => {
    installWindow(vi.fn(async () => ({})))
    const dialog = mountHeadless(ImportWizardDialog, { plan })
    dialog.envName = '   '
    expect(dialog.envNameError).toBeTruthy()
  })
})

describe('E3 · useImportWizard 自动切换新环境', () => {
  it('导入结果含 env.id 时先 applyEnvSwitch 再提示成功', async () => {
    const { toast } = installWindow(vi.fn(async () => ({})))
    const wizard = useImportWizard()
    const overlay = useOverlay()
    const workspace = useWorkspaceStore()
    const switchSpy = vi.spyOn(workspace, 'applyEnvSwitch').mockResolvedValue(undefined)

    wizard.openPlan({
      source: 'html',
      token: 'tk-2',
      total: 1,
      categoryCount: 0,
      conflicts: []
    })
    const entry = overlay.stack.value.find((item) => item.name === 'importWizard')
    expect(entry).toBeTruthy()

    await entry.props.onDone({ imported: 4, env: { id: 'env-3', name: '新环境' } })

    expect(switchSpy).toHaveBeenCalledWith('env-3')
    expect(toast).toHaveBeenCalledWith(
      expect.stringContaining('已导入到新环境「新环境」'),
      'success'
    )
  })
})

describe('E3 · BrowserSyncDialog 运行态与预览', () => {
  const profiles = [
    {
      id: 'chrome-1',
      browserKey: 'chrome',
      browserName: 'Google Chrome',
      engine: 'chromium',
      profileName: 'Default',
      bookmarkCount: 12,
      running: true,
      canDirectWrite: true,
      backups: ['Bookmarks.bmpro.bak.20260101-120000']
    },
    {
      id: 'ff-1',
      browserKey: 'firefox',
      browserName: 'Mozilla Firefox',
      engine: 'firefox',
      profileName: 'default',
      bookmarkCount: 8,
      running: false,
      canDirectWrite: false,
      backups: []
    }
  ]

  function previewResult() {
    return {
      ok: true,
      engine: 'chromium',
      running: true,
      totalSelected: 5,
      toAdd: 3,
      duplicateSkipped: 2,
      titleUpdated: 0,
      newFolders: 1,
      existingBrowserCount: 12,
      addSamples: [],
      duplicateSamples: []
    }
  }

  it('Chromium 运行中禁用直写，切换模式触发 browser:previewExport', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'browser:listProfiles') return { ok: true, profiles }
      if (channel === 'browser:previewExport') return previewResult()
      return {}
    })
    installWindow(invoke)
    const dialog = mountHeadless(BrowserSyncDialog, {
      initialTab: 'export',
      scope: 'all',
      totalCount: 5
    })
    await flush()

    expect(dialog.selectedProfileId).toBe('chrome-1')
    expect(dialog.isRunning).toBe(true)
    expect(dialog.canApply).toBe(false)
    expect(dialog.runningWarning).toContain('Google Chrome')
    expect(dialog.runningWarning).toContain('正在运行')

    dialog.mode = 'subfolder_dedup'
    await dialog.runPreview()

    const previewCall = invoke.mock.calls
      .filter(([channel]) => channel === 'browser:previewExport')
      .pop()
    expect(previewCall).toBeTruthy()
    expect(previewCall[1]).toMatchObject({
      profileId: 'chrome-1',
      mode: 'subfolder_dedup',
      targetRoot: 'bookmark_bar'
    })
    expect(dialog.preview.toAdd).toBe(3)
    expect(dialog.preview.duplicateSkipped).toBe(2)
    expect(dialog.previewTotal).toBe(5)
  })

  it('切到已关闭的 Firefox 配置后可提交（不拦截）', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'browser:listProfiles') return { ok: true, profiles }
      if (channel === 'browser:previewExport') {
        return { ...previewResult(), engine: 'firefox', running: false }
      }
      return {}
    })
    installWindow(invoke)
    const dialog = mountHeadless(BrowserSyncDialog, {
      initialTab: 'export',
      scope: 'all',
      totalCount: 5
    })
    await flush()

    dialog.selectProfile(profiles[1])
    await dialog.runPreview()

    expect(dialog.isRunning).toBe(false)
    expect(dialog.canApply).toBe(true)
    expect(dialog.isChromium).toBe(false)
  })
})

describe('E4-F · 视图范围与运行中降级', () => {
  const chromeRunning = {
    id: 'chrome-run',
    browserKey: 'chrome',
    browserName: 'Google Chrome',
    engine: 'chromium',
    profileName: 'Default',
    bookmarkCount: 12,
    running: true,
    canDirectWrite: true,
    backups: []
  }

  function previewResult() {
    return {
      ok: true,
      engine: 'chromium',
      running: true,
      totalSelected: 2,
      toAdd: 2,
      duplicateSkipped: 0,
      titleUpdated: 0,
      newFolders: 0,
      existingBrowserCount: 12,
      addSamples: [],
      duplicateSamples: []
    }
  }

  it('scope=view 时 browser:previewExport 携带 viewIds 映射后的 ids', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'browser:listProfiles') return { ok: true, profiles: [chromeRunning] }
      if (channel === 'browser:previewExport') return previewResult()
      return {}
    })
    installWindow(invoke)
    const dialog = mountHeadless(BrowserSyncDialog, {
      initialTab: 'export',
      scope: 'view',
      ids: [],
      viewIds: ['b1', 'b2'],
      totalCount: 2
    })
    await flush()
    await dialog.runPreview()

    const previewCall = invoke.mock.calls
      .filter(([channel]) => channel === 'browser:previewExport')
      .pop()
    expect(previewCall).toBeTruthy()
    expect(previewCall[1].ids).toEqual(['b1', 'b2'])
  })

  it('运行中降级按钮调用 browser:applyExport 并携带 forceHtml', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'browser:listProfiles') return { ok: true, profiles: [chromeRunning] }
      if (channel === 'browser:previewExport') return previewResult()
      if (channel === 'browser:applyExport') {
        return {
          ok: true,
          mode: 'html_guided',
          path: 'C:/tmp/browser-bookmarks-dedup.html',
          added: 3,
          skippedDuplicates: 2
        }
      }
      return {}
    })
    installWindow(invoke)
    const dialog = mountHeadless(BrowserSyncDialog, {
      initialTab: 'export',
      scope: 'all',
      totalCount: 5
    })
    await flush()

    await dialog.exportForceHtml()

    const applyCall = invoke.mock.calls.find(([channel]) => channel === 'browser:applyExport')
    expect(applyCall).toBeTruthy()
    expect(applyCall[1]).toMatchObject({
      profileId: 'chrome-run',
      forceHtml: true
    })
    expect(dialog.firefoxResult.path).toBe('C:/tmp/browser-bookmarks-dedup.html')
    expect(dialog.firefoxResult.skippedDuplicates).toBe(2)
  })
})

describe('E4-F · useImportWizard 边界', () => {
  it('previewBrowserProfile 返回 error 时保留 browserSync 浮层', async () => {
    const { toast } = installWindow(
      vi.fn(async (channel) =>
        channel === 'browser:previewImport' ? { error: '空配置' } : {}
      )
    )
    const wizard = useImportWizard()
    const overlay = useOverlay()
    overlay.open('browserSync', { initialTab: 'import' })

    const result = await wizard.previewBrowserProfile('bad-profile')

    expect(result).toBeNull()
    expect(overlay.stack.value.some((item) => item.name === 'browserSync')).toBe(true)
    expect(toast).toHaveBeenCalledWith('空配置', 'error')
  })

  it('importFileContent 将真实文件名作为 fileName 传给后端', async () => {
    const invoke = vi.fn(async (channel) =>
      channel === 'io:previewImportContent'
        ? { token: 'tk-file', source: 'html', total: 1, categoryCount: 0, conflicts: [] }
        : {}
    )
    installWindow(invoke)
    const wizard = useImportWizard()

    await wizard.importFileContent(
      'html',
      '<DT><A HREF="https://a.example/">A</A>',
      'my-links.html'
    )

    expect(invoke).toHaveBeenCalledWith(
      'io:previewImportContent',
      expect.objectContaining({
        kind: 'html',
        fileName: 'my-links.html'
      })
    )
  })
})
