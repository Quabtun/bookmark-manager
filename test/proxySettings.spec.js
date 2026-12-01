/**
 * 代理开关回归：`SettingsView` 取消「启用代理」后必须能持久化关闭，
 * 且保存成功后重新 load() 让 hasPassword 徽标与后端同步。
 */
import { describe, expect, it, vi } from 'vitest'
import { useProxySettings } from '../src/composables/useProxySettings.js'

function fakeStore(initialProxy, afterLoad) {
  const store = {
    settings: { proxy: { ...initialProxy } },
    // 真实 store.save 返回布尔：失败时不刷新表单，测试替身必须同签名
    save: vi.fn(async () => true),
    load: vi.fn(async () => {
      store.settings = { proxy: { ...(afterLoad || initialProxy) } }
    })
  }
  return store
}

describe('代理设置 · 开关与密码态', () => {
  it('取消勾选后可保存 enabled:false 并刷新内存态', async () => {
    const store = fakeStore(
      { enabled: true, host: '127.0.0.1', port: '7890', hasPassword: true },
      { enabled: false, host: '127.0.0.1', port: '7890', hasPassword: false }
    )
    const proxy = useProxySettings(store)
    proxy.syncProxyForm()
    expect(proxy.proxyForm.enabled).toBe(true)

    proxy.proxyForm.enabled = false
    proxy.proxyForm.password = 'secret'
    await proxy.onProxyToggle()

    expect(store.save).toHaveBeenCalledTimes(1)
    expect(store.save.mock.calls[0][0].proxy.enabled).toBe(false)
    expect(store.load).toHaveBeenCalledTimes(1)
    expect(proxy.proxyForm.password).toBe('')
    expect(proxy.proxyForm.enabled).toBe(false)
    expect(proxy.proxyMsg.value).toBe('代理已关闭')
  })

  it('启用代理保存后清空密码并重新同步 hasPassword', async () => {
    const store = fakeStore(
      { enabled: false, host: '', port: '', hasPassword: false },
      { enabled: true, host: '10.0.0.2', port: '8080', type: 'http', hasPassword: true }
    )
    const proxy = useProxySettings(store)
    proxy.syncProxyForm()
    proxy.proxyForm.enabled = true
    proxy.proxyForm.host = '10.0.0.2'
    proxy.proxyForm.port = '8080'
    proxy.proxyForm.password = 'p@ss'

    await proxy.saveProxy()

    const saved = store.save.mock.calls[0][0].proxy
    expect(saved.enabled).toBe(true)
    expect(saved.host).toBe('10.0.0.2')
    expect(saved.password).toBe('p@ss')
    expect(saved.clearPassword).toBe(false)
    expect(proxy.proxyForm.password).toBe('')
    expect(store.load).toHaveBeenCalledTimes(1)
  })

  it('清空密码后重新 load 并复位表单密码', async () => {
    const store = fakeStore(
      { enabled: true, host: '127.0.0.1', hasPassword: true },
      { enabled: true, host: '127.0.0.1', hasPassword: false }
    )
    const proxy = useProxySettings(store)
    proxy.syncProxyForm()
    proxy.proxyForm.password = 'x'
    await proxy.clearProxyPassword()
    expect(store.save.mock.calls[0][0].proxy.clearPassword).toBe(true)
    expect(store.load).toHaveBeenCalledTimes(1)
    expect(proxy.proxyForm.password).toBe('')
  })
})
