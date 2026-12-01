/**
 * 从桌面 / 浏览器把 URL 或书签文件拖进主区。
 *
 * 关键点：`text/bookmark-id` / `text/category-id` 是**内部拖拽**，
 * 必须原样透传给 FolderTree / WorkbenchSidebar 处理移动与归类，这里不能拦截；
 * 内部拖拽进行中（Pinia `dragPayload` 非空）时更不能 preventDefault，
 * 否则会盖掉文件夹树自己的 drop 落点。
 *
 * 文件拖放：本项目在 Windows 上关闭了 Tauri 原生拖放（`dragDropEnabled: false`，
 * 否则 HTML5 拖放会整体失效），拿不到真实路径，只能读 `dataTransfer.files` 的内容。
 * 内容原样交给后端按 kind 解析，绝不压扁成「标题 | URL」——那样会丢掉备注 / 标签 / 文件夹。
 */
import { ref } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useWorkbenchStore } from '../stores/workbench.js'
import { useEnrichment } from './useEnrichment.js'
import { useImportWizard } from './useImportWizard.js'

/** 拖入即走导入向导的书签文件后缀 */
export const IMPORTABLE_FILE = /\.(html?|json|csv|txt|md)$/i

/** 与后端 `MAX_IMPORT_BYTES` 保持一致：超限直接拦在前端，避免 WebView2 读大文件 OOM */
export const MAX_IMPORT_BYTES = 50 * 1024 * 1024

/**
 * 从拖放文本里逐行抽取 http(s) 链接：兼容 `标题 | URL`、`标题\tURL` 与纯 URL。
 * `#` 开头是 RFC 2483 `text/uri-list` 的注释行，必须跳过。
 * @param {string} raw
 * @returns {string[]}
 */
export function extractUrls(raw) {
  const out = []
  for (const line of String(raw || '').split(/\r?\n/)) {
    const text = line.trim()
    if (!text || text.startsWith('#')) continue
    // 一行里可能夹带标题，取最后一个 http(s) 开头到空白处的片段
    const match = text.match(/https?:\/\/\S+/i)
    if (match) out.push(match[0])
  }
  return out
}

/** 按扩展名映射后端 kind；不支持的类型返回空串 */
function kindOf(fileName) {
  const ext = String(fileName || '').toLowerCase().split('.').pop()
  if (ext === 'html' || ext === 'htm') return 'html'
  if (ext === 'json') return 'json'
  if (ext === 'csv') return 'csv'
  return ''
}

export function useUrlDrop() {
  const bm = useBookmarksStore()
  const wb = useWorkbenchStore()
  const enrichment = useEnrichment()
  const importWizard = useImportWizard()

  /** 是否显示拖放遮罩 */
  const dropOverlay = ref(false)
  /** 当前拖的是文件还是链接：决定遮罩文案 */
  const dropKind = ref('url')

  /**
   * 拖动的是书签 / 分类时应透传给子组件。
   * @param {DragEvent} e
   * @returns {boolean}
   */
  function isInternalDrag(e) {
    if (wb.dragPayload) return true
    const types = e.dataTransfer?.types || []
    return types.includes('text/bookmark-id') || types.includes('text/category-id')
  }

  /** 拖入的是系统文件（书签文件导入） */
  function hasFiles(e) {
    return (e.dataTransfer?.files?.length || 0) > 0 || (e.dataTransfer?.types || []).includes('Files')
  }

  /**
   * 拖入经过：外部 URL / 文本 / 书签文件都允许放下。
   * 内部拖拽直接 return，不调用 preventDefault。
   * @param {DragEvent} e
   */
  function onDragOver(e) {
    if (wb.dragPayload) {
      dropOverlay.value = false
      return
    }
    if (isInternalDrag(e)) return
    const types = e.dataTransfer?.types || []
    const files = hasFiles(e)
    if (!files && !(types.includes('text/uri-list') || types.includes('text/plain'))) return
    e.preventDefault()
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy'
    dropKind.value = files ? 'file' : 'url'
    dropOverlay.value = true
  }

  /**
   * 拖离：相关目标已不在本区才收起遮罩（避免子元素间抖动）。
   * @param {DragEvent} e
   */
  function onDragLeave(e) {
    if (wb.dragPayload) {
      dropOverlay.value = false
      return
    }
    if (!e.relatedTarget || !e.currentTarget.contains(e.relatedTarget)) dropOverlay.value = false
  }

  /**
   * 文件拖放：读原文 → 原样交给后端按 kind 解析。
   * HTML / JSON / CSV 走结构化解析，元数据完整保留；
   * .txt / .md 这类纯文本退化为「一行一条链接」。
   * @param {File} file
   */
  async function importDroppedFile(file) {
    if (!file) return null
    if (!IMPORTABLE_FILE.test(file.name || '')) {
      window.$toast?.('仅支持拖入 .html / .json / .csv / .txt 书签文件', 'warn')
      return null
    }
    // 超限拦在前端：WebView2 读 50MB+ 文本极易 OOM，且后端也会拒绝
    if (Number(file.size) > MAX_IMPORT_BYTES) {
      window.$toast?.('文件过大（超过 50MB），请确认选择了正确的书签文件', 'error')
      return null
    }
    let content = ''
    try {
      content = await file.text()
    } catch (err) {
      window.$toast?.(`读取文件失败: ${err?.message || err}`, 'error')
      return null
    }
    if (!String(content || '').trim()) {
      window.$toast?.(`「${file.name}」内容为空`, 'warn')
      return null
    }
    const kind = kindOf(file.name)
    if (kind) {
      // 结构化文件：保留备注 / 标签 / 文件夹等全部列，并带上真实文件名供新环境命名
      await importWizard.importFileContent(kind, content, file.name)
      return null
    }
    // 纯文本 / Markdown：只能按行抽链接
    const urls = extractUrls(content)
    if (urls.length === 0) {
      window.$toast?.(`「${file.name}」中没有可导入的 http(s) 链接`, 'warn')
      return null
    }
    await importWizard.previewText(urls.join('\n'))
    return null
  }

  /**
   * 放下：文件走导入向导；单条 URL 直接新增；多条 URL 也走导入向导。
   * @param {DragEvent} e
   */
  async function onDrop(e) {
    dropOverlay.value = false
    // 内部拖拽由文件夹树 / 侧边栏处理，主画布不能抢事件
    if (wb.dragPayload) return
    if (isInternalDrag(e)) return
    e.preventDefault()

    const files = e.dataTransfer?.files
    if (files && files.length > 0) {
      // 多文件时只取第一个，避免连续弹出多个导入向导
      return importDroppedFile(files[0])
    }

    const raw = e.dataTransfer.getData('text/uri-list') || e.dataTransfer.getData('text/plain') || ''
    const urls = extractUrls(raw)
    if (urls.length === 0) {
      window.$toast?.('无效的 URL', 'warn')
      return
    }
    // 多条链接：交给导入向导统一预览（去重 / 失效校验 / 选择目标文件夹）
    if (urls.length > 1) {
      await importWizard.previewText(urls.join('\n'))
      return null
    }
    const created = await bm.add({ url: urls[0] })
    if (created) {
      window.$toast?.('已添加书签', 'success')
      enrichment.enrichAfterAdd(created)
    }
    return created
  }

  return { dropOverlay, dropKind, onDragOver, onDragLeave, onDrop }
}
