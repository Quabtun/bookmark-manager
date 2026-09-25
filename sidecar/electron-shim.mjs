/**
 * Electron API 垫片（Tauri 侧车专用）
 *
 * 目的：让 electron/main/*.js 里 30 个模块、100 个 safeHandle() 处理器
 * 不改动一行代码就能在纯 Node 进程里运行。
 *
 * 做法：
 *   - ipcMain.handle() → 收集进 HANDLERS Map（由 node-host 通过 stdin 分发）
 *   - app.getPath('userData') → 指向与 Electron 相同的真实数据目录
 *   - BrowserWindow.webContents.send() → 转成事件帧写回 stdout（宿主转发给前端）
 *   - dialog / shell / session / safeStorage → 本地等价实现或宿主反向 RPC
 */
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import crypto from 'node:crypto'
import { spawn } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const HERE = path.dirname(fileURLToPath(import.meta.url))
export const PROJECT_ROOT = path.resolve(HERE, '..')
export const APP_NAME = 'bookmark-manager'

// ---------------------------------------------------------------------------
// 宿主能力：由 node-host.mjs 注入
// ---------------------------------------------------------------------------
/** 主进程 → 渲染进程事件推送 */
export function emit(channel, payload) {
  try { globalThis.__BM_EMIT__?.(channel, payload) } catch { /* ignore */ }
}
/** 侧车 → 宿主反向 RPC（dialog 等必须有真实窗口的能力） */
function hostCall(method, params = {}) {
  if (typeof globalThis.__BM_HOST__ !== 'function') {
    throw new Error('宿主能力不可用：' + method + '（应用窗口未连接）')
  }
  return globalThis.__BM_HOST__(method, params)
}

// ---------------------------------------------------------------------------
// 路径：与 Electron app.getPath 保持一致，确保读到真实用户数据
// ---------------------------------------------------------------------------
const APPDATA = process.platform === 'win32'
  ? (process.env.APPDATA || path.join(os.homedir(), 'AppData', 'Roaming'))
  : process.platform === 'darwin'
    ? path.join(os.homedir(), 'Library', 'Application Support')
    : (process.env.XDG_DATA_HOME || path.join(os.homedir(), '.local', 'share'))

function userData() {
  if (process.env.BM_USER_DATA) return process.env.BM_USER_DATA
  return path.join(APPDATA, APP_NAME)
}

const PATH_FN = {
  home: () => os.homedir(),
  temp: () => os.tmpdir(),
  appData: () => APPDATA,
  userData,
  cache: () => path.join(userData(), 'Cache'),
  logs: () => path.join(userData(), 'logs'),
  desktop: () => path.join(os.homedir(), 'Desktop'),
  documents: () => path.join(os.homedir(), 'Documents'),
  downloads: () => path.join(os.homedir(), 'Downloads'),
  music: () => path.join(os.homedir(), 'Music'),
  pictures: () => path.join(os.homedir(), 'Pictures'),
  videos: () => path.join(os.homedir(), 'Videos'),
  exe: () => process.execPath,
  module: () => PROJECT_ROOT
}

// ---------------------------------------------------------------------------
// app
// ---------------------------------------------------------------------------
function readVersion() {
  try {
    return JSON.parse(fs.readFileSync(path.join(PROJECT_ROOT, 'package.json'), 'utf8')).version || '1.4.31'
  } catch { return '1.4.31' }
}

export const app = {
  name: APP_NAME,
  isPackaged: false,
  getName: () => APP_NAME,
  getVersion: readVersion,
  getAppPath: () => PROJECT_ROOT,
  getPath: (name) => (PATH_FN[name] ? PATH_FN[name]() : path.join(userData(), String(name))),
  setPath: () => {},
  getLocale: () => 'zh-CN',
  getSystemLocale: () => 'zh-CN',
  getLocaleCountryCode: () => 'CN',
  whenReady: () => Promise.resolve(),
  on: () => app,
  once: () => app,
  off: () => app,
  removeAllListeners: () => app,
  quit: () => { process.exit(0) },
  exit: (code = 0) => { process.exit(code) },
  relaunch: () => {},
  requestSingleInstanceLock: () => true,
  hasSingleInstanceLock: () => true,
  releaseSingleInstanceLock: () => {},
  focus: () => {},
  hide: () => {},
  show: () => {},
  dock: { show: () => {}, hide: () => {}, bounce: () => 0, setMenu: () => {} },
  setAsDefaultProtocolClient: () => true,
  removeAsDefaultProtocolClient: () => true,
  isDefaultProtocolClient: () => true,
  setLoginItemSettings: () => {},
  getLoginItemSettings: () => ({ openAtLogin: false }),
  setBadgeCount: () => true,
  getBadgeCount: () => 0,
  setAppUserModelId: () => {},
  commandLine: { appendSwitch: () => {}, removeSwitch: () => {}, hasSwitch: () => false, getSwitchValue: () => '' },
  accessibilitySupportEnabled: false,
  runningUnderRosettaTranslation: false,
  runningUnderARM64Translation: false
}

