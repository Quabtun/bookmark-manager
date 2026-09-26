/**
 * 浏览器降级 API：当 window.api（Electron 注入）不存在时，提供一个完全在前端
 * 跑通演示用的最小实现：数据走 localStorage，Electron 专属能力（截图/校验/
 * 地理位置/插件/更新等）走 stub 提示。
 *
 * 设计目标：不动业务代码，仅替换 IPC 通道。靠自身检测 window.api 来决定是否激活。
 */
(function installApiFallback() {
  if (typeof window === 'undefined') return
  if (window.api && typeof window.api.invoke === 'function') return  // Electron 真 IPC 已就位

  // ------------------- generic helpers -------------------
  const LS_KEYS = {
    bookmarks: 'bm-fallback-bookmarks',
    categories: 'bm-fallback-categories',
    settings: 'bm-fallback-settings'
  }
  function load(key, fallback) {
    try {
      const raw = localStorage.getItem(key)
      return raw == null ? fallback : JSON.parse(raw)
    } catch { return fallback }
  }
  function save(key, value) {
    try { localStorage.setItem(key, JSON.stringify(value)) } catch {}
  }
  function deepClone(v) { return v == null ? v : JSON.parse(JSON.stringify(v)) }
  function rid() {
    return 'bm-' + Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 8)
  }
  function uid(prefix = 'cat-') {
    return prefix + Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 8)
  }
  function stamp(o) {
    o.updatedAt = new Date().toISOString()
    return o
  }
  function rejectUnimplemented(channel, args) {
    console.info('[apiFallback]', channel, '未在浏览器中实现，返回 mock；参数：', args)
    return Promise.reject(new Error('NOT_IMPLEMENTED_IN_WEB:' + channel))
  }

  // ------------------- bookmarks -------------------
  function bmList() {
    return load(LS_KEYS.bookmarks, [])
  }
  function bmSave(list) {
    save(LS_KEYS.bookmarks, list)
    return list
  }
  function bmAdd(input) {
    const list = bmList()
    const bm = {
      id: rid(),
      createdAt: new Date().toISOString(),
      recycled: false,
      archived: false,
      openCount: 0,
      tags: [],
      notes: '',
      ...input
    }
    list.unshift(bm)
    bmSave(list)
    return bm
  }
  function bmUpdate(id, patch) {
    const list = bmList()
    const i = list.findIndex(b => b.id === id)
    if (i === -1) return null
    list[i] = stamp({ ...list[i], ...patch })
    bmSave(list)
    return list[i]
  }
  function bmDelete(id) {
    const list = bmList()
    const next = list.filter(b => b.id !== id)
    bmSave(next)
    return true
  }
  function bmUpdateBatch(updates) {
    const list = bmList()
    let count = 0
    for (const u of updates) {
      const i = list.findIndex(b => b.id === u.id)
      if (i !== -1) { list[i] = stamp({ ...list[i], ...u.data }); count++ }
    }
    bmSave(list)
    return count
  }
  function bmReorder(orders) {
    const list = bmList()
    for (const o of orders) {
      const i = list.findIndex(b => b.id === o.id)
      if (i !== -1) list[i] = { ...list[i], order: o.order }
    }
    bmSave(list)
    return true
  }

  // ------------------- categories -------------------
  function catList() {
    return load(LS_KEYS.categories, [])
  }
  function catSave(list) {
    save(LS_KEYS.categories, list)
    return list
  }

  // ------------------- settings -------------------
  function settingsGet() {
    return load(LS_KEYS.settings, null)
  }
  function settingsSave(s) {
    save(LS_KEYS.settings, s)
    return s
  }

  // ------------------- seed (no data yet -> 演示用示例数据) -------------------
  function seedDemoIfEmpty() {
    if (bmList().length > 0) return
    const now = new Date().toISOString()

    const cats = [
      { id: 'cat-demo-dev', name: '开发', color: '#3563ff', icon: '💻', parentId: null, order: 0, createdAt: now, expanded: true },
      { id: 'cat-demo-ai',  name: 'AI',   color: '#7c3aed', icon: '🤖', parentId: null, order: 1, createdAt: now, expanded: true },
      { id: 'cat-demo-read', name: '阅读', color: '#059669', icon: '📚', parentId: null, order: 2, createdAt: now, expanded: false }
    ]
    catSave(cats)

    const samples = [
      { title: 'Vue 3 文档', url: 'https://vuejs.org', categoryId: 'cat-demo-dev', tags: ['vue', '框架'] },
      { title: 'MDN Web Docs', url: 'https://developer.mozilla.org', categoryId: 'cat-demo-dev', tags: ['api', '参考'] },
      { title: 'GitHub', url: 'https://github.com', categoryId: 'cat-demo-dev', tags: ['git'] },
      { title: 'OpenAI', url: 'https://openai.com', categoryId: 'cat-demo-ai', tags: ['llm'] },
      { title: 'Hugging Face', url: 'https://huggingface.co', categoryId: 'cat-demo-ai', tags: ['model'] },
      { title: '少数派', url: 'https://sspai.com', categoryId: 'cat-demo-read', tags: ['效率', '工具'] }
    ]
    const bms = samples.map(s => ({
      id: rid(),
      title: s.title, url: s.url, favicon: '',
      categoryId: s.categoryId,
      tags: s.tags,
      notes: '演示数据，由浏览器降级 API 自动生成。',
      status: 'unknown',
      openCount: 0,
      recycled: false, archived: false,
      createdAt: now, updatedAt: now
    }))
    bmSave(bms)

    if (!settingsGet()) {
      settingsSave({
        theme: 'system',
        accent: 'midnight',
        previewCacheLimitMB: 200,
        lockEnabled: false
      })
    }
  }

  // ------------------- install -------------------
  const handlers = {
    // data
    'bm:list': () => bmList(),
    'bm:save': (_, list) => bmSave(deepClone(list)),
    'bm:add': (_, input) => bmAdd(input || {}),
    'bm:update': (_, id, patch) => bmUpdate(id, patch),
    'bm:delete': (_, id) => bmDelete(id),
    'bm:updateBatch': (_, updates) => bmUpdateBatch(updates || []),
    'bm:reorder': (_, orders) => bmReorder(orders || []),

    'cat:list': () => catList(),
    'cat:save': (_, list) => catSave(deepClone(list)),

    'settings:get': () => settingsGet() || {},

    // ---- 只读展示类通道：演示模式给出无害默认值，
    //      避免触发全局 errorHandler 的红色错误横幅（Electron 中有真实实现） ----
    'preview:cacheSize': () => 0,
    'io:detectBrowsers': () => [],
    'settings:save': (_, s) => settingsSave(deepClone(s)),

    // noop for demo：弹个 toast 提示
    'app:resetData': () => {
      localStorage.removeItem(LS_KEYS.bookmarks)
      localStorage.removeItem(LS_KEYS.categories)
      localStorage.removeItem(LS_KEYS.settings)
      return true
    }
  }

  seedDemoIfEmpty()

  window.api = {
    invoke: (channel, ...args) => {
      const fn = handlers[channel]
      if (fn) {
        try {
          const r = fn(...args)
          return Promise.resolve(r)
        } catch (e) {
          return Promise.reject(e)
        }
      }
      // 未实现：警告但不抛错，避免演示时崩溃
      console.warn('[apiFallback] 通道在浏览器演示模式下未实现：', channel, args)
      window.$toast && window.$toast(`演示模式不支持：${channel}`, 'info')
      return Promise.reject(new Error('NOT_IMPLEMENTED_IN_WEB:' + channel))
    },
    on: (channel, _cb) => {
      // 全部静默 no-op，避免监听器报错
      return () => {}
    }
  }

  // 提示一下
  console.info(
    '%c[apiFallback]%c 浏览器演示模式已启动',
    'color:#3563ff;font-weight:bold', 'color:inherit',
    '\n数据存储在 localStorage（key 前缀 bm-fallback-*）。',
    '\n截图/校验/地理位置/插件/更新 等 Electron 专属功能未启用。'
  )
})()
