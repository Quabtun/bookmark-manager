/**
 * Node ESM 解析钩子：把 'electron' 解析到 electron-shim.mjs
 *
 * electron/main/*.js 顶部写死了 `import { ipcMain } from 'electron'`，
 * 但我们是在纯 Node 侧车里运行它们（没有 Electron 运行时）。
 * 通过 module.register 注册 resolve 钩子即可零改动完成替换。
 *
 * electron-updater 同理指向一个最小 stub（updater.js 内部已 try/catch，
 * 拿不到 autoUpdater 会自动退回手动更新模式）。
 */
import { pathToFileURL } from 'node:url'

const SHIM_URL = new URL('./electron-shim.mjs', import.meta.url).href
const UPDATER_STUB_URL = new URL('./electron-updater-stub.mjs', import.meta.url).href

export async function resolve(specifier, context, nextResolve) {
  if (specifier === 'electron') {
    return { url: SHIM_URL, shortCircuit: true, format: 'module' }
  }
  if (specifier === 'electron-updater') {
    return { url: UPDATER_STUB_URL, shortCircuit: true, format: 'module' }
  }
  return nextResolve(specifier, context)
}
