/**
 * 浮层注册表：name → { loader, type, model, selfHosted }
 *
 * - `type`: 'modal'（居中 + 遮罩） | 'drawer'（右滑面板，无遮罩）
 * - `model`: 目标组件是否接受 v-model（OverlayHost 会绑定 :model-value="true"）
 * - `selfHosted`: 目标组件内部自带 `<teleport to="body">` 与遮罩，OverlayHost 不再包壳
 *   （存量面板 SnapshotPanel / CookiePanel / CredentialPanel / CategoryManager /
 *     GeoInfoPanel 属于此类；PluginManager 用 fixed inset-0 自持，同样按 selfHosted 处理）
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
  cookie: { loader: () => import('../components/CookiePanel.vue'), type: 'modal', model: true, selfHosted: true },
  plugin: { loader: () => import('../components/PluginManager.vue'), type: 'modal', model: true, selfHosted: true },
  snapshot: { loader: () => import('../components/SnapshotPanel.vue'), type: 'modal', model: true, selfHosted: true },
  geo: { loader: () => import('../components/GeoInfoPanel.vue'), type: 'modal', model: true, selfHosted: true },
  categoryManager: { loader: () => import('../components/CategoryManager.vue'), type: 'modal', model: true, selfHosted: true },
  result: { loader: () => import('../components/ResultDialog.vue'), type: 'modal', model: true, selfHosted: false },

  // ---- 通用加载遮罩：以 closable:false 打开，任务进行中不可被 ESC / 遮罩点击关闭 ----
  loading: { loader: () => import('../components/dialogs/LoadingDialog.vue'), type: 'modal', model: true, selfHosted: false },

  // ---- 新增浮层 ----
  detail: { loader: () => import('../components/home/DetailPanel.vue'), type: 'drawer', model: false, selfHosted: false },
  qr: { loader: () => import('../components/dialogs/QrDialog.vue'), type: 'modal', model: false, selfHosted: false },
  tagManager: { loader: () => import('../components/dialogs/TagManagerDialog.vue'), type: 'modal', model: false, selfHosted: false },
  newFolder: { loader: () => import('../components/dialogs/FolderNameDialog.vue'), type: 'modal', model: false, selfHosted: false },
  dedupe: { loader: () => import('../components/dialogs/DedupePreviewDialog.vue'), type: 'modal', model: false, selfHosted: false },
  importResult: { loader: () => import('../components/dialogs/ImportResultDialog.vue'), type: 'modal', model: false, selfHosted: false },
  quickAdd: { loader: () => import('../components/dialogs/QuickAddDialog.vue'), type: 'modal', model: false, selfHosted: false },
  smartFolder: { loader: () => import('../components/dialogs/SmartFolderDialog.vue'), type: 'modal', model: false, selfHosted: false },
  confirm: { loader: () => import('../components/dialogs/ConfirmDialog.vue'), type: 'modal', model: false, selfHosted: false },
  prompt: { loader: () => import('../components/dialogs/PromptDialog.vue'), type: 'modal', model: false, selfHosted: false },
  mirror: { loader: () => import('../components/dialogs/MirrorCategoryDialog.vue'), type: 'modal', model: false, selfHosted: false },
  previewWindows: { loader: () => import('../components/dialogs/PreviewWindowsDialog.vue'), type: 'modal', model: false, selfHosted: false },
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