// ---------------------------------------------------------------------------
// ipcMain：核心 —— 把 handle() 收集成 Map
// ---------------------------------------------------------------------------
export const HANDLERS = new Map()

export const ipcMain = {
  handle(channel, fn) { HANDLERS.set(channel, fn); return ipcMain },
  handleOnce(channel, fn) { HANDLERS.set(channel, fn); return ipcMain },
  on: () => ipcMain,
  once: () => ipcMain,
  off: () => ipcMain,
  addListener: () => ipcMain,
  removeListener: () => ipcMain,
  removeAllListeners: () => ipcMain,
  removeHandler(channel) { HANDLERS.delete(channel); return ipcMain },
  emit: () => false,
  invoke: () => Promise.resolve(null)
}

/** 供 node-host 取走全部处理器 */
export function getHandlers() { return HANDLERS }

// ---------------------------------------------------------------------------
// BrowserWindow
// ---------------------------------------------------------------------------
let WIN_ID = 0

function makeWebContents(win) {
  const wc = {
    id: win.id,
    send: (channel, payload) => emit(channel, payload),
    postMessage: () => {},
    executeJavaScript: () => Promise.resolve(undefined),
    openDevTools: () => {}, closeDevTools: () => {}, isDevToolsOpened: () => false,
    reload: () => {}, reloadIgnoringCache: () => {}, stop: () => {},
    loadURL: () => Promise.resolve(), loadFile: () => Promise.resolve(),
    getURL: () => '', getTitle: () => '',
    capturePage: () => Promise.resolve(Buffer.alloc(0)),
    printToPDF: () => Promise.resolve(Buffer.alloc(0)),
    on: () => wc, once: () => wc, off: () => wc, removeAllListeners: () => wc,
    setWindowOpenHandler: () => {}, setUserAgent: () => {},
    session: null,
    insertCSS: () => Promise.resolve(''),
    setZoomFactor: () => {}, getZoomFactor: () => 1,
    focus: () => {}, isFocused: () => false,
    isLoading: () => false, isDestroyed: () => win.destroyed,
    setAudioMuted: () => {}, isAudioMuted: () => false
  }
  return wc
}

export class BrowserWindow {
  static getAllWindows() { return [] }
  static getFocusedWindow() { return null }
  static fromWebContents() { return null }
  static fromBrowserView() { return null }
  static fromId() { return null }

  constructor(opts = {}) {
    this.id = ++WIN_ID
    this.opts = opts
    this.destroyed = false
    this.visible = false
    this._events = new Map()
    this.webContents = makeWebContents(this)
    this.webContents.session = session.defaultSession
  }
  loadURL() { return Promise.resolve() }
  loadFile() { return Promise.resolve() }
  show() { this.visible = true }
  showInactive() { this.visible = true }
  hide() { this.visible = false }
  close() { this.destroyed = true; this._fire('closed') }
  destroy() { this.destroyed = true }
  focus() {} blur() {} restore() {} minimize() {} maximize() {} unmaximize() {} center() {}
  setBounds() {} getBounds() { return { x: 0, y: 0, width: this.opts.width || 1280, height: this.opts.height || 820 } }
  setSize() {} getSize() { const b = this.getBounds(); return [b.width, b.height] }
  setPosition() {} getPosition() { return [0, 0] }
  setContentBounds() {} getContentBounds() { return this.getBounds() }
  isDestroyed() { return this.destroyed }
  isMinimized() { return false }
  isMaximized() { return false }
  isFullScreen() { return false }
  isVisible() { return this.visible }
  isFocused() { return false }
  isModal() { return false }
  isResizable() { return true }
  isMovable() { return true }
  setTitle() {} getTitle() { return this.opts.title || '' }
  setMenuBarVisibility() {} setAutoHideMenuBar() {} setMenu() {} removeMenu() {}
  setAlwaysOnTop() {} isAlwaysOnTop() { return false }
  setSkipTaskbar() {} setResizable() {} setMovable() {} setMinimizable() {} setMaximizable() {}
  setFullScreen() {} setFullScreenable() {} setBackgroundColor() {} setOpacity() {} getOpacity() { return 1 }
  setIgnoreMouseEvents() {} setContentProtection() {} setProgressBar() {} setSheetOffset() {}
  setRepresentedFilename() {} setDocumentEdited() {} setAspectRatio() {} setThumbnailClip() {}
  setParentWindow() {} getParentWindow() { return null } setChildWindow() {}
  flashFrame() {} setVibrancy() {} setBackgroundMaterial() {} setWindowButtonVisibility() {}
  setTouchBar() {} setBrowserView() {} addTabbedWindow() {}
  capturePage() { return Promise.resolve(Buffer.alloc(0)) }
  once(ev, cb) { this._on(ev, cb, true); return this }
  on(ev, cb) { this._on(ev, cb, false); return this }
  off() { return this }
  removeListener() { return this }
  removeAllListeners() { this._events.clear(); return this }
  _on(ev, cb, onceFlag) {
    if (!this._events.has(ev)) this._events.set(ev, [])
    this._events.get(ev).push({ cb, onceFlag })
    // ready-to-show 立即触发，避免等待窗口的逻辑永久挂起
    if (ev === 'ready-to-show') setTimeout(() => { this.visible = true; this._fire(ev) }, 0)
  }
  _fire(ev, ...args) {
    const list = this._events.get(ev)
    if (!list) return
    this._events.set(ev, list.filter((h) => !h.onceFlag))
    for (const h of list) { try { h.cb(...args) } catch { /* ignore */ } }
  }
}

