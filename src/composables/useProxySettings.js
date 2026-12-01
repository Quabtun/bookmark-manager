import { reactive, ref } from 'vue'

/**
 * 代理表单 ↔ 设置存储的桥接。
 *
 * 关键约束：
 * - 「保存代理」在关闭代理时也必须能落盘（按钮不可被 v-if 隐藏）；
 * - 每次保存成功后重新 `store.load()`，保证 `hasPassword` 徽标与后端内存态一致；
 * - 密码只单向写入，落盘后立即从表单清空。
 *
 * @param {{ settings: any, save: Function, load: Function }} store 设置 store（测试可注入替身）
 */
export function useProxySettings(store) {
  const proxyMsg = ref('')
  const proxyForm = reactive({
    enabled: false,
    host: '',
    port: '',
    type: 'http',
    username: '',
    password: ''
  })

  function currentProxy() {
    return store.settings?.proxy || {}
  }

  function syncProxyForm() {
    const proxy = currentProxy()
    proxyForm.enabled = proxy.enabled === true
    proxyForm.host = proxy.host || ''
    proxyForm.port = proxy.port || ''
    proxyForm.type = proxy.type || 'http'
    proxyForm.username = proxy.username || ''
    proxyForm.password = ''
  }

  async function saveProxy() {
    if (!proxyForm.enabled) {
      const ok = await store.save({ proxy: { ...currentProxy(), enabled: false } })
      if (!ok) return false
      proxyForm.password = ''
      await store.load()
      syncProxyForm()
      proxyMsg.value = '代理已关闭'
      return true
    }
    const patch = {
      ...currentProxy(),
      enabled: true,
      host: proxyForm.host.trim(),
      port: proxyForm.port.trim(),
      type: proxyForm.type,
      username: proxyForm.username.trim(),
      password: proxyForm.password,
      clearPassword: false
    }
    const ok = await store.save({ proxy: patch })
    if (!ok) return false
    proxyForm.password = ''
    await store.load()
    syncProxyForm()
    proxyMsg.value = '代理配置已保存'
    return true
  }

  /** 取消勾选「启用代理」时立即持久化关闭，避免只能启用不能关闭。 */
  async function onProxyToggle() {
    if (!proxyForm.enabled) await saveProxy()
  }

  async function clearProxyPassword() {
    const ok = await store.save({ proxy: { ...currentProxy(), password: '', clearPassword: true } })
    if (!ok) return false
    proxyForm.password = ''
    await store.load()
    syncProxyForm()
    proxyMsg.value = '代理密码已清空'
    return true
  }

  return { proxyForm, proxyMsg, syncProxyForm, saveProxy, onProxyToggle, clearProxyPassword }
}
