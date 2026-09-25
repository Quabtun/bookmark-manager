/**
 * electron-updater stub（侧车环境）
 *
 * updater.js 的 loadAutoUpdater() 已用 try/catch 包裹：
 * 拿到 autoUpdater === undefined 时会在下一行抛 TypeError 并被捕获，
 * 自动退回「手动下载安装包」模式，不影响其它功能。
 */
export const autoUpdater = undefined
export default { autoUpdater }