// ---------------------------------------------------------------------------
// dialog：需要真实窗口 → 走宿主反向 RPC
// ---------------------------------------------------------------------------
function pickOpts(a, b) {
  if (a instanceof BrowserWindow) return b || {}
  if (a && typeof a === 'object' && 'webContents' in a) return b || {}
  return (a && typeof a === 'object') ? a : (b || {})
}

export const dialog = {
  async showOpenDialog(win, opts) {
    const o = pickOpts(win, opts)
    const r = await hostCall('dialog.open', {
      title: o.title || '',
      defaultPath: o.defaultPath || undefined,
      filters: o.filters || undefined,
      properties: o.properties || ['openFile']
    })
    return { canceled: !!r.canceled, filePaths: r.filePaths || [] }
  },
  async showSaveDialog(win, opts) {
    const o = pickOpts(win, opts)
    const r = await hostCall('dialog.save', {
      title: o.title || '',
      defaultPath: o.defaultPath || undefined,
      filters: o.filters || undefined
    })
    return { canceled: !!r.canceled, filePath: r.filePath || '' }
  },
  async showMessageBox(win, opts) {
    const o = pickOpts(win, opts)
    const r = await hostCall('dialog.message', {
      type: o.type || 'none',
      title: o.title || '',
      message: o.message || '',
      detail: o.detail || '',
      buttons: o.buttons || ['确定'],
      defaultId: o.defaultId ?? 0,
      cancelId: o.cancelId ?? 0
    })
    return { response: r.response ?? 0, checkboxChecked: !!r.checkboxChecked }
  },
  showErrorBox(title, content) { console.error('[dialog]', title, content) },
  showCertificateTrustDialog() { return Promise.resolve() }
}

// ---------------------------------------------------------------------------
// shell：本地等价实现（无需回传宿主）
// ---------------------------------------------------------------------------
function openTarget(target) {
  const p = String(target)
  try {
    if (process.platform === 'win32') {
      spawn('cmd', ['/c', 'start', '', p], { detached: true, stdio: 'ignore' }).unref()
    } else if (process.platform === 'darwin') {
      spawn('open', [p], { detached: true, stdio: 'ignore' }).unref()
    } else {
      spawn('xdg-open', [p], { detached: true, stdio: 'ignore' }).unref()
    }
    return ''
  } catch (e) {
    return e.message
  }
}

export const shell = {
  openPath: (p) => Promise.resolve(openTarget(p)),
  openExternal: (u) => Promise.resolve(openTarget(u)),
  showItemInFolder(p) {
    const full = path.resolve(String(p))
    if (process.platform === 'win32') spawn('explorer', ['/select,', full], { detached: true, stdio: 'ignore' }).unref()
    else openTarget(path.dirname(full))
  },
  moveItemToTrash(p) {
    try { fs.rmSync(String(p), { recursive: true, force: true }); return true } catch { return false }
  },
  beep: () => {},
  writeShortcutLink: () => true,
  readShortcutLink: () => ({}),
  trashItem: (p) => Promise.resolve(shell.moveItemToTrash(p))
}

