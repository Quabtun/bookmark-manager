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

  /** 演示模式下的追踪参数剥离，与 Rust 侧规则保持一致 */
  function demoCleanUrl(raw) {
    try {
      const url = new URL(raw)
      const tracking = [
        'utm_source', 'utm_medium', 'utm_campaign', 'utm_term', 'utm_content', 'utm_id',
        'spm', 'scm', 'ref', 'ref_src', 'fbclid', 'gclid', 'yclid', 'mc_cid', 'mc_eid',
        'igshid', 'share_source', 'share_medium'
      ]
      for (const key of tracking) url.searchParams.delete(key)
      return url.toString()
    } catch {
      return raw
    }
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
    let changed = 0
    for (const o of orders) {
      const i = list.findIndex(b => b.id === o.id)
      if (i !== -1) {
        list[i] = { ...list[i], order: o.order }
        changed += 1
      }
    }
    bmSave(list)
    return { changed }
  }
  function bmDeleteBatch(ids) {
    const set = new Set(ids || [])
    const before = bmList()
    const next = before.filter(b => !set.has(b.id))
    bmSave(next)
    return { deleted: true, count: before.length - next.length }
  }
  /** 批量还原：清掉 recycled 标记（与 Rust bm:restoreBatch 同契约） */
  function bmRestoreBatch(ids) {
    const set = new Set(ids || [])
    const list = bmList()
    let count = 0
    for (let i = 0; i < list.length; i++) {
      if (set.has(list[i].id) && list[i].recycled) {
        list[i] = stamp({ ...list[i], recycled: false, recycledAt: null })
        count += 1
      }
    }
    bmSave(list)
    return { count }
  }
  /** 清空回收站：一次性移除所有 recycled 项（与 Rust bm:emptyTrash 同契约） */
  function bmEmptyTrash() {
    const list = bmList()
    const next = list.filter(b => !b.recycled)
    bmSave(next)
    return { count: list.length - next.length }
  }
  function bmRecycleBatch(ids) {
    const set = new Set(ids || [])
    const list = bmList()
    let count = 0
    for (let i = 0; i < list.length; i++) {
      if (set.has(list[i].id) && !list[i].recycled) {
        list[i] = stamp({ ...list[i], recycled: true })
        count += 1
      }
    }
    bmSave(list)
    return { count }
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
      {
        title: 'Vue 3 文档', url: 'https://vuejs.org', categoryId: 'cat-demo-dev', tags: ['vue', '框架'],
        description: '渐进式 JavaScript 框架，组合式 API 与响应式系统官方文档。',
        status: 'ok', statusCode: 200, responseTime: 84, pinned: true, readStatus: 'unread'
      },
      {
        title: 'MDN Web Docs', url: 'https://developer.mozilla.org', categoryId: 'cat-demo-dev', tags: ['api', '参考'],
        description: '面向 Web 开发者的权威技术参考，覆盖 HTML、CSS 与 JavaScript。',
        status: 'ok', statusCode: 200, responseTime: 112, readStatus: 'reading'
      },
      {
        title: 'GitHub', url: 'https://github.com/vuejs/core', categoryId: 'cat-demo-dev', tags: ['git'],
        description: '全球最大的代码托管与协作平台。',
        status: 'ok', statusCode: 200, responseTime: 96, readStatus: 'done'
      },
      {
        title: 'OpenAI', url: 'https://openai.com', categoryId: 'cat-demo-ai', tags: ['llm'],
        description: 'AI 研究与产品平台，GPT 系列模型官方站点。',
        status: 'ok', statusCode: 200, responseTime: 143, readStatus: 'unread'
      },
      {
        title: 'Hugging Face', url: 'https://huggingface.co', categoryId: 'cat-demo-ai', tags: ['model'],
        description: '开源模型、数据集与推理 Demo 的社区中心。',
        status: 'redirect', statusCode: 301, responseTime: 168, readStatus: 'unread'
      },
      {
        title: '少数派', url: 'https://sspai.com', categoryId: 'cat-demo-read', tags: ['效率', '工具'],
        description: '高效工作与品质生活的数字生活指南。',
        status: 'dead', statusCode: 404, responseTime: 0, readStatus: 'unread'
      }
    ]
    const bms = samples.map((s, i) => ({
      id: rid(),
      title: s.title, url: s.url, favicon: '',
      description: s.description,
      categoryId: s.categoryId,
      tags: s.tags,
      notes: '演示数据，由浏览器降级 API 自动生成。',
      status: s.status,
      statusCode: s.statusCode,
      responseTime: s.responseTime,
      statusCheckedAt: Date.now(),
      pinned: !!s.pinned,
      readStatus: s.readStatus,
      openCount: 0,
      recycled: false, archived: false,
      addedAt: Date.now() - i * 86400000,
      createdAt: now, updatedAt: now
    }))
    bmSave(bms)

    if (!settingsGet()) {
      settingsSave({
        theme: 'system',
        colorMode: 'system',
        accent: 'midnight',
        previewCacheLimitMB: 200,
        lockEnabled: false
      })
    }
  }

  // ------------------- demo import / archive（浏览器演示模式） -------------------
  /** 演示模式的浏览器配置：让 BrowserSyncDialog 在纯前端环境也能完整走通 */
  function demoBrowserProfiles() {
    const count = bmList().filter((item) => !item.recycled).length
    return [
      {
        id: 'demo-chrome-default',
        browserKey: 'chrome',
        browserName: 'Google Chrome',
        engine: 'chromium',
        profileName: 'Default',
        bookmarkCount: count,
        running: false,
        canDirectWrite: true,
        backups: ['Bookmarks.bmpro.bak.20260101-120000']
      },
      {
        id: 'demo-firefox-default',
        browserKey: 'firefox',
        browserName: 'Mozilla Firefox',
        engine: 'firefox',
        profileName: 'default-release',
        bookmarkCount: count,
        running: false,
        canDirectWrite: false,
        backups: []
      }
    ]
  }

  function demoImportPlan(source) {
    return {
      source,
      token: `imp-demo-${Date.now()}`,
      total: 12,
      newCount: 9,
      exactCount: 2,
      similarCount: 1,
      categoryCount: 2,
      conflictsTruncated: false,
      conflicts: [
        {
          incoming: { title: 'Vue 3 文档', url: 'https://vuejs.org/' },
          existing: { id: 'demo-1', title: 'Vue 3 文档', url: 'https://vuejs.org/' },
          reason: 'exact',
          score: 1
        },
        {
          incoming: { title: 'MDN Web Docs', url: 'https://developer.mozilla.org/' },
          existing: { id: 'demo-2', title: 'MDN Web Docs', url: 'https://developer.mozilla.org/en-US/' },
          reason: 'exact',
          score: 1
        },
        {
          incoming: { title: 'GitHub 开源社区', url: 'https://github.com/trending' },
          existing: { id: 'demo-3', title: 'GitHub', url: 'https://github.com/' },
          reason: 'similar',
          score: 0.86
        }
      ]
    }
  }

  // ------------------- demo jobs（浏览器演示模式的后台任务模拟） -------------------
  const listeners = new Map()
  const demoJobs = new Map()
  let demoJobSeq = 0

  function emit(channel, payload) {
    const set = listeners.get(channel)
    if (!set) return
    for (const cb of [...set]) {
      try {
        cb(payload)
      } catch (err) {
        console.error('[apiFallback] 事件回调异常', channel, err)
      }
    }
  }

  function demoJobStart(kind, total, payload = {}) {
    const id = `job-demo-${Date.now()}-${++demoJobSeq}`
    const job = {
      id,
      kind,
      status: 'running',
      total,
      done: 0,
      failed: 0,
      skipped: 0,
      concurrency: 6,
      percent: 0,
      currentUrl: '',
      createdAt: Date.now(),
      updatedAt: Date.now()
    }
    demoJobs.set(id, job)
    emit('job:update', { ...job })
    // 联网深度诊断：演示模式下逐条走 link:diagnose 的真实分流逻辑，
    // 让「判迁移/关闭」「需代理」「本地未启动」在浏览器里也能批量验证。
    const targets =
      kind === 'diagnose'
        ? (() => {
            const list = bmList()
            const ids = Array.isArray(payload?.bookmarkIds) ? payload.bookmarkIds : null
            if (!ids || ids.length === 0) return list.map((b) => b.id)
            const set = new Set(ids)
            return list.filter((b) => set.has(b.id)).map((b) => b.id)
          })()
        : []
    const timer = setInterval(() => {
      const current = demoJobs.get(id)
      if (!current || current.status === 'canceled') {
        clearInterval(timer)
        return
      }
      if (current.status !== 'running') return
      if (kind === 'diagnose' && targets[current.done]) {
        const bookmarkId = targets[current.done]
        const target = bmList().find((bookmark) => bookmark.id === bookmarkId)
        if (target) {
          const patch = handlers['link:diagnose'](target.url, target.id, { attempts: 2 })
          if (patch && patch.ok) {
            emit('bm:site-inspected', {
              ...Object.fromEntries(
                Object.entries(patch).filter(([key]) => key !== 'ok' && key !== 'id')
              ),
              id: target.id
            })
          }
        }
      }
      current.done = Math.min(current.total, current.done + 1)
      current.percent = Math.round((current.done / current.total) * 100)
      current.updatedAt = Date.now()
      if (current.done >= current.total) {
        current.status = 'completed'
        clearInterval(timer)
        emit('job:update', { ...current })
        emit('job:finished', { ...current })
      } else {
        emit('job:update', { ...current })
      }
    }, 1000)
    return { ...job }
  }

  function demoJobSet(id, status) {
    const job = demoJobs.get(id)
    if (!job) return { error: '任务不存在' }
    job.status = status
    job.updatedAt = Date.now()
    emit('job:update', { ...job })
    if (status === 'canceled') emit('job:finished', { ...job })
    return { ...job }
  }

  // ------------------- install -------------------
  function demoSecurityReport() {
    return {
      level: 'safe',
      score: 0,
      categories: [],
      signals: [],
      summary: '未发现明显钓鱼、病毒或恶意行为风险',
      trusted: false,
      analyzed: true,
      feedsUpdatedAt: null,
      checkedAt: Date.now()
    }
  }

  function demoFeedStatus(updatedAt = 0) {
    return {
      updatedAt,
      stale: true,
      refreshing: false,
      totalUrls: 0,
      malwareHosts: 0,
      phishingHosts: 0,
      sources: [
        { name: 'URLhaus', count: 0, updatedAt, error: '浏览器演示模式未同步' },
        { name: 'OpenPhish', count: 0, updatedAt, error: '浏览器演示模式未同步' },
        { name: 'Phishing Army', count: 0, updatedAt, error: '浏览器演示模式未同步' }
      ]
    }
  }

  function demoSecurityTrust(id, trusted, scope = 'bookmark') {
    const list = bmList()
    const item = list.find((bookmark) => bookmark.id === id)
    if (!item) return { error: '书签不存在' }
    const security = item.security && typeof item.security === 'object' ? deepClone(item.security) : {}
    security.trusted = trusted === true
    item.security = security
    bmSave(list)
    if (scope === 'domain') {
      try {
        const host = new URL(item.url).hostname.replace(/^www\./, '').toLowerCase()
        const current = settingsGet() || {}
        const section = current.security && typeof current.security === 'object' ? current.security : {}
        const domains = new Set(
          Array.isArray(section.trustedDomains)
            ? section.trustedDomains.map((entry) => String(entry).trim().toLowerCase()).filter(Boolean)
            : []
        )
        if (trusted) domains.add(host)
        else domains.delete(host)
        settingsSave({ ...current, security: { ...section, trustedDomains: [...domains] } })
      } catch {
        /* 演示模式忽略无效 URL */
      }
    }
    return { ok: true, security }
  }

  const handlers = {
    // data
    'bm:list': () => bmList(),
    'bm:save': (list) => bmSave(deepClone(list)),
    'bm:add': (input) => bmAdd(input || {}),
    'bm:update': (id, patch) => bmUpdate(id, patch),
    'bm:delete': (id) => bmDelete(id),
    'bm:updateBatch': (updates) => bmUpdateBatch(updates || []),
    'bm:reorder': (orders) => bmReorder(orders || []),
    'bm:deleteBatch': (ids) => bmDeleteBatch(ids || []),
    'bm:recycleBatch': (ids) => bmRecycleBatch(ids || []),
    'bm:restoreBatch': (ids) => bmRestoreBatch(ids || []),
    'bm:emptyTrash': () => bmEmptyTrash(),

    'cat:list': () => catList(),
    'cat:save': (list) => catSave(deepClone(list)),

    'settings:get': () => settingsGet() || {},

    // ---- 工作区环境（演示模式：单一默认环境）----
    'env:list': () => ({
      environments: [{ id: 'env-demo', name: '默认环境', categoryCount: catList().length, bookmarkCount: bmList().length, isDefault: true }],
      currentEnvId: 'env-demo'
    }),
    'env:switch': () => ({ ok: true }),
    'env:create': (payload) => ({
      ok: true,
      switched: false,
      env: {
        id: 'env-demo',
        name: payload?.name || '演示环境',
        color: payload?.color || '#2563eb',
        icon: payload?.icon || '📚',
        description: payload?.description || '',
        isDefault: false,
        bookmarkCount: 0,
        categoryCount: 0
      }
    }),
    'env:update': () => ({ ok: true }),
    'env:rename': () => ({ ok: true }),
    'env:delete': () => ({ ok: true }),
    'env:export': () => ({ exported: true, path: 'environment-backup.json', count: bmList().length }),
    'env:transferBookmarks': (payload) => ({
      ok: true,
      transferred: payload?.bookmarkIds?.length || 0,
      mode: payload?.mode || 'copy',
      targetEnvName: '演示环境'
    }),

    // ---- 凭证保险箱（演示数据，真实环境走 DPAPI）----
    'cred:list': () => ({
      'github.com': [{ id: 'cred-demo-1', username: 'octocat', note: '演示凭证' }]
    }),
    'cred:reveal': () => 'demo-password',

    // ---- 链接净化 / 重定向（纯前端演示）----
    'url:clean': (url) => ({ cleaned: demoCleanUrl(url), original: url }),
    'url:resolve': (url) => {
      const cleaned = demoCleanUrl(url)
      return { original: url, cleaned, finalUrl: cleaned, changed: cleaned !== url, redirected: false, status: 200 }
    },
    // 演示模式无系统剪贴板权限，返回空文本
    'clipboard:read': () => ({ text: '' }),

    // ---- Wayback（演示模式不联网）----
    'wayback:lookup': (url) => ({ available: false, url }),

    // ---- WebDAV（演示模式仅保存配置，不联网）----
    'webdav:get': () => ({
      url: '', username: '', password: '', hasPassword: false,
      remotePath: 'bookmarkpro-sync.json', enabled: false,
      intervalMinutes: 30, lastSyncAt: 0, lastResult: ''
    }),
    'webdav:save': (cfg) => ({
      ...cfg, password: '', hasPassword: !!cfg?.password,
      lastSyncAt: 0, lastResult: '浏览器演示模式：配置已暂存'
    }),
    'webdav:test': () => ({ ok: false, status: 0 }),
    'webdav:sync': () => ({ error: '浏览器演示模式不支持 WebDAV 同步' }),
    'webdav:clear': () => true,

    // ---- 私密保险箱（演示模式仅展示状态，不做真实加密）----
    'vault:status': () => ({ enabled: false, locked: false, categoryIds: [], count: 0, updatedAt: 0 }),
    'vault:setup': () => ({ error: '浏览器演示模式不支持保险箱加密' }),
    'vault:lock': () => ({ error: '浏览器演示模式不支持保险箱加密' }),
    'vault:unlock': () => ({ error: '浏览器演示模式不支持保险箱加密' }),
    'vault:disable': () => ({ error: '浏览器演示模式不支持保险箱加密' }),

    // ---- 富媒体元数据（演示数据）----
    'rich:meta': (url) => {
      if (/^https?:\/\/github\.com\/[^/]+\/[^/]+/i.test(url)) {
        return { kind: 'github', repoMeta: { stars: 52800, forks: 8900, language: 'TypeScript', release: 'v3.5.0' } }
      }
      if (/(youtube\.com\/watch|youtu\.be\/|bilibili\.com\/video)/i.test(url)) {
        return { kind: 'video', videoDuration: '12:34' }
      }
      if (/\.pdf($|\?)/i.test(url)) return { kind: 'pdf' }
      return { kind: 'link' }
    },

    // ---- 离线正文（演示正文，真实环境走 Rust Readability）----
    'article:get': () => null,
    'article:fetch': (bookmarkId, url) => ({
      bookmarkId,
      url,
      title: `离线阅读 · ${url.replace(/^https?:\/\//, '')}`,
      excerpt: '这是浏览器演示模式生成的正文示例。',
      content: [
        '这是浏览器演示模式生成的离线正文示例。真实 Tauri 环境会由 Rust 抓取网页并做可读性提取，正文会写入 SQLite 的 article_contents 表。',
        '阅读器支持羊皮纸与深色两种底色、字号缩放、选中文本高亮，以及一键回到原文。',
        '当本地正文已归档时，打开阅读器不会发起任何网络请求；只有首次抓取或手动重新抓取才会访问目标页面。',
        '在检查器中点击「离线阅读」或直接按 R，即可从右侧滑出这个无干扰阅读界面。'
      ].join('\n\n'),
      wordCount: 138,
      fetchedAt: Date.now()
    }),
    'article:save': () => true,


    // ---- 只读展示类通道：演示模式给出无害默认值，
    //      避免触发全局 errorHandler 的红色错误横幅（Electron 中有真实实现） ----
    'preview:cacheSize': () => ({ bytes: 0, mb: 0 }),
    'settings:save': (s) => settingsSave(deepClone(s)),
    // ---- 其余只读桩：避免演示模式因缺通道弹「不支持」提示 ----
    'backup:list': () => [],
    'snap:list': () => [],
    'proxy:detect': () => ({ found: false, host: '', port: '', type: 'http', source: '' }),
    'dataDir:get': () => ({
      current: '(浏览器演示模式)',
      default: '(浏览器演示模式)',
      path: '(浏览器演示模式)'
    }),
    'dataDir:pick': () => ({ canceled: true, path: '' }),
    'updater:version': () => ({
      version: 'demo',
      isPackaged: false,
      isPortable: false,
      canAutoUpdate: false
    }),
    'updater:check': () => ({ state: 'latest', latestVersion: '', message: '' }),
    'boot:report': () => ({}),

    // ---- 导入/归档演示（仅浏览器演示模式）----
    'io:previewImportHtml': () => demoImportPlan('html'),
    'io:previewImportJson': () => demoImportPlan('json'),
    'io:previewImportCsv': () => demoImportPlan('csv'),
    // 多行 URL 粘贴：按行解析出 http(s) 数量，无效行计入 skippedInvalid
    'io:previewImportText': (payload) => {
      const text = String(payload?.text || '')
      // `#` 开头是 text/uri-list 的注释行，与后端 plan_from_text_urls 保持一致
      const lines = text
        .split(/\r?\n/)
        .map((l) => l.trim())
        .filter((l) => l && !l.startsWith('#'))
      let valid = 0
      for (const line of lines) {
        const match = line.match(/https?:\/\/\S+/i)
        if (match) {
          try {
            const u = new URL(match[0])
            if (u.protocol === 'http:' || u.protocol === 'https:') valid += 1
          } catch { /* 无效行 */ }
        }
      }
      if (valid === 0) return { error: '没有识别到有效的 http(s) 链接' }
      return {
        ...demoImportPlan('text'),
        total: valid,
        newCount: valid,
        exactCount: 0,
        similarCount: 0,
        conflicts: [],
        skippedInvalid: Math.max(0, lines.length - valid)
      }
    },
    'io:previewImportFilePath': (path) => {
      const ext = String(path || '').toLowerCase().split('.').pop()
      if (!['html', 'htm', 'json', 'csv'].includes(ext)) {
        return { error: '仅支持 .html / .htm / .json / .csv 书签文件' }
      }
      return demoImportPlan(ext === 'htm' ? 'html' : ext)
    },
    // 直接传文件内容（拖放）：按 kind 给出对应的演示计划
    'io:previewImportContent': (payload) => {
      const kind = String(payload?.kind || '').toLowerCase()
      if (!['html', 'json', 'csv'].includes(kind)) {
        return { error: '不支持的文件类型，仅支持 HTML / JSON / CSV' }
      }
      if (!String(payload?.content || '').trim()) {
        return { error: '文件内容为空' }
      }
      return demoImportPlan(kind)
    },
    'io:pickArchive': () => ({ canceled: false, path: 'demo-archive.json' }),
    'io:previewImportArchive': () => demoImportPlan('archive'),
    'io:applyImport': (payload) => {
      const policy = payload?.policy || 'skip'
      const envName = String(payload?.envName || '').trim() || '导入书签'
      const env = { id: `demo-env-${Date.now()}`, name: envName }
      if (policy === 'merge') return { imported: 9, merged: 3, skipped: 0, categoriesCreated: 2, env, switched: true }
      if (policy === 'keep') return { imported: 12, merged: 0, skipped: 0, categoriesCreated: 2, env, switched: true }
      return { imported: 9, merged: 0, skipped: 3, categoriesCreated: 2, env, switched: true }
    },
    // ---- 浏览器同步（演示模式：返回可交互的假配置） ----
    'browser:listProfiles': () => ({ ok: true, profiles: demoBrowserProfiles() }),
    'browser:previewImport': (payload) => {
      const profile = demoBrowserProfiles().find((item) => item.id === payload?.profileId)
      const plan = demoImportPlan(profile?.engine || 'chromium')
      plan.suggestedEnvName = `${profile?.browserName || '浏览器'} (${profile?.profileName || 'Default'})`
      return plan
    },
    'browser:previewExport': (payload) => {
      const books = bmList().filter((item) => !item.recycled)
      const ids = Array.isArray(payload?.ids) ? payload.ids : []
      const selected = payload?.scope === 'selection'
        ? books.filter((item) => ids.includes(item.id))
        : books
      return {
        ok: true,
        engine: payload?.profileId?.startsWith('demo-firefox') ? 'firefox' : 'chromium',
        running: false,
        totalSelected: selected.length,
        toAdd: selected.length,
        duplicateSkipped: 0,
        titleUpdated: 0,
        newFolders: 0,
        existingBrowserCount: 0,
        addSamples: selected.slice(0, 20).map((item) => ({ title: item.title, url: item.url, folder: '' })),
        duplicateSamples: []
      }
    },
    'browser:applyExport': (payload) => {
      if (payload?.forceHtml) {
        // 运行中降级：只读去重后生成 HTML，不写浏览器文件
        return {
          ok: true,
          mode: 'html_guided',
          path: 'browser-bookmarks-dedup.html',
          added: bmList().filter((item) => !item.recycled).length,
          skippedDuplicates: 0
        }
      }
      if (String(payload?.profileId || '').startsWith('demo-firefox')) {
        return {
          ok: true,
          mode: 'html_guided',
          path: 'firefox-bookmarks-dedup.html',
          added: bmList().filter((item) => !item.recycled).length,
          skippedDuplicates: 0
        }
      }
      return {
        ok: true,
        mode: 'direct',
        added: bmList().filter((item) => !item.recycled).length,
        skippedDuplicates: 0,
        updated: 0,
        foldersCreated: 0,
        backupName: 'Bookmarks.bmpro.bak.demo'
      }
    },
    'browser:restoreBackup': () => ({ ok: true }),
    'io:exportArchive': (password, options) => {
      if (!password || String(password).length < 6) return { error: '归档密码至少 6 位' }
      // 与后端一致：默认排除回收站，显式 includeRecycled 才带上
      const includeRecycled = options?.includeRecycled === true || options === true
      const books = bmList().filter((b) => includeRecycled || !b.recycled)
      return { exported: true, bookmarks: books.length, path: 'demo-archive.json', count: books.length }
    },
    'legacy:status': () => null,

    // ---- 后台任务模拟（仅浏览器演示模式）----
    'job:create': (payload) => {
      const kind = payload?.kind || 'favicon'
      const ids = Array.isArray(payload?.bookmarkIds) ? payload.bookmarkIds.filter(Boolean) : null
      const total = ids && ids.length > 0 ? ids.length : Math.max(1, bmList().length)
      return demoJobStart(kind, total, payload || {})
    },
    'job:list': () => [...demoJobs.values()].sort((a, b) => b.createdAt - a.createdAt).map((job) => ({ ...job })),
    'job:pause': (id) => demoJobSet(id, 'paused'),
    'job:resume': (id) => demoJobSet(id, 'running'),
    'job:cancel': (id) => demoJobSet(id, 'canceled'),
    'job:logs': () => [],
    'job:clear': () => {
      let removed = 0
      for (const [id, job] of demoJobs) {
        if (['completed', 'canceled', 'failed'].includes(job.status)) {
          demoJobs.delete(id)
          removed += 1
        }
      }
      return { removed }
    },

    // ---- 有效通道演示桩 ----
    // 联网深度诊断：演示模式按主机类型给出可区分的结论，
    // 保证「本地服务 / 需代理 / 失效细分」三条分流在浏览器里也能手工验证。
    'link:diagnose': (url, id, opts = {}) => {
      const list = bmList()
      const item = list.find((bookmark) => bookmark.id === id)
      const attempts = Math.min(3, Math.max(1, Number(opts?.attempts) || 2))
      const previous = item?.checkAttempts || 0
      const history = Array.isArray(item?.diagnosis?.history) ? [...item.diagnosis.history] : []
      const host = (() => {
        try {
          return new URL(String(url || '')).hostname.toLowerCase()
        } catch {
          return ''
        }
      })()
      // 与 Rust 侧同口径的粗判：本地 / 内网、已知需代理海外站点、其余按确认关闭
      const isLocal =
        host === 'localhost' ||
        host.endsWith('.local') ||
        host.endsWith('.lan') ||
        /^127\./.test(host) ||
        /^10\./.test(host) ||
        /^192\.168\./.test(host) ||
        /^172\.(1[6-9]|2\d|3[01])\./.test(host) ||
        (!!host && !host.includes('.'))
      const isProxyGated = /(^|\.)(google|youtube|openai|github|x|twitter|telegram)\./.test(host)
      // 演示模式按 URL 特征确定性地区分四种失效细分，
      // 让「迁移 / 页面移除 / 域名过期停放 / 确认关闭」都能被手工验证到。
      const marker = `${host}${(() => {
        try {
          return new URL(String(url || '')).pathname
        } catch {
          return ''
        }
      })()}`.toLowerCase()
      const wayback = `https://web.archive.org/web/2020/https://${host || 'example.com'}/`
      let result
      if (isLocal) {
        result = {
          status: 'local_offline',
          statusCode: 0,
          responseTime: 0,
          statusMessage: '本地/内网服务未启动（不计入失效）',
          diagnosis: { kind: 'local_offline', via: 'local', message: '本地/内网服务未启动（不计入失效）' }
        }
      } else if (isProxyGated) {
        result = {
          status: 'proxy_required',
          statusCode: 0,
          responseTime: 0,
          statusMessage: '直连受阻，经代理验证可正常访问',
          diagnosis: { kind: 'proxy_confirmed', via: 'proxy', message: '直连受阻，经代理验证可正常访问' }
        }
      } else if (/migrat|moved|relocat|old-?site/.test(marker)) {
        result = {
          status: 'redirect',
          statusCode: 301,
          responseTime: 120,
          statusMessage: '官方已启用新域名，原地址永久跳转',
          finalUrl: `https://${host.replace(/^old\.?/, 'new.')}/`,
          diagnosis: {
            kind: 'migrated',
            via: 'direct',
            message: '官方已启用新域名，原地址永久跳转',
            suggestedUrl: `https://${host.replace(/^old\.?/, 'new.')}/`
          }
        }
      } else if (/gone|removed|deleted|no-?longer/.test(marker)) {
        result = {
          status: 'warn',
          statusCode: 404,
          responseTime: 160,
          statusMessage: '主站存活，但该页面已被移除',
          diagnosis: {
            kind: 'page_gone',
            via: 'direct',
            message: '主站存活，但该页面已被移除',
            suggestedUrl: `https://${host}/`
          }
        }
      } else if (/expired|unregistered/.test(marker)) {
        result = {
          status: 'dead',
          statusCode: 0,
          responseTime: 0,
          statusMessage: '域名已过期或注销，无法解析',
          diagnosis: {
            kind: 'domain_expired',
            via: 'direct',
            message: 'WHOIS 显示域名已过期或注销',
            waybackUrl: wayback
          }
        }
      } else if (/parked|forsale|sale/.test(marker)) {
        result = {
          status: 'dead',
          statusCode: 200,
          responseTime: 210,
          statusMessage: '域名处于停放 / 出售状态，原站点已下线',
          diagnosis: {
            kind: 'domain_parked',
            via: 'direct',
            message: '域名处于停放 / 出售状态，原站点已下线',
            waybackUrl: wayback
          }
        }
      } else {
        result = {
          status: 'dead',
          statusCode: 0,
          responseTime: 0,
          statusMessage: '多次检测与联网核验确认站点已关闭或长期不可达',
          diagnosis: {
            kind: 'closed',
            via: 'direct',
            message: '多次检测与联网核验确认站点已关闭或长期不可达',
            waybackUrl: wayback
          }
        }
      }
      const patch = {
        ...result,
        // 迁移诊断自带新地址时必须保留它，否则会覆盖成旧地址、让「更新到建议地址」无值可用
        finalUrl: result.finalUrl || url,
        diagnosis: {
          ...result.diagnosis,
          rounds: attempts,
          history: [
            ...history,
            { at: Date.now(), status: result.status, code: 0, ms: 0, via: result.diagnosis.via, reason: result.diagnosis.kind }
          ].slice(-5)
        },
        checkAttempts: previous + 1,
        consecutiveFailures:
          result.status === 'dead' ? (item?.consecutiveFailures || 0) + 1 : item?.consecutiveFailures || 0,
        lastEnrichedAt: Date.now()
      }
      if (item) {
        Object.assign(item, patch)
        bmSave(list)
      }
      return { ok: true, id, ...patch }
    },
    'preview:get': () => null,
    'preview:image': () => null,
    'preview:generate': () => ({ error: '浏览器演示模式不支持抓取预览' }),
    // 站点全维巡检：演示模式直接回填一份可信的站点画像，避免弹「未实现」提示
    'site:inspect': (url, id) => {
      const list = bmList()
      const item = list.find((bookmark) => bookmark.id === id)
      const patch = {
        status: 'ok',
        statusCode: 200,
        responseTime: 88,
        statusMessage: 'ok',
        finalUrl: url,
        redirected: false,
        domainChanged: false,
        remoteTitle: item?.title || url,
        serverHeader: 'Demo Server',
        remoteIp: '203.0.113.10',
        geo: { ip: '203.0.113.10', country: '中国', region: '上海', city: '上海', isp: '演示网络', asn: 'AS64500' },
        whois: { registrar: 'Demo Registrar', expirationDate: '2030-01-01', daysRemaining: 1200, status: ['active'] },
        siteInfo: {
          siteName: item?.title || '演示站点',
          siteType: '网站',
          summary: '浏览器演示模式生成的站点画像，真实 Tauri 环境会抓取网页元数据。',
          themeColor: '#2563eb',
          lang: 'zh-CN',
          author: '',
          generator: '',
          keywords: ['演示', '书签'],
          capabilities: ['HTTPS 加密', 'OpenGraph 预览'],
          techStack: ['Vue'],
          cdn: '',
          rssUrl: ''
        },
        lastEnrichedAt: Date.now()
      }
      // 演示模式：巡检只补画像，绝不覆盖已有的确定性诊断结论，
      // 否则「失效 / 需代理 / 本地未启动」会被无条件刷成「正常」。
      const priorKind = String(item?.diagnosis?.kind || '')
      if (item && item.status && item.status !== 'ok' && item.status !== 'unknown' && priorKind) {
        for (const key of [
          'status', 'statusCode', 'statusMessage', 'finalUrl', 'redirected', 'domainChanged',
          'diagnosis', 'checkAttempts', 'consecutiveFailures', 'suggestedUrl'
        ]) {
          if (Object.prototype.hasOwnProperty.call(item, key)) patch[key] = item[key]
        }
      }
      if (item) {
        Object.assign(item, patch)
        bmSave(list)
      }
      return { ok: true, id, ...patch }
    },
    // ---- 站点安全：本地启发式在演示模式返回安全报告，保证零报错 ----
    'security:scan': (url, id) => {
      const report = demoSecurityReport()
      const list = bmList()
      const item = list.find((bookmark) => bookmark.id === id)
      if (item) {
        item.security = report
        bmSave(list)
      }
      return { ok: true, id: id || null, url, security: report }
    },
    'security:syncFeeds': () => demoFeedStatus(Date.now()),
    'security:feedStatus': () => demoFeedStatus(0),
    'security:trust': (id, trusted, scope) => demoSecurityTrust(id, trusted, scope),

    'classify:suggest': () => null,    'classify:suggestBatch': (list) => (list || []).map((item) => ({ id: item?.id, suggested: null })),
    'classify:apply': () => ({ ok: true, total: 0, classified: 0, skipped: 0, unchanged: 0 }),
    'io:exportCategory': () => ({ exported: true, path: 'category-bookmarks.html', count: bmList().length }),
    'io:exportSelection': () => ({ exported: true, path: 'selected-bookmarks.html', count: 0 }),
    'io:exportHtml': () => ({ exported: true, path: 'bookmarks.html' }),
    'io:exportJson': () => ({ exported: true, path: 'bookmark-backup.json' }),
    'io:exportCsv': () => ({ exported: true, path: 'bookmarks.csv', count: bmList().length }),
    'io:exportMarkdown': () => ({ exported: true, path: 'bookmarks.md' }),
    // 统一自定义导出：按格式给出默认文件名与真实条数（演示模式不落盘）
    'io:exportCustom': (payload) => {
      const format = String(payload?.format || 'json').toLowerCase()
      const names = {
        html: 'bookmarks.html',
        json: 'bookmark-backup.json',
        csv: 'bookmarks.csv',
        markdown: 'bookmarks.md',
        md: 'bookmarks.md'
      }
      const file = names[format]
      if (!file) return { error: '不支持的导出格式' }
      const ids = Array.isArray(payload?.ids) ? payload.ids : []
      const includeRecycled = payload?.includeRecycled === true
      const categoryId = typeof payload?.categoryId === 'string' ? payload.categoryId.trim() : ''
      const pool = bmList().filter((b) => includeRecycled || !b.recycled)
      let count = pool.length
      if (ids.length > 0) {
        const wanted = new Set(ids)
        count = pool.filter((b) => wanted.has(b.id)).length
      } else if (categoryId) {
        // 分类范围：演示模式按「该分类 + 子孙分类」统计，与后端口径一致
        const scope = new Set([categoryId])
        const cats = catList()
        let grew = true
        while (grew) {
          grew = false
          for (const cat of cats) {
            if (cat?.parentId && scope.has(cat.parentId) && !scope.has(cat.id)) {
              scope.add(cat.id)
              grew = true
            }
          }
        }
        count = pool.filter((b) => b.categoryId && scope.has(b.categoryId)).length
      }
      return { exported: true, path: file, count }
    },
    'app:openDataDir': () => ({ ok: true }),
    'app:openBackupDir': () => ({ ok: true, path: 'backups' })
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
    on: (channel, cb) => {
      if (typeof cb !== 'function') return () => {}
      let set = listeners.get(channel)
      if (!set) {
        set = new Set()
        listeners.set(channel, set)
      }
      set.add(cb)
      return () => set.delete(cb)
    }
  }

  // 提示一下
  console.info(
    '%c[apiFallback]%c 浏览器演示模式已启动',
    'color:#3563ff;font-weight:bold', 'color:inherit',
    '\n数据存储在 localStorage（key 前缀 bm-fallback-*）。',
    '\n截图/校验/地理位置/插件/更新 等桌面端专属功能未在浏览器预览模式启用。'
  )
})()
