import { ref } from 'vue'
import { useOverlay } from './useOverlay.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useWorkspaceStore } from '../stores/workspace.js'
import { useEnrichment } from './useEnrichment.js'

/**
 * 导入解析是否进行中。
 *
 * 定义在**模块作用域**：HomeView、WorkbenchToolbar、SettingsView 各自 `useImportWizard()`
 * 必须看到同一份加载态，否则工具栏在解析大文件时仍可被重复点击。
 */
const previewing = ref(false)

/**
 * 导入 / 归档导出流程编排。
 *
 * - HTML / JSON / CSV / 纯文本 / 拖放文件：后端解析 + 冲突检测 → 返回 plan → 打开向导；
 * - 加密归档：先选文件，再输入密码解密，最后进入同一个冲突向导；
 * - 导出：输入密码后由后端加密并写盘。
 */
export function useImportWizard() {
  const overlay = useOverlay()
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const workspace = useWorkspaceStore()
  const enrichment = useEnrichment()

  async function refresh() {
    await Promise.all([bm.reload(), cats.load()])
  }

  async function call(channel, ...args) {
    try {
      return await window.api.invoke(channel, ...args)
    } catch (err) {
      window.$toast?.(String(err?.message || err || '操作失败'), 'error')
      return null
    }
  }

  function openPlan(plan) {
    if (!plan) return
    if (plan.canceled) return
    if (plan.error) {
      window.$toast?.(plan.error, 'error')
      return
    }
    // 收尾只跑一次：完成 / ✕ / Esc / 遮罩关闭可能触发多次回调
    let finalized = false
    const finalize = async (result) => {
      if (finalized) return
      finalized = true
      // 强制新建环境：后端返回 env.id 时必须先完成工作区切换与数据加载，
      // 否则前端仍在旧环境上刷新，用户看到的还是导入前的书签。
      if (result?.env?.id) {
        await workspace.applyEnvSwitch(result.env.id)
        window.$toast?.(
          `已导入到新环境「${result.env.name || '导入书签'}」：新增 ${result.imported ?? 0} 条`,
          'success'
        )
        const newIds = bm.bookmarks.filter((item) => !item.recycled).map((item) => item.id)
        if (newIds.length > 0) enrichment.enrichAfterImport(newIds)
        return
      }
      if (result) {
        window.$toast?.(
          `导入完成：新增 ${result.imported ?? 0}，合并 ${result.merged ?? 0}，跳过 ${result.skipped ?? 0}`,
          'success'
        )
      }
      const before = new Set(bm.bookmarks.map((item) => item.id))
      await refresh()
      // 只对本次真正新增的书签跑后台富化，避免重复处理历史数据
      const newIds = bm.bookmarks.filter((item) => !before.has(item.id)).map((item) => item.id)
      if (newIds.length > 0) enrichment.enrichAfterImport(newIds)
    }
    overlay.open('importWizard', {
      plan,
      onDone: (result) => finalize(result),
      onCancel: () => {
        // 未导入任何数据时无需刷新；已导入的情况由弹窗卸载钩子统一收尾
      }
    })
  }

  /** 包一层 busy 状态：解析大文件期间禁用入口并给出反馈 */
  async function withPreviewing(task) {
    if (previewing.value) return null
    previewing.value = true
    try {
      return await task()
    } finally {
      previewing.value = false
    }
  }

  async function importHtml() {
    const plan = await withPreviewing(() => call('io:previewImportHtml'))
    openPlan(plan)
  }

  async function importJson() {
    const plan = await withPreviewing(() => call('io:previewImportJson'))
    openPlan(plan)
  }

  async function importCsv() {
    const plan = await withPreviewing(() => call('io:previewImportCsv'))
    openPlan(plan)
  }

  /** 打开「批量粘贴 URL」弹窗；成功后自动接导入向导 */
  function openBatchUrls() {
    overlay.open('batchAddUrls', {
      onDone: ({ plan }) => {
        // 先关掉粘贴弹窗，避免两层浮层叠在一起
        overlay.closeByName('batchAddUrls')
        openPlan(plan)
      }
    })
  }

  /** 打开浏览器同步中心的「从浏览器一键导入」标签 */
  function openBrowserImport() {
    overlay.open('browserSync', { initialTab: 'import' })
  }

  /** 扫描本机浏览器配置 → 生成新环境导入预览 → 直接进入导入向导 */
  async function previewBrowserProfile(profileId) {
    if (!profileId) return null
    const plan = await withPreviewing(() => call('browser:previewImport', { profileId }))
    if (!plan || plan.canceled) return null
    // 读取失败（空配置 / 文件损坏）时保留同步中心，方便用户切换其他浏览器配置
    if (plan.error) {
      window.$toast?.(plan.error, 'error')
      return null
    }
    // 只有在真正拿到计划后才关闭同步中心，避免与向导叠层
    overlay.closeByName('browserSync')
    openPlan(plan)
    return plan
  }

  /** 纯文本链接（多行粘贴 / 多行拖放）→ 预览后直接进向导 */
  async function previewText(text, targetCategoryId = '') {
    if (!String(text || '').trim()) return null
    const plan = await withPreviewing(() =>
      call('io:previewImportText', { text, targetCategoryId })
    )
    openPlan(plan)
    return plan
  }

  /** 拖放 .html / .htm / .json / .csv 文件 → 直接进导入向导 */
  async function importFilePath(path, targetCategoryId = '') {
    if (!path) return null
    const plan = await withPreviewing(() => call('io:previewImportFilePath', path, { targetCategoryId }))
    openPlan(plan)
    return plan
  }

  /**
   * 直接传文件内容预览（WebView2 关闭原生拖放后，前端拿不到真实路径）。
   * 与 `importFilePath` 不同：内容原样上传，由后端按 kind 路由，
   * 不会像「压扁成纯文本」那样丢掉备注 / 标签 / 文件夹等元数据。
   * @param {'html'|'json'|'csv'} kind
   * @param {string} content
   * @param {string} [fileName] 原始文件名：用于生成 `<文件名> · MM-DD` 的新环境建议名
   */
  async function importFileContent(kind, content, fileName = '') {
    if (!kind || !String(content || '').trim()) return null
    const plan = await withPreviewing(() =>
      call('io:previewImportContent', { kind, content, fileName: fileName || undefined })
    )
    openPlan(plan)
    return plan
  }

  async function importArchive() {
    const picked = await call('io:pickArchive')
    if (!picked || picked.canceled) return
    if (picked.error) {
      window.$toast?.(picked.error, 'error')
      return
    }
    overlay.open('prompt', {
      title: '输入归档密码',
      label: '加密归档',
      placeholder: '请输入导出时设置的密码',
      type: 'password',
      confirmText: '解密',
      onSubmit: async (password) => {
        const plan = await withPreviewing(() =>
          call('io:previewImportArchive', picked.path, password)
        )
        openPlan(plan)
      },
      onCancel: () => {}
    })
  }

  /**
   * 导出加密归档。
   * @param {string} [password] 省略时弹出密码输入框
   * @param {{includeRecycled?:boolean}} [options] 是否包含回收站书签（默认不含）
   */
  async function exportArchive(password, options = {}) {
    const includeRecycled = options.includeRecycled === true
    const run = async (pwd) => {
      const result = await call('io:exportArchive', pwd, { includeRecycled })
      if (!result) return false
      if (result.error) {
        window.$toast?.(result.error, 'error')
        return false
      }
      if (result.canceled) return false
      window.$toast?.(`已导出加密归档（${result.count ?? result.bookmarks ?? 0} 条书签）`, 'success')
      return true
    }
    // 调用方已拿到密码（如统一导出弹窗）：直接执行，不再二次弹框
    if (password) return run(password)
    overlay.open('prompt', {
      title: '设置归档密码',
      label: '加密 JSON 全量归档',
      placeholder: '至少 6 位，请妥善保管',
      type: 'password',
      confirmText: '导出',
      onSubmit: (value) => run(String(value || '')),
      onCancel: () => {}
    })
    return false
  }

  return {
    previewing,
    importHtml,
    importJson,
    importCsv,
    importArchive,
    importFilePath,
    importFileContent,
    previewText,
    openBatchUrls,
    openBrowserImport,
    previewBrowserProfile,
    openPlan,
    exportArchive
  }
}
