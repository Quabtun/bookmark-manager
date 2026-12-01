import { ref } from 'vue'

/**
 * 云查 API Key ↔ 设置存储的桥接。
 *
 * 安全约束（Prompt FINAL-F 3.3）：
 * - 保存失败绝不弹成功提示，也绝不把明文留在内存；
 * - 保存 / 清空成功后立即 `store.load()`，让后端掩码后的 `has*` 覆盖内存，
 *   从而同时清掉明文 Key 与粘滞的 `clear*Key` 标记（与 useProxySettings 一致）；
 * - `clear*` 标记只允许出现在本次提交对象里，绝不进入 Pinia 状态。
 *
 * @param {{ settings: any, save: Function, load: Function }} store 设置 store（测试可注入替身）
 * @param {() => void} [notify] 成功提示回调（默认 window.$toast）
 */
export function useSecurityKeys(store, notify) {
  /** 输入框草稿：只承载待提交的新值，成功后立即清空 */
  const keys = ref({ safeBrowsing: '', virusTotal: '' })
  const saving = ref(false)

  const toast = (message, type) => {
    if (typeof notify === 'function') notify(message, type)
    else window.$toast?.(message, type)
  }

  function section() {
    const security = store.settings?.security
    return security && typeof security === 'object' ? security : {}
  }

  /**
   * 保存云查 Key（只提交非空项）。
   * @returns {Promise<boolean>} 是否真正保存成功
   */
  async function saveKeys() {
    if (saving.value) return false
    const safeBrowsing = String(keys.value.safeBrowsing || '').trim()
    const virusTotal = String(keys.value.virusTotal || '').trim()
    if (!safeBrowsing && !virusTotal) return false

    const security = { ...section() }
    if (safeBrowsing) security.safeBrowsingKey = safeBrowsing
    if (virusTotal) security.virusTotalKey = virusTotal

    saving.value = true
    try {
      const ok = await store.save({ security })
      // 失败：保留输入供重试，绝不弹绿色成功
      if (!ok) return false
      keys.value = { safeBrowsing: '', virusTotal: '' }
      // 后端掩码态覆盖内存：明文 Key / clear* 标记就此消失
      await store.load()
      toast('云查 API Key 已保存', 'success')
      return true
    } finally {
      saving.value = false
    }
  }

  /**
   * 清空某个云 Key。
   * @param {'safeBrowsing'|'virusTotal'} kind
   * @returns {Promise<boolean>}
   */
  async function clearKey(kind) {
    if (saving.value) return false
    const security = { ...section() }
    if (kind === 'safeBrowsing') {
      security.clearSafeBrowsingKey = true
      security.safeBrowsingKey = ''
    } else {
      security.clearVirusTotalKey = true
      security.virusTotalKey = ''
    }
    saving.value = true
    try {
      const ok = await store.save({ security })
      if (!ok) return false
      await store.load()
      toast('API Key 已清除', 'info')
      return true
    } finally {
      saving.value = false
    }
  }

  return { keys, saving, saveKeys, clearKey }
}
