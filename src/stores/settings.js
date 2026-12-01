import { defineStore } from 'pinia'
import { computed, onScopeDispose, ref, watch } from 'vue'

// 主题预设：单一数据源，含强调色、背景渐变、玻璃色调、色板预览
export const THEME_PRESETS = [
  {
    key: 'light', name: '浅色', icon: '☀️',
    accent: { 50: '#eef2ff', 400: '#818cf8', 500: '#6366f1', 600: '#4f46e5' },
    gradientLight: 'linear-gradient(135deg, #f8fafc 0%, #ffffff 30%, #eef4ff 100%)',
    gradientDark: 'linear-gradient(135deg, #0f172a 0%, #1e293b 30%, #0f172a 100%)',
    swatch: ['#e2e8f0', '#ffffff', '#eef4ff'],
    glassLight: 'rgba(255,255,255,0.72)', glassDark: 'rgba(15,23,42,0.62)'
  },
  {
    key: 'dark', name: '深色', icon: '🌙',
    accent: { 50: '#eef2ff', 400: '#818cf8', 500: '#6366f1', 600: '#4f46e5' },
    gradientLight: 'linear-gradient(135deg, #f8fafc 0%, #ffffff 30%, #eef4ff 100%)',
    gradientDark: 'linear-gradient(135deg, #0f172a 0%, #1e293b 30%, #0f172a 100%)',
    swatch: ['#0f172a', '#1e293b', '#334155'],
    glassLight: 'rgba(255,255,255,0.72)', glassDark: 'rgba(15,23,42,0.62)'
  },
  {
    key: 'soft', name: '柔和', icon: '🌸',
    accent: { 50: '#fffbeb', 400: '#f59e0b', 500: '#d97706', 600: '#b45309' },
    gradientLight: 'linear-gradient(135deg, #fffbeb 0%, #fff7ed 30%, #fef2f2 100%)',
    gradientDark: 'linear-gradient(135deg, #451a03 0%, #7c2d12 30%, #4c0519 100%)',
    swatch: ['#fef3c7', '#ffedd5', '#fce7f3'],
    glassLight: 'rgba(255,251,235,0.72)', glassDark: 'rgba(69,26,3,0.55)'
  },
  {
    key: 'midnight', name: '午夜蓝', icon: '🌌',
    accent: { 50: '#eff6ff', 400: '#3b82f6', 500: '#2563eb', 600: '#1d4ed8' },
    gradientLight: 'linear-gradient(135deg, #f1f5f9 0%, #eff6ff 30%, #e0e7ff 100%)',
    gradientDark: 'linear-gradient(135deg, #020617 0%, #1e1b4b 30%, #1e1b4b 100%)',
    swatch: ['#e0e7ff', '#bfdbfe', '#c7d2fe'],
    glassLight: 'rgba(241,245,249,0.72)', glassDark: 'rgba(2,6,23,0.6)'
  },
  {
    key: 'forest', name: '森林绿', icon: '🌿',
    accent: { 50: '#ecfdf5', 400: '#10b981', 500: '#059669', 600: '#047857' },
    gradientLight: 'linear-gradient(135deg, #ecfdf5 0%, #f0fdf4 30%, #ccfbf1 100%)',
    gradientDark: 'linear-gradient(135deg, #022c22 0%, #064e3b 30%, #022c22 100%)',
    swatch: ['#d1fae5', '#a7f3d0', '#99f6e4'],
    glassLight: 'rgba(236,253,245,0.72)', glassDark: 'rgba(2,44,34,0.6)'
  },
  {
    key: 'lavender', name: '薰衣草', icon: '💜',
    accent: { 50: '#faf5ff', 400: '#8b5cf6', 500: '#7c3aed', 600: '#6d28d9' },
    gradientLight: 'linear-gradient(135deg, #faf5ff 0%, #f5f3ff 30%, #fdf2f8 100%)',
    gradientDark: 'linear-gradient(135deg, #2e1065 0%, #4c1d95 30%, #1e1b4b 100%)',
    swatch: ['#ede9fe', '#e0e7ff', '#fce7f3'],
    glassLight: 'rgba(250,245,255,0.72)', glassDark: 'rgba(46,16,101,0.6)'
  },
  {
    key: 'eyecare', name: '护眼', icon: '🍃',
    accent: { 50: '#eef6e8', 400: '#7fae6e', 500: '#5b8c5a', 600: '#477046' },
    gradientLight: 'linear-gradient(135deg, #f0f4e8 0%, #e8efd9 30%, #f5f0e6 100%)',
    gradientDark: 'linear-gradient(135deg, #1a2417 0%, #2d3a23 30%, #1a2417 100%)',
    swatch: ['#f0f4e8', '#c7edcc', '#5b8c5a'],
    glassLight: 'rgba(240,244,232,0.72)', glassDark: 'rgba(26,36,23,0.6)'
  },
  {
    key: 'ocean', name: '海洋', icon: '🌊',
    accent: { 50: '#ecfeff', 400: '#22d3ee', 500: '#0891b2', 600: '#0e7490' },
    gradientLight: 'linear-gradient(135deg, #ecfeff 0%, #cffafe 30%, #a5f3fc 100%)',
    gradientDark: 'linear-gradient(135deg, #083344 0%, #164e63 30%, #083344 100%)',
    swatch: ['#ecfeff', '#67e8f9', '#0891b2'],
    glassLight: 'rgba(236,254,255,0.72)', glassDark: 'rgba(8,51,68,0.6)'
  },
  {
    key: 'sunset', name: '日落', icon: '🌅',
    accent: { 50: '#fff7ed', 400: '#fb923c', 500: '#ea580c', 600: '#c2410c' },
    gradientLight: 'linear-gradient(135deg, #fff7ed 0%, #ffedd5 30%, #fecaca 100%)',
    gradientDark: 'linear-gradient(135deg, #431407 0%, #7c2d12 30%, #4c0519 100%)',
    swatch: ['#ffedd5', '#fed7aa', '#f97316'],
    glassLight: 'rgba(255,247,237,0.72)', glassDark: 'rgba(67,20,7,0.6)'
  },
  {
    key: 'sakura', name: '樱花', icon: '🌷',
    accent: { 50: '#fdf2f8', 400: '#f472b6', 500: '#ec4899', 600: '#db2777' },
    gradientLight: 'linear-gradient(135deg, #fdf2f8 0%, #fce7f3 30%, #fbcfe8 100%)',
    gradientDark: 'linear-gradient(135deg, #500724 0%, #831843 30%, #500724 100%)',
    swatch: ['#fce7f3', '#fbcfe8', '#ec4899'],
    glassLight: 'rgba(253,242,248,0.72)', glassDark: 'rgba(80,7,36,0.6)'
  },
  {
    key: 'ink', name: '墨韵', icon: '🖋️',
    accent: { 50: '#fefce8', 400: '#facc15', 500: '#ca8a04', 600: '#a16207' },
    gradientLight: 'linear-gradient(135deg, #f5f5f4 0%, #e7e5e4 30%, #d6d3d1 100%)',
    gradientDark: 'linear-gradient(135deg, #1c1917 0%, #292524 30%, #1c1917 100%)',
    swatch: ['#e7e5e4', '#a8a29e', '#1c1917'],
    glassLight: 'rgba(245,245,244,0.72)', glassDark: 'rgba(28,25,23,0.62)'
  },
  {
    key: 'aurora', name: '极光', icon: '🌠',
    accent: { 50: '#f0fdfa', 400: '#2dd4bf', 500: '#14b8a6', 600: '#0d9488' },
    gradientLight: 'linear-gradient(135deg, #f0fdfa 0%, #e0e7ff 30%, #f5f3ff 100%)',
    gradientDark: 'linear-gradient(135deg, #022c22 0%, #1e1b4b 30%, #042f2e 100%)',
    swatch: ['#f0fdfa', '#a7f3d0', '#818cf8'],
    glassLight: 'rgba(240,253,250,0.72)', glassDark: 'rgba(2,44,34,0.6)'
  },
  { key: 'system', name: '跟随系统', icon: '💻',
    accent: { 50: '#eef2ff', 400: '#818cf8', 500: '#6366f1', 600: '#4f46e5' },
    swatch: ['#e0e7ff', '#a5b4fc', '#6366f1'] },
  { key: 'custom', name: '自定义', icon: '🎨',
    accent: { 50: '#eef2ff', 400: '#818cf8', 500: '#6366f1', 600: '#4f46e5' },
    swatch: ['#e0e7ff', '#a5b4fc', '#6366f1'] }
]