// ---------------------------------------------------------------------------
// session（Cookie 捕获在 Tauri 阶段二实现，这里给只读空实现）
// ---------------------------------------------------------------------------
const cookieJar = {
  get: () => Promise.resolve([]),
  set: () => Promise.resolve(),
  remove: () => Promise.resolve(),
  flushStore: () => Promise.resolve(),
  addListener: () => cookieJar,
  removeListener: () => cookieJar
}
const emptySession = () => ({
  cookies: cookieJar,
  webRequest: { onHeadersReceived: () => {}, onBeforeSendHeaders: () => {}, onCompleted: () => {} },
  protocol: { registerBufferProtocol: () => {}, handle: () => {} },
  setProxy: () => Promise.resolve(),
  resolveProxy: () => Promise.resolve('DIRECT'),
  clearStorageData: () => Promise.resolve(),
  clearCache: () => Promise.resolve(),
  clearHostResolverCache: () => Promise.resolve(),
  getUserAgent: () => '',
  setUserAgent: () => {},
  loadExtension: () => Promise.resolve(),
  on: () => {},
  once: () => {},
  removeAllListeners: () => {}
})

export const session = {
  defaultSession: emptySession(),
  fromPartition: () => emptySession(),
  fromPath: () => emptySession()
}

// ---------------------------------------------------------------------------
// safeStorage：用 node:crypto 的 AES-256-GCM 模拟（密钥绑定本机 + 本账户）
// 注意：Electron DPAPI 加密的旧数据无法解密，会走 loadEncrypted 的 fallback 分支。
// ---------------------------------------------------------------------------
const SAFE_KEY = crypto.scryptSync(
  `${os.hostname()}|${(os.userInfo().username) || 'user'}|bm-safe-storage`,
  'bookmark-manager-safe-storage-v1',
  32
)

export const safeStorage = {
  isEncryptionAvailable: () => true,
  getSelectedStorageBackend: () => 'node-aes-256-gcm',
  encryptString(plain) {
    const iv = crypto.randomBytes(12)
    const c = crypto.createCipheriv('aes-256-gcm', SAFE_KEY, iv)
    const body = Buffer.concat([c.update(String(plain), 'utf8'), c.final()])
    return Buffer.concat([Buffer.from('BM1'), iv, c.getAuthTag(), body])
  },
  decryptString(buf) {
    const b = Buffer.isBuffer(buf) ? buf : Buffer.from(buf)
    if (b.subarray(0, 3).toString('ascii') !== 'BM1') {
      throw new Error('当前环境无法解密（非原始 Windows 账户加密的数据）')
    }
    const iv = b.subarray(3, 15)
    const tag = b.subarray(15, 31)
    const body = b.subarray(31)
    const d = crypto.createDecipheriv('aes-256-gcm', SAFE_KEY, iv)
    d.setAuthTag(tag)
    return Buffer.concat([d.update(body), d.final()]).toString('utf8')
  }
}

// ---------------------------------------------------------------------------
// 其余被 import 的 API（保证 ESM 具名导入不报 SyntaxError）
// ---------------------------------------------------------------------------
const noopEmitter = () => ({
  on: () => {}, once: () => {}, off: () => {}, addListener: () => {}, removeListener: () => {},
  removeAllListeners: () => {}, emit: () => false, send: () => {}
})
const loose = (base) => new Proxy(base, {
  get(t, p) {
    if (p in t) return t[p]
    if (typeof p === 'symbol') return undefined
    return () => undefined
  }
})

export const nativeTheme = {
  shouldUseDarkColors: false,
  shouldUseHighContrastColors: false,
  shouldUseInvertedColorScheme: false,
  themeSource: 'system',
  on: () => nativeTheme,
  once: () => nativeTheme,
  off: () => nativeTheme,
  removeAllListeners: () => nativeTheme,
  emit: () => false
}

export const globalShortcut = {
  register: () => true,
  registerAll: () => true,
  isRegistered: () => false,
  unregister: () => {},
  unregisterAll: () => {}
}

export const ipcRenderer = {
  invoke: () => Promise.resolve(null),
  send: () => {}, sendSync: () => null, postMessage: () => {},
  sendTo: () => {}, sendToHost: () => {},
  on: () => ipcRenderer, once: () => ipcRenderer, off: () => ipcRenderer,
  addListener: () => ipcRenderer, removeListener: () => ipcRenderer,
  removeAllListeners: () => ipcRenderer
}

