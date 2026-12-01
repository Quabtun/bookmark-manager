/**
 * 浮层注册表：name → { loader, type, model, selfHosted }
 *
 * - `type`: 'modal'（居中 + 遮罩） | 'drawer'（右滑面板，无遮罩）
 * - `model`: 目标组件是否接受 v-model（OverlayHost 会绑定 :model-value="true"）
 * - `selfHosted`: 目标组件内部自带 `<teleport to="body">` 与遮罩，OverlayHost 不再包壳
 *   （存量面板 SnapshotPanel / CredentialPanel / CategoryManager 属于此类）
 *
 * 全部使用动态 import，避免首屏把所有面板打进主包。
 */
import { defineAsyncComponent } from 'vue'

/**
 * 把异步加载器包装成 Vue 异步组件（带缓存，避免每次 open 都新建组件对象）。
 * @template T
 * @param {() => Promise<T>} loader
 * @returns {T | any}
 */
function lazy(loader) {
  return defineAsyncComponent(loader)
}

/** @type {Record<string, {loader: () => Promise<any>, type: 'modal'|'drawer', model: boolean, selfHosted: boolean}>} */
const REGISTRY = {
  // ---- 存量面板（不改一行代码直接接入） ----
  credential: { loader: () => import('../components/CredentialPanel.vue'), type: 'modal', model: true, selfHosted: true },
  snapshot: { loader: () => import('../components/SnapshotPanel.vue'), type: 'modal', model: true, selfHosted: true },
  categoryManager: { loader: () => import('../components/CategoryManager.vue'), type: 'modal', model: true, selfHosted: true },
  environment: { loader: () => import('../components/CategoryEnvManager.vue'), type: 'modal', model: true, selfHosted: true },
  webdav: { loader: () => import('../components/workbench/WebDavPanel.vue'), type: 'modal', model: true, selfHosted: true },
  vault: { loader: () => import('../components/workbench/VaultPanel.vue'), type: 'modal', model: true, selfHosted: true },

  // ---- 新增浮层 ----
  qr: { loader: () => import('../components/dialogs/QrDialog.vue'), type: 'modal', model: false, selfHosted: false },
  reader: { loader: () => import('../components/workbench/ReaderDrawer.vue'), type: 'drawer', model: false, selfHosted: false },
  tagManager: { loader: () => import('../components/dialogs/TagManagerDialog.vue'), type: 'modal', model: false, selfHosted: false },
  importWizard: { loader: () => import('../components/dialogs/ImportWizardDialog.vue'), type: 'modal', model: false, selfHosted: false },
  batchAddUrls: { loader: () => import('../components/dialogs/BatchAddUrlsDialog.vue'), type: 'modal', model: false, selfHosted: false },
  exportDialog: { loader: () => import('../components/dialogs/ExportDialog.vue'), type: 'modal', model: false, selfHosted: false },
  browserSync: { loader: () => import('../components/dialogs/BrowserSyncDialog.vue'), type: 'modal', model: false, selfHosted: false },
  dedupe: { loader: () => import('../components/dialogs/DedupePreviewDialog.vue'), type: 'modal', model: false, selfHosted: false },
  confirm: { loader: () => import('../components/dialogs/ConfirmDialog.vue'), type: 'modal', model: false, selfHosted: false },
  securityWarning: { loader: () => import('../components/dialogs/SecurityWarningDialog.vue'), type: 'modal', model: false, selfHosted: false },
  prompt: { loader: () => import('../components/dialogs/PromptDialog.vue'), type: 'modal', model: false, selfHosted: false },
  folderName: { loader: () => import('../components/dialogs/FolderNameDialog.vue'), type: 'modal', model: false, selfHosted: false },
  shortcutHelp: { loader: () => import('../components/dialogs/ShortcutHelpDialog.vue'), type: 'modal', model: false, selfHosted: false }
}

/** @type {Record<string, any>} */
const CACHE = {}

/**
 * 解析浮层组件。
 * @param {string} name
 * @returns {any} Vue 组件（未注册返回 null）
 */
export function resolve(name) {
  const entry = REGISTRY[name]
  if (!entry) return null
  if (!CACHE[name]) CACHE[name] = lazy(entry.loader)
  return CACHE[name]
}

/**
 * 浮层类型：决定 OverlayHost 是否加遮罩。
 * @param {string} name
 * @returns {'modal'|'drawer'}
 */
export function overlayType(name) {
  return REGISTRY[name]?.type || 'modal'
}

/**
 * 目标组件是否自带 teleport + 遮罩。
 * @param {string} name
 * @returns {boolean}
 */
export function isSelfHosted(name) {
  return REGISTRY[name]?.selfHosted === true
}

/**
 * 目标组件是否接受 v-model。
 * @param {string} name
 * @returns {boolean}
 */
export function usesVModel(name) {
  return REGISTRY[name]?.model === true
}

/**
 * 是否已注册该名字。
 * @param {string} name
 * @returns {boolean}
 */
export function hasOverlay(name) {
  return Object.prototype.hasOwnProperty.call(REGISTRY, name)
}