// 彩色强调色预设：只覆盖 accent，明暗基底由 colorMode / isDark 独立决定
const COLOR_THEME_KEYS = THEME_PRESETS
  .map(t => t.key)
  .filter(k => !['light', 'dark', 'system', 'custom'].includes(k))

const THEME_CACHE_KEY = 'bm.settings.bootstrap.v1'

function readThemeCache() {
  if (typeof localStorage === 'undefined') return null
  try {
    const raw = localStorage.getItem(THEME_CACHE_KEY)
    const parsed = raw ? JSON.parse(raw) : null
    return parsed && typeof parsed === 'object' ? parsed : null
  } catch {
    return null
  }
}

function writeThemeCache(value) {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.setItem(
      THEME_CACHE_KEY,
      JSON.stringify({
        theme: value?.theme || 'system',
        // 明暗基底与强调色主题解耦：启动前必须一起回放，避免暗色用户闪白
        colorMode: value?.colorMode || 'system',
        customAccentColor: value?.customAccentColor || '',
        // 仅缓存“是否开启锁屏”，不缓存任何口令/哈希
        lockEnabled: value?.lockEnabled === true
      })
    )
  } catch {
    /* 配额不足时放弃缓存 */
  }
}

export const useSettingsStore = defineStore('settings', () => {
  /**
   * 默认设置。抽成工厂是为了 `load()` 能与磁盘上的旧配置做合并——
   * 旧版本写出的 settings 文件可能缺少后加的字段（如 defaultBrowser），
   * 直接整体替换会让模板出现 "Cannot read properties of undefined"。
   */
  function defaultSettings() {
    return {
      theme: 'system',
      // system | light | dark：与 theme（强调色预设）完全解耦
      colorMode: 'system',
      defaultBrowser: { preset: 'system', path: '' },
      previewCacheLimitMB: 200,
      autoEnrichOnAdd: true,
      autoEnrichOnImport: true,
      autoClassifyOnAdd: true,
      autoPreview: true,
      hoverPreview: true,
      autoInspectOnStartup: true,
      autoInspectOnSelect: true,
      geoip: { allowOnlineFallback: true },
      autoValidate: { onStartup: true, intervalDays: 7 },
      whois: { onlineFallback: true },
      updater: { autoCheck: true },
      proxy: { enabled: false, host: '', port: '', type: 'http', username: '', password: '' },
      backup: { enabled: false, intervalMinutes: 60 },
      customAccentColor: '',
      security: {
        enabled: true,
        blockOnOpen: true,
        warnOnCaution: false,
        enableLocalFeeds: true,
        enableSafeBrowsing: false,
        safeBrowsingKey: '',
        hasSafeBrowsingKey: false,
        enableVirusTotal: false,
        virusTotalKey: '',
        hasVirusTotalKey: false,
        trustedDomains: []
      },
      dataDir: '',
      workspaces: [],
      currentWorkspace: '',
      lockEnabled: false,
      lockPassword: ''
    }
  }

  const settings = ref(defaultSettings())
  const loaded = ref(false)
  /** 是否已在本次会话解锁（仅内存，绝不持久化） */
  const lockUnlocked = ref(false)
  /** 启动阶段从主题缓存得知锁屏开启：在 settings 回来前也要先挡住业务视图 */
  const bootLockEnabled = ref(false)

  // ---- 明暗基底：系统偏好响应式 + 与强调色主题解耦 ----
  const mediaQuery =
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-color-scheme: dark)')
      : null
  const systemDark = ref(mediaQuery?.matches === true)
  const onSystemSchemeChange = (event) => {
    systemDark.value = event.matches === true
    applyTheme()
  }
  if (mediaQuery?.addEventListener) {
    mediaQuery.addEventListener('change', onSystemSchemeChange)
    // Pinia store 生命周期跟随应用：容器销毁时移除监听，避免重复注册与悬挂引用
    onScopeDispose(() => {
      mediaQuery.removeEventListener?.('change', onSystemSchemeChange)
    })
  }

  /** 最终是否为暗色基底：light/dark 主题锁定，其余看 colorMode，未设置则跟随系统 */
  const isDark = computed(() => {
    const theme = settings.value.theme || 'system'
    if (theme === 'dark') return true
    if (theme === 'light') return false
    const mode = settings.value.colorMode || 'system'
    if (mode === 'dark') return true
    if (mode === 'light') return false
    return systemDark.value
  })

  const lockActive = computed(
    () =>
      settings.value.lockEnabled === true &&
      !!settings.value.lockPassword &&
      !lockUnlocked.value
  )

  function syncLockFlag() {
    if (typeof window === 'undefined') return
    const enabled = settings.value.lockEnabled === true
    window.__BM_LOCK_ACTIVE__ = enabled
    try {
      if (enabled) {
        // 锁屏开启后禁止任何明文书签进入 localStorage
        localStorage.setItem('bm.bootstrap.block', '1')
        localStorage.removeItem('bm.bootstrap.v1')
        localStorage.removeItem('bm.categories.bootstrap.v1')
      } else {
        localStorage.removeItem('bm.bootstrap.block')
      }
    } catch {
      /* 隐私模式忽略 */
    }
  }

  /**
   * 出站安全配置派生：后端以 security.cloudEnabled 作为云查询总开关，
   * 前端拆成 Safe Browsing / VirusTotal 两个独立开关，落库前在此合并。
   */
  function outgoingSettings(value) {
    const security = value?.security
    if (!security || typeof security !== 'object') return value
    return {
      ...value,
      security: {
        ...security,
        cloudEnabled: security.enableSafeBrowsing === true || security.enableVirusTotal === true
      }
    }
  }

  // 主题与锁屏标记预读：挂载前就应用，避免深色闪屏 / 锁屏前闪现明文
  const cachedTheme = typeof window !== 'undefined' ? readThemeCache() : null
  if (cachedTheme) {
    settings.value = {
      ...settings.value,
      theme: cachedTheme.theme || settings.value.theme,
      colorMode: cachedTheme.colorMode || settings.value.colorMode,
      customAccentColor: cachedTheme.customAccentColor || '',
      lockEnabled: cachedTheme.lockEnabled === true
    }
    bootLockEnabled.value = cachedTheme.lockEnabled === true
    applyTheme()
    syncLockFlag()
  }

  async function load() {
    // 重载前先取消待执行的自动保存，避免把旧设置写回新库
    clearTimeout(saveTimer)
    suppressAutoSave = true
    try {
      const incoming = await window.api.invoke('settings:get')
      // 浅合并顶层字段：缺失的键回落到默认值，新增的键保留
      const defaults = defaultSettings()
      settings.value = { ...defaults, ...(incoming || {}) }
      // security 是后加的分区：`security:trust` 可能只写入 trustedDomains，
      // 必须与默认值深合并，否则开关会被误判为关闭。
      settings.value.security = { ...defaults.security, ...(settings.value.security || {}) }
      loaded.value = true
      bootLockEnabled.value = false
      // 新库设置即新的落盘基准：切库后无参 save 失败必须回滚到这里，而不是旧库
      lastPersisted = JSON.parse(JSON.stringify(settings.value))
      applyTheme()
      syncLockFlag()
      writeThemeCache(settings.value)
    } finally {
      suppressAutoSave = false
      changeVersion += 1
    }
    return settings.value
  }

  let saveTimer = null
  let suppressAutoSave = false
  /** 设置变更版本号：用于判断保存期间是否又有新改动 */
  let changeVersion = 0
  /**
   * 最近一次成功落盘的快照。
   *
   * 无参 `save()`（`v-model` 复选框直接改内存）拿不到「保存前」的值，
   * 只能靠这份快照回滚；否则保存失败后界面上会残留一个永远没落盘的假状态。
   */
  let lastPersisted = JSON.parse(JSON.stringify(settings.value))

  function scheduleAutoSave() {
    clearTimeout(saveTimer)
    saveTimer = setTimeout(async () => {
      const result = await window.api.invoke('settings:save', JSON.parse(JSON.stringify(outgoingSettings(settings.value))))
      if (result && result.error) console.error('[settings] auto-save failed:', result.error)
      else {
        // 自动保存成功同样要刷新快照，否则后续无参保存失败会回滚到更早的旧值
        lastPersisted = JSON.parse(JSON.stringify(settings.value))
        applyTheme()
        syncLockFlag()
        writeThemeCache(settings.value)
      }
    }, 200)
  }

  async function save(patch) {
    // 手动保存：先取消防抖，并抑制本次赋值触发的自动保存，避免双写
    clearTimeout(saveTimer)
    suppressAutoSave = true
    // 备份旧值：保存失败必须回滚，否则明文云 Key / clear*Key 会残留在内存。
    // 无参调用（v-model 直接改内存）时改为回滚到上一次成功落盘的快照。
    const prev = patch ? settings.value : lastPersisted
    if (patch) {
      settings.value = { ...settings.value, ...patch }
    }
    suppressAutoSave = false
    // 乐观即时生效：DOM / 本地缓存先更新，IPC 落盘不阻塞界面切换
    applyTheme()
    writeThemeCache(settings.value)
    const versionAtSave = changeVersion
    try {
      const result = await window.api.invoke('settings:save', JSON.parse(JSON.stringify(outgoingSettings(settings.value))))
      if (result && result.error) {
        console.error('[settings] save failed:', result.error)
        rollback(prev)
        window.$toast?.(`设置保存失败: ${result.error}`, 'error')
        return false
      }
    } catch (err) {
      console.error('[settings] save failed:', err)
      rollback(prev)
      window.$toast?.(`设置保存失败: ${err?.message || err}`, 'error')
      return false
    }
    // 成功落盘：更新快照，供后续无参保存失败时回滚
    lastPersisted = JSON.parse(JSON.stringify(settings.value))
    syncLockFlag()
    // 仅当保存期间又产生新改动时才补一次自动保存
    if (changeVersion !== versionAtSave) scheduleAutoSave()
    return true
  }

  /** 保存失败：恢复上一次的内存值并重算主题，确保失败后不残留未落盘的改动 */
  function rollback(prev) {
    if (!prev) return
    suppressAutoSave = true
    settings.value = JSON.parse(JSON.stringify(prev))
    suppressAutoSave = false
    applyTheme()
    writeThemeCache(settings.value)
  }

  /**
   * 明暗基底分段切换（设置页「跟随系统 / 浅色 / 暗色」）。
   *
   * `isDark` 优先读 theme：顶栏切过暗色后 theme 会被锁定为 light/dark，
   * 此时只写 colorMode 会出现「按钮高亮但界面不动」，必须同步改写 theme。
   * 彩色 / 自定义预设保持 theme 不变，仅切 colorMode。
   * @param {'system'|'light'|'dark'} mode
   */
  async function setColorMode(mode) {
    if (!['system', 'light', 'dark'].includes(mode)) return false
    const patch = { colorMode: mode }
    if (['light', 'dark', 'system'].includes(settings.value.theme || 'system')) {
      patch.theme = mode
    }
    return save(patch)
  }

  /**
   * 明暗切换：只改基底，不覆盖用户的强调色预设。
   * - theme 为 light/dark/system 时同步改写 theme（保持旧配置语义）
   * - 彩色预设 / custom 时保持 theme 不变，仅切 colorMode
   */
  async function toggleDarkMode() {
    const nextDark = !isDark.value
    const nextMode = nextDark ? 'dark' : 'light'
    const theme = settings.value.theme || 'system'
    if (['light', 'dark', 'system'].includes(theme)) {
      await save({ theme: nextMode, colorMode: nextMode })
    } else {
      await save({ colorMode: nextMode })
    }
  }

  // 自动保存：sync 刷新确保抑制标记在赋值当刻生效
  watch(settings, () => {
    changeVersion += 1
    if (!loaded.value || suppressAutoSave) return
    scheduleAutoSave()
  }, { deep: true, flush: 'sync' })

  function applyTheme() {
    if (typeof document === 'undefined') return
    const root = document.documentElement
    const theme = settings.value.theme || 'system'
    const dark = isDark.value

    // 清除所有主题 class
    root.classList.remove('dark')
    THEME_PRESETS.forEach(t => root.classList.remove('theme-' + t.key))

    // 明暗基底与强调色预设彻底解耦：任意预设都能独立切换暗色 / 浅色
    if (dark) root.classList.add('dark')
    if (COLOR_THEME_KEYS.includes(theme)) root.classList.add('theme-' + theme)
    root.dataset.colorMode = dark ? 'dark' : 'light'

    const preset = THEME_PRESETS.find(t => t.key === theme) ||
      THEME_PRESETS.find(t => t.key === (dark ? 'dark' : 'light')) ||
      THEME_PRESETS[0]

    // 强调色
    const customColor = settings.value.customAccentColor
    if (theme === 'custom' && customColor) {
      root.style.setProperty('--accent-500', customColor)
      root.style.setProperty('--accent-400', lightenColor(customColor, 20))
      root.style.setProperty('--accent-600', darkenColor(customColor, 20))
      root.style.setProperty('--accent-50', customColor + (dark ? '29' : '14'))
    } else if (preset.accent) {
      root.style.setProperty('--accent-500', preset.accent[500])
      root.style.setProperty('--accent-400', preset.accent[400])
      root.style.setProperty('--accent-600', preset.accent[600])
      // 暗色下强调色底纹必须是半透明，不能复用浅色的实色 50 阶
      root.style.setProperty('--accent-50', dark ? preset.accent[500] + '29' : preset.accent[50])
    }

    // 背景完全交给设计令牌（--surface-canvas / --mica）控制，
    // 不再把旧主题的彩色渐变注入 body，避免覆盖新的 Obsidian / 象牙白基底。
    document.body.style.background = ''
    document.body.style.backgroundAttachment = ''
  }

  // 颜色工具函数
  function hexToRgb(hex) {
    hex = hex.replace('#', '')
    if (hex.length === 3) hex = hex.split('').map(c => c + c).join('')
    return [parseInt(hex.slice(0, 2), 16), parseInt(hex.slice(2, 4), 16), parseInt(hex.slice(4, 6), 16)]
  }

  function rgbToHex(r, g, b) {
    return '#' + [r, g, b].map(v => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, '0')).join('')
  }

  function lightenColor(hex, percent) {
    const [r, g, b] = hexToRgb(hex)
    const amt = Math.round(2.55 * percent)
    return rgbToHex(r + amt, g + amt, b + amt)
  }

  function darkenColor(hex, percent) {
    const [r, g, b] = hexToRgb(hex)
    const amt = Math.round(2.55 * percent)
    return rgbToHex(r - amt, g - amt, b - amt)
  }

  return {
    settings,
    loaded,
    lockUnlocked,
    bootLockEnabled,
    lockActive,
    isDark,
    systemDark,
    load,
    save,
    applyTheme,
    setColorMode,
    toggleDarkMode
  }
})