export const contextBridge = { exposeInMainWorld: () => {}, exposeInIsolatedWorld: () => {} }
export const webContents = { getAllWebContents: () => [], getFocusedWebContents: () => null, fromId: () => null }
export const powerMonitor = { getSystemIdleState: () => 'active', getSystemIdleTime: () => 0, on: () => {}, off: () => {}, once: () => {}, removeAllListeners: () => {} }
export const powerSaveBlocker = { start: () => 1, stop: () => true, isStarted: () => false }
export const screen = {
  getPrimaryDisplay: () => ({ id: 1, bounds: { x: 0, y: 0, width: 1920, height: 1080 }, workArea: { x: 0, y: 0, width: 1920, height: 1080 }, scaleFactor: 1 }),
  getAllDisplays: () => [screen.getPrimaryDisplay()],
  getDisplayNearestPoint: () => screen.getPrimaryDisplay(),
  getDisplayMatching: () => screen.getPrimaryDisplay(),
  getCursorScreenPoint: () => ({ x: 0, y: 0 }),
  on: () => screen, off: () => screen, once: () => screen, removeAllListeners: () => screen
}
export const clipboard = { readText: () => '', writeText: () => {}, readHTML: () => '', writeHTML: () => {}, clear: () => {}, availableFormats: () => [], readImage: () => null, writeImage: () => {} }
export const Notification = class Notification { constructor() {} show() {} close() {} static isSupported() { return false } }
export const Menu = { buildFromTemplate: () => ({ popup: () => {}, closePopup: () => {}, append: () => {}, items: [] }), setApplicationMenu: () => {}, getApplicationMenu: () => null, sendActionToFirstResponder: () => {} }
export const MenuItem = class MenuItem { constructor(o = {}) { Object.assign(this, o) } }
export const Tray = class Tray { constructor() {} setToolTip() {} setContextMenu() {} destroy() {} on() {} }
export const nativeImage = {
  createFromPath: () => ({ isEmpty: () => true, toPNG: () => Buffer.alloc(0), toDataURL: () => '', getSize: () => ({ width: 0, height: 0 }), resize: function () { return this } }),
  createFromBuffer: () => nativeImage.createFromPath(),
  createFromDataURL: () => nativeImage.createFromPath(),
  createEmpty: () => nativeImage.createFromPath()
}
export const protocol = { registerFileProtocol: () => {}, registerBufferProtocol: () => {}, registerStringProtocol: () => {}, handle: () => {}, isProtocolRegistered: () => false, unregisterProtocol: () => Promise.resolve(true) }
export const net = {
  request: () => ({ on: () => {}, once: () => {}, write: () => {}, end: () => {}, abort: () => {}, chunkedEncoding: false }),
  fetch: (...a) => globalThis.fetch(...a),
  isOnline: () => true,
  resolveHost: () => Promise.resolve({ addresses: [] })
}
export const systemPreferences = { isDarkMode: () => false, getColor: () => '#000000', getUserDefault: () => null, on: () => {}, off: () => {}, removeAllListeners: () => {} }
export const desktopCapturer = { getSources: () => Promise.resolve([]) }
export const inAppPurchase = { purchase: () => Promise.resolve(false), getProducts: () => Promise.resolve([]), canMakePayments: () => false }
export const BrowserView = class BrowserView { constructor() {} setBounds() {} destroy() {} get webContents() { return makeWebContents({ id: 0, destroyed: false }) } }
export const WebContentsView = class WebContentsView { constructor() {} setBounds() {} }
export const BaseWindow = class BaseWindow { constructor() {} show() {} hide() {} close() {} on() {} once() {} }
export const View = class View {}
export const utilityProcess = { fork: () => ({ on: () => {}, once: () => {}, postMessage: () => {}, kill: () => true }) }
export const crashReporter = { start: () => {}, getLastCrashReport: () => null, getUploadedReports: () => [] }
export const dock = app.dock
export const ShareMenu = class ShareMenu { constructor() {} popUp() {} close() {} }

export default {
  app, ipcMain, ipcRenderer, contextBridge, BrowserWindow, BrowserView, WebContentsView, BaseWindow,
  dialog, shell, session, safeStorage, nativeTheme, globalShortcut, screen, clipboard,
  Notification, Menu, MenuItem, Tray, nativeImage, protocol, net, powerMonitor, powerSaveBlocker,
  systemPreferences, desktopCapturer, inAppPurchase, webContents, utilityProcess, crashReporter,
  ShareMenu, HANDLERS, getHandlers, emit, PROJECT_ROOT, APP_NAME
}

export { noopEmitter, loose }
