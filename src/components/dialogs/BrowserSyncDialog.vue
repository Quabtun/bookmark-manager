<template>
  <div class="wb-sync w-[760px] max-w-[96vw] max-h-[90vh] flex flex-col glass rounded-xl shadow-glass">
    <header class="wb-sync__head">
      <FluentIcon name="globe" :size="16" />
      <h3 class="text-sm font-semibold">浏览器同步</h3>
      <span class="wb-sync__sub">结构化去重 · 自动备份</span>
      <button
        class="btn-ghost text-xs ml-auto"
        :disabled="loading || refreshing"
        @click="loadProfiles(true)"
      >
        <FluentIcon name="refresh" :size="12" />
        {{ refreshing ? '检测中…' : '重新检测' }}
      </button>
      <button class="icon-button" title="关闭 (Esc)" :disabled="busy" @click="close">✕</button>
    </header>

    <div class="wb-sync__tabs" role="tablist">
      <button
        v-for="tab in TABS"
        :key="tab.id"
        type="button"
        class="wb-sync__tab"
        role="tab"
        :aria-selected="activeTab === tab.id ? 'true' : 'false'"
        :data-active="activeTab === tab.id"
        :disabled="busy"
        @click="activeTab = tab.id"
      >
        {{ tab.label }}
      </button>
    </div>

    <div class="wb-sync__body">
      <div v-if="loading" class="wb-sync__skeleton" aria-busy="true">
        <div v-for="index in 3" :key="index" class="wb-sync__skeleton-row"></div>
      </div>

      <div v-else-if="error" class="wb-sync__state">
        <FluentIcon name="warning" :size="18" />
        <p>{{ error }}</p>
        <button class="btn-ghost text-xs" @click="loadProfiles(true)">重试</button>
      </div>

      <div v-else-if="profiles.length === 0" class="wb-sync__state">
        <FluentIcon name="globe" :size="18" />
        <p>未检测到已安装的常用浏览器，可使用通用 HTML 导出</p>
        <button class="btn-ghost text-xs" @click="openGenericExport">打开通用导出</button>
      </div>

      <template v-else>
        <div class="wb-sync__profiles">
          <button
            v-for="item in profiles"
            :key="item.id"
            type="button"
            class="wb-sync__profile"
            :data-active="item.id === selectedProfileId"
            @click="selectProfile(item)"
          >
            <span class="wb-sync__profile-main">
              <span class="wb-sync__profile-name">{{ item.browserName }}</span>
              <span class="wb-sync__profile-sub">{{ item.profileName }}</span>
            </span>
            <span class="wb-sync__engine">
              {{ item.engine === 'chromium' ? 'Chromium 直写' : 'Firefox 去重导出' }}
            </span>
            <span class="wb-sync__count tabular-nums">{{ item.bookmarkCount }} 条</span>
            <span class="wb-sync__run" :data-on="item.running ? 'true' : 'false'">
              {{ item.running ? '运行中' : '已关闭' }}
            </span>
          </button>
        </div>

        <!-- 导出到浏览器 -->
        <div v-if="activeTab === 'export'" class="wb-sync__panel">
          <div class="wb-sync__scope">
            <span class="wb-sync__scope-label">本次导出范围</span>
            <b>{{ scopeLabel }}</b>
            <span class="wb-sync__scope-count tabular-nums">{{ previewTotal }} 条</span>
          </div>

          <template v-if="isChromium">
            <section class="wb-sync__group">
              <div class="wb-sync__label">写入位置</div>
              <div class="wb-sync__row">
                <label v-for="opt in ROOT_OPTIONS" :key="opt.id" class="wb-sync__radio">
                  <input v-model="targetRoot" type="radio" :value="opt.id" :disabled="busy" />
                  <span>{{ opt.label }}</span>
                </label>
              </div>
            </section>

            <section class="wb-sync__group">
              <div class="wb-sync__label">去重写入模式</div>
              <label
                v-for="opt in MODE_OPTIONS"
                :key="opt.id"
                class="wb-sync__mode"
                :data-active="mode === opt.id"
              >
                <input v-model="mode" type="radio" :value="opt.id" :disabled="busy" />
                <span class="wb-sync__mode-text">
                  <b>{{ opt.label }}</b>
                  <em>{{ opt.hint }}</em>
                </span>
              </label>
              <label v-if="mode === 'subfolder_dedup'" class="wb-sync__inline">
                <span class="wb-sync__label">子文件夹名称</span>
                <input
                  v-model="subfolderName"
                  class="wb-sync__input"
                  type="text"
                  maxlength="60"
                  placeholder="BookmarkPro 导出"
                  :disabled="busy"
                />
              </label>
            </section>

            <section class="wb-sync__group">
              <div class="wb-sync__label">标题差异处理</div>
              <div class="wb-sync__row">
                <label class="wb-sync__radio">
                  <input v-model="onTitleDiff" type="radio" value="skip" :disabled="busy" />
                  <span>保留浏览器原标题</span>
                </label>
                <label class="wb-sync__radio">
                  <input v-model="onTitleDiff" type="radio" value="update_title" :disabled="busy" />
                  <span>同步更新为管理器新标题</span>
                </label>
              </div>
            </section>
          </template>

          <p v-else class="wb-sync__note">
            <FluentIcon name="info" :size="13" />
            <span>已与 Firefox 现有书签完成去重比对，点击生成无重复 HTML 文件。</span>
          </p>

          <div v-if="isRunning" class="wb-sync__alert" data-tone="warn">
            <FluentIcon name="warning" :size="13" />
            <span class="flex-1">
              {{ runningWarning }}
            </span>
            <button class="btn-ghost text-xs" :disabled="busy" @click="exportForceHtml">
              改为导出防重复 HTML
            </button>
          </div>

          <div class="wb-sync__stats" aria-live="polite">
            <div class="wb-sync__stat">
              <b class="tabular-nums">{{ previewTotal }}</b>
              <span>待导出</span>
            </div>
            <div class="wb-sync__stat" data-tone="accent">
              <b class="tabular-nums">{{ preview?.toAdd ?? 0 }}</b>
              <span>新增写入</span>
            </div>
            <div class="wb-sync__stat" data-tone="warn">
              <b class="tabular-nums">{{ preview?.duplicateSkipped ?? 0 }}</b>
              <span>自动跳过重复</span>
            </div>
            <div class="wb-sync__stat">
              <b class="tabular-nums">{{ preview?.newFolders ?? 0 }}</b>
              <span>新建目录</span>
            </div>
          </div>
          <p v-if="previewLoading" class="wb-sync__hint">正在比对浏览器现有书签…</p>
          <p v-else-if="previewError" class="wb-sync__error">{{ previewError }}</p>

          <details v-if="preview?.addSamples?.length" class="wb-sync__samples">
            <summary>将被新增的书签（前 {{ preview.addSamples.length }} 条）</summary>
            <div v-for="(sample, index) in preview.addSamples" :key="`add-${index}`" class="wb-sync__sample">
              <span class="truncate">{{ sample.title || sample.url }}</span>
              <span class="truncate text-[var(--text-tertiary)]">{{ sample.folder || '未分类' }}</span>
            </div>
          </details>
          <details v-if="preview?.duplicateSamples?.length" class="wb-sync__samples">
            <summary>将被跳过的重复书签（前 {{ preview.duplicateSamples.length }} 条）</summary>
            <div v-for="(sample, index) in preview.duplicateSamples" :key="`dup-${index}`" class="wb-sync__sample">
              <span class="truncate">{{ sample.title || sample.url }}</span>
              <span class="truncate text-[var(--text-tertiary)]">{{ sample.url }}</span>
            </div>
          </details>

          <div v-if="firefoxResult" class="wb-sync__guide">
            <div class="wb-sync__guide-title">
              {{ selectedProfile?.engine === 'firefox' ? 'Firefox 导入指引（3 步）' : '浏览器导入指引（3 步）' }}
            </div>
            <ol>
              <template v-if="selectedProfile?.engine === 'firefox'">
                <li>在 Firefox 按 <b>Ctrl+Shift+O</b> 打开书签库</li>
                <li>点击「导入和备份」→「从 HTML 文件导入书签」</li>
              </template>
              <template v-else>
                <li>按 <b>Ctrl+Shift+O</b> 打开浏览器书签管理器</li>
                <li>点击右上角 <b>⋮</b> →「导入书签」</li>
              </template>
              <li>选择已生成的文件：<code>{{ firefoxResult.path }}</code></li>
            </ol>
            <p class="wb-sync__hint">
              已写入 {{ firefoxResult.added ?? 0 }} 条，跳过重复 {{ firefoxResult.skippedDuplicates ?? 0 }} 条。
            </p>
          </div>

          <details v-if="isChromium && selectedProfile?.backups?.length" class="wb-sync__backups">
            <summary>浏览器自动备份与还原（{{ selectedProfile.backups.length }}）</summary>
            <div v-for="name in selectedProfile.backups" :key="name" class="wb-sync__backup">
              <span class="truncate tabular-nums">{{ name }}</span>
              <button class="btn-ghost text-xs" :disabled="busy" @click="restoreBackup(name)">还原</button>
            </div>
          </details>

          <footer class="wb-sync__footer">
            <button class="btn-ghost text-xs" :disabled="busy" @click="close">取消</button>
            <button
              v-if="isChromium"
              class="btn-accent text-xs"
              :disabled="!canApply"
              :title="isRunning ? '浏览器运行中，严禁直接写盘' : ''"
              @click="applyExport"
            >
              {{ busy ? '写入中…' : '写入浏览器' }}
            </button>
            <button v-else class="btn-accent text-xs" :disabled="!canApply" @click="applyExport">
              {{ busy ? '生成中…' : '生成无重复 HTML' }}
            </button>
          </footer>
        </div>

        <!-- 从浏览器一键导入 -->
        <div v-else class="wb-sync__panel">
          <p class="wb-sync__note">
            <FluentIcon name="info" :size="13" />
            <span>将自动新建独立环境并切换导入，不影响现有环境书签。</span>
          </p>
          <div v-if="selectedProfile" class="wb-sync__import-card">
            <div class="wb-sync__import-name">
              {{ selectedProfile.browserName }} · {{ selectedProfile.profileName }}
            </div>
            <div class="wb-sync__hint">
              该配置现有 <b class="tabular-nums">{{ selectedProfile.bookmarkCount }}</b> 条书签
            </div>
          </div>
          <footer class="wb-sync__footer">
            <button class="btn-ghost text-xs" :disabled="busy" @click="close">取消</button>
            <button
              class="btn-accent text-xs"
              :disabled="!selectedProfile || busy"
              @click="importFromBrowser"
            >
              {{ busy ? '扫描中…' : '扫描并预览导入' }}
            </button>
          </footer>
        </div>
      </template>
    </div>
  </div>
</template>

<script setup>
/**
 * 常用浏览器同步中心：导入（强制新建环境）与结构化去重导出。
 *
 * 所有真实路径都由后端 profileId 注册表持有，这里只传不透明 ID；
 * 写盘 / 备份 / 还原全部由 Rust 侧完成，本组件只负责预览与二次确认。
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useOverlay } from '../../composables/useOverlay.js'
import { useConfirm } from '../../composables/useConfirm.js'
import { useImportWizard } from '../../composables/useImportWizard.js'
import { useExport } from '../../composables/useExport.js'

const props = defineProps({
  /** 'export'（默认）| 'import' */
  initialTab: { type: String, default: 'export' },
  scope: { type: String, default: 'all' },
  ids: { type: Array, default: () => [] },
  categoryId: { type: String, default: '' },
  categoryName: { type: String, default: '' },
  viewIds: { type: Array, default: () => [] },
  totalCount: { type: Number, default: 0 }
})

const TABS = [
  { id: 'export', label: '导出到浏览器（防重复）' },
  { id: 'import', label: '从浏览器一键导入' }
]
const ROOT_OPTIONS = [
  { id: 'bookmark_bar', label: '书签栏 (bookmark_bar)' },
  { id: 'other', label: '其他书签 (other)' }
]
const MODE_OPTIONS = [
  {
    id: 'merge_dedup',
    label: '智能去重合并（推荐）',
    hint: '按当前文件夹结构合并，浏览器中已存在的网址自动跳过，绝不重复'
  },
  {
    id: 'subfolder_dedup',
    label: '独立子文件夹写入',
    hint: '放入专属子文件夹并跳过浏览器已有重复网址'
  },
  {
    id: 'replace_root',
    label: '替换目标目录',
    hint: '按管理器结构完全覆盖所选根目录（写前自动备份）'
  }
]

const overlay = useOverlay()
const confirmAction = useConfirm()
const importWizard = useImportWizard()
const exporter = useExport()

const activeTab = ref(props.initialTab === 'import' ? 'import' : 'export')
const profiles = ref([])
const loading = ref(false)
const refreshing = ref(false)
const error = ref('')
const selectedProfileId = ref('')
const busy = ref(false)

const targetRoot = ref('bookmark_bar')
const mode = ref('merge_dedup')
const subfolderName = ref('BookmarkPro 导出')
const onTitleDiff = ref('skip')

const preview = ref(null)
const previewLoading = ref(false)
const previewError = ref('')
const firefoxResult = ref(null)

const selectedProfile = computed(
  () => profiles.value.find((item) => item.id === selectedProfileId.value) || null
)
const isChromium = computed(() => selectedProfile.value?.engine === 'chromium')
const isRunning = computed(() => isChromium.value && selectedProfile.value?.running === true)
const runningWarning = computed(() =>
  selectedProfile.value
    ? `检测到 ${selectedProfile.value.browserName} 正在运行，请先完全关闭浏览器后点击【重新检测】`
    : ''
)

const scopeLabel = computed(() => {
  const map = {
    selection: '已选书签',
    category: props.categoryName || '当前文件夹',
    view: '当前视图',
    all: '全部有效书签'
  }
  return map[props.scope] || '全部有效书签'
})
const selectedCount = computed(() => {
  if (props.scope === 'selection') return props.ids.length
  if (props.scope === 'view') return props.viewIds.length
  if (props.scope === 'category') return null
  return props.totalCount
})
const previewTotal = computed(() => {
  const fromPreview = preview.value?.totalSelected
  if (typeof fromPreview === 'number') return fromPreview
  return selectedCount.value ?? 0
})
const canApply = computed(() => {
  if (!selectedProfile.value || busy.value) return false
  if (isRunning.value) return false
  return previewTotal.value > 0
})

const overlayId = computed(
  () => overlay.stack.value.find((item) => item.name === 'browserSync')?.id || null
)
watch(
  [busy, overlayId],
  ([isBusy, id]) => {
    if (id) overlay.setClosable(id, !isBusy)
  },
  { immediate: true }
)

let previewTimer = null
let previewSeq = 0
/** 弹窗卸载后禁止再发孤儿预览 / 调度 IPC */
let unmounted = false

function buildPayload(profileId) {
  return {
    profileId,
    scope: props.scope,
    // scope=view 时前端拿的是 viewIds：必须映射成 ids，否则后端筛选恒为空
    ids: props.scope === 'view' ? [...props.viewIds] : [...props.ids],
    categoryId: props.categoryId,
    targetRoot: targetRoot.value,
    mode: mode.value,
    subfolderName: subfolderName.value.trim() || 'BookmarkPro 导出',
    onTitleDiff: onTitleDiff.value
  }
}

function selectProfile(profile) {
  if (!profile || busy.value) return
  selectedProfileId.value = profile.id
  firefoxResult.value = null
}

function close() {
  if (busy.value) return
  overlay.closeByName('browserSync')
}

/** 保留的通用导出入口：走统一导出弹窗，默认 HTML 且沿用当前范围 */
function openGenericExport() {
  if (busy.value) return
  overlay.closeByName('browserSync')
  exporter.openExportDialog({
    defaultFormat: 'html',
    scope: props.scope,
    selectedIds: [...props.ids],
    categoryId: props.categoryId,
    categoryName: props.categoryName,
    viewIds: [...props.viewIds]
  })
}

async function loadProfiles(isRefresh = false) {
  if (loading.value || refreshing.value) return
  if (isRefresh) refreshing.value = true
  else loading.value = true
  error.value = ''
  try {
    const result = await window.api.invoke('browser:listProfiles')
    if (!result || result.error) {
      profiles.value = []
      error.value = result?.error || '检测本机浏览器失败'
      return
    }
    const list = Array.isArray(result.profiles) ? result.profiles : []
    profiles.value = list
    if (!list.some((item) => item.id === selectedProfileId.value)) {
      selectedProfileId.value = list[0]?.id || ''
    }
  } catch (err) {
    profiles.value = []
    error.value = String(err?.message || err || '检测本机浏览器失败')
  } finally {
    loading.value = false
    refreshing.value = false
    // 弹窗已关闭：不再调度任何预览 IPC
    if (unmounted) return
    schedulePreview(0)
  }
}

function schedulePreview(delay = 260) {
  if (previewTimer) clearTimeout(previewTimer)
  if (activeTab.value !== 'export' || !selectedProfile.value) {
    preview.value = null
    return
  }
  previewTimer = setTimeout(runPreview, delay)
}

async function runPreview() {
  const profile = selectedProfile.value
  if (!profile || activeTab.value !== 'export') return
  const seq = ++previewSeq
  previewLoading.value = true
  previewError.value = ''
  try {
    const result = await window.api.invoke('browser:previewExport', buildPayload(profile.id))
    if (unmounted || seq !== previewSeq) return
    if (!result || result.error) {
      preview.value = null
      previewError.value = result?.error || '预览失败'
      return
    }
    preview.value = result
    // 预览返回的运行态是后端实时 tasklist 结果，优先于列表缓存
    if (typeof result.running === 'boolean') {
      const item = profiles.value.find((entry) => entry.id === profile.id)
      if (item) item.running = result.running
    }
  } catch (err) {
    if (!unmounted && seq === previewSeq) {
      preview.value = null
      previewError.value = String(err?.message || err || '预览失败')
    }
  } finally {
    if (!unmounted && seq === previewSeq) previewLoading.value = false
  }
}

function markRunning(profileId, running) {
  const item = profiles.value.find((entry) => entry.id === profileId)
  if (item) item.running = running
}

async function applyExport() {
  if (!canApply.value) return
  if (mode.value === 'replace_root') {
    confirmAction(
      `将用书签管理器的目录结构完全覆盖浏览器「${selectedProfile.value.browserName}」的目标根目录。\n\n写入前会自动备份现有 Bookmarks，确定继续？`,
      doApply,
      { title: '替换浏览器目标目录', confirmText: '确认覆盖', danger: true }
    )
    return
  }
  await doApply()
}

async function doApply() {
  const profile = selectedProfile.value
  if (!profile || busy.value) return
  busy.value = true
  try {
    const result = await window.api.invoke('browser:applyExport', buildPayload(profile.id))
    if (result?.error) {
      if (result.browserRunning) markRunning(profile.id, true)
      window.$toast?.(result.error, 'error')
      return
    }
    if (result?.canceled) return
    if (result?.mode === 'html_guided') {
      firefoxResult.value = result
      window.$toast?.('已生成无重复 HTML 文件，请按弹窗内 3 步指引导入 Firefox', 'success')
    } else {
      window.$toast?.(
        `已写入 ${result.added ?? 0} 条 · 跳过重复 ${result.skippedDuplicates ?? 0} 条 · 更新标题 ${result.updated ?? 0} 条`,
        'success'
      )
    }
    await loadProfiles(true)
  } catch (err) {
    window.$toast?.(`导出失败: ${err?.message || err}`, 'error')
  } finally {
    busy.value = false
  }
}

/**
 * 运行中降级：只读解析该浏览器现有书签做全库去重，生成真正的无重复 HTML。
 * 通过 forceHtml 让后端跳过「必须关闭浏览器」的直写拦截。
 */
async function exportForceHtml() {
  const profile = selectedProfile.value
  if (!profile || busy.value) return
  busy.value = true
  try {
    const result = await window.api.invoke('browser:applyExport', {
      ...buildPayload(profile.id),
      forceHtml: true
    })
    if (result?.error) {
      if (result.browserRunning) markRunning(profile.id, true)
      window.$toast?.(result.error, 'error')
      return
    }
    if (result?.canceled) return
    if (result?.mode === 'html_guided') {
      firefoxResult.value = result
      window.$toast?.(
        `已生成去重 HTML：新增 ${result.added ?? 0} 条，跳过重复 ${result.skippedDuplicates ?? 0} 条`,
        'success'
      )
    } else {
      window.$toast?.(`已导出 ${result.added ?? 0} 条`, 'success')
    }
  } catch (err) {
    window.$toast?.(`导出失败: ${err?.message || err}`, 'error')
  } finally {
    busy.value = false
  }
}

function restoreBackup(name) {
  const profile = selectedProfile.value
  if (!profile || !name || busy.value) return
  confirmAction(
    `还原备份「${name}」会覆盖当前浏览器 Bookmarks。\n\n请确认浏览器已完全关闭；此操作不可撤销。`,
    async () => {
      busy.value = true
      try {
        const result = await window.api.invoke('browser:restoreBackup', {
          profileId: profile.id,
          backupName: name
        })
        if (result?.error) {
          if (result.browserRunning) markRunning(profile.id, true)
          window.$toast?.(result.error, 'error')
          return
        }
        window.$toast?.('已还原浏览器备份', 'success')
        await loadProfiles(true)
      } catch (err) {
        window.$toast?.(`还原失败: ${err?.message || err}`, 'error')
      } finally {
        busy.value = false
      }
    },
    { title: '还原浏览器备份', confirmText: '还原', danger: true }
  )
}

async function importFromBrowser() {
  const profile = selectedProfile.value
  if (!profile || busy.value) return
  busy.value = true
  try {
    await importWizard.previewBrowserProfile(profile.id)
  } finally {
    busy.value = false
  }
}

watch([selectedProfileId, targetRoot, mode, subfolderName, onTitleDiff], () => {
  firefoxResult.value = null
  schedulePreview()
})
watch(activeTab, (tab) => {
  if (tab === 'export') schedulePreview(0)
  else preview.value = null
})

onMounted(() => {
  loadProfiles()
})

onBeforeUnmount(() => {
  unmounted = true
  if (previewTimer) clearTimeout(previewTimer)
})
</script>

<style scoped>
.wb-sync__head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 16px 20px 12px;
}

.wb-sync__sub {
  font-size: 12px;
  color: var(--text-tertiary);
}

.wb-sync__tabs {
  display: flex;
  gap: 4px;
  padding: 0 20px;
  border-bottom: 1px solid var(--stroke-subtle);
}

.wb-sync__tab {
  position: relative;
  padding: 8px 4px 10px;
  margin-right: 16px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-tertiary);
  background: transparent;
  border: none;
  cursor: pointer;
  transition: color var(--dur-fast) var(--ease-standard);
}

.wb-sync__tab::after {
  content: "";
  position: absolute;
  left: 0;
  right: 0;
  bottom: -1px;
  height: 2px;
  border-radius: 2px;
  background: transparent;
  transition: background var(--dur-fast) var(--ease-standard);
}

.wb-sync__tab:hover {
  color: var(--text-secondary);
}

.wb-sync__tab[data-active="true"] {
  color: var(--text-primary);
}

.wb-sync__tab[data-active="true"]::after {
  background: var(--accent-500);
}

.wb-sync__body {
  padding: 14px 20px 18px;
  overflow-y: auto;
}

.wb-sync__skeleton {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.wb-sync__skeleton-row {
  height: 44px;
  border-radius: 10px;
  background: var(--surface-subtle);
  animation: wb-sync-pulse 1.2s ease-in-out infinite;
}

@keyframes wb-sync-pulse {
  0%,
  100% {
    opacity: 0.55;
  }
  50% {
    opacity: 1;
  }
}

.wb-sync__state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 36px 16px;
  color: var(--text-tertiary);
  text-align: center;
  font-size: 12px;
}

.wb-sync__profiles {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-bottom: 12px;
}

.wb-sync__profile {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 9px 12px;
  border-radius: 10px;
  border: 1px solid var(--stroke-subtle);
  background: var(--surface-subtle);
  color: var(--text-primary);
  text-align: left;
  cursor: pointer;
  transition: border-color var(--dur-fast) var(--ease-standard), background var(--dur-fast) var(--ease-standard);
}

.wb-sync__profile:hover {
  border-color: var(--stroke-strong);
}

.wb-sync__profile[data-active="true"] {
  border-color: var(--accent-500);
  background: var(--accent-50);
}

.wb-sync__profile-main {
  display: flex;
  flex-direction: column;
  min-width: 0;
  flex: 1 1 auto;
}

.wb-sync__profile-name {
  font-size: 12px;
  font-weight: 600;
}

.wb-sync__profile-sub {
  font-size: 11px;
  color: var(--text-tertiary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-sync__engine {
  flex: 0 0 auto;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  color: var(--text-secondary);
  background: var(--surface-base);
  border: 1px solid var(--stroke-subtle);
}

.wb-sync__count {
  flex: 0 0 auto;
  font-size: 12px;
  color: var(--text-secondary);
}

.wb-sync__run {
  flex: 0 0 auto;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  color: var(--status-ok);
  background: var(--status-ok-bg);
}

.wb-sync__run[data-on="true"] {
  color: var(--status-warn);
  background: var(--status-warn-bg);
}

.wb-sync__panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.wb-sync__scope {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
}

.wb-sync__scope-label {
  color: var(--text-tertiary);
}

.wb-sync__scope-count {
  margin-left: auto;
  color: var(--text-secondary);
}

.wb-sync__group {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.wb-sync__label {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-tertiary);
}

.wb-sync__row {
  display: flex;
  align-items: center;
  gap: 18px;
  flex-wrap: wrap;
}

.wb-sync__radio {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
}

.wb-sync__mode {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 10px;
  border: 1px solid var(--stroke-subtle);
  background: var(--surface-subtle);
  cursor: pointer;
  transition: border-color var(--dur-fast) var(--ease-standard), background var(--dur-fast) var(--ease-standard);
}

.wb-sync__mode[data-active="true"] {
  border-color: var(--accent-500);
  background: var(--accent-50);
}

.wb-sync__mode input {
  margin-top: 2px;
}

.wb-sync__mode-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.wb-sync__mode-text b {
  font-size: 12px;
}

.wb-sync__mode-text em {
  font-style: normal;
  font-size: 11px;
  color: var(--text-tertiary);
  line-height: 1.5;
}

.wb-sync__inline {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 4px;
}

.wb-sync__input {
  flex: 1 1 auto;
  min-width: 0;
  height: 30px;
  padding: 0 10px;
  border-radius: 8px;
  border: 1px solid var(--stroke-subtle);
  background: var(--surface-base);
  color: var(--text-primary);
  font-size: 12px;
  outline: none;
}

.wb-sync__input:focus {
  border-color: var(--accent-500);
}

.wb-sync__note {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  padding: 8px 10px;
  border-radius: 8px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-secondary);
  background: var(--surface-subtle);
}

.wb-sync__alert {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 8px;
  font-size: 12px;
  color: var(--status-warn);
  background: var(--status-warn-bg);
}

.wb-sync__stats {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 8px;
}

.wb-sync__stat {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 8px 10px;
  border-radius: 10px;
  background: var(--surface-subtle);
}

.wb-sync__stat b {
  font-size: 16px;
  font-weight: 600;
}

.wb-sync__stat span {
  font-size: 11px;
  color: var(--text-tertiary);
}

.wb-sync__stat[data-tone="accent"] b {
  color: var(--accent-600);
}

.wb-sync__stat[data-tone="warn"] b {
  color: var(--status-warn);
}

.wb-sync__hint {
  font-size: 12px;
  color: var(--text-tertiary);
}

.wb-sync__error {
  font-size: 12px;
  color: var(--status-warn);
}

.wb-sync__samples,
.wb-sync__backups {
  border: 1px solid var(--stroke-subtle);
  border-radius: 10px;
  padding: 8px 10px;
  font-size: 12px;
}

.wb-sync__samples summary,
.wb-sync__backups summary {
  cursor: pointer;
  color: var(--text-secondary);
  font-weight: 600;
}

.wb-sync__sample,
.wb-sync__backup {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 5px 0;
  border-top: 1px solid var(--divider);
}

.wb-sync__sample:first-of-type,
.wb-sync__backup:first-of-type {
  border-top: none;
}

.wb-sync__sample > span:first-child,
.wb-sync__backup > span:first-child {
  flex: 1 1 auto;
  min-width: 0;
}

.wb-sync__backup .btn-ghost {
  flex: 0 0 auto;
}

.wb-sync__guide {
  border: 1px solid var(--stroke-subtle);
  border-left: 3px solid var(--accent-500);
  border-radius: 10px;
  padding: 10px 12px;
  font-size: 12px;
  background: var(--surface-subtle);
}

.wb-sync__guide-title {
  font-weight: 600;
  margin-bottom: 6px;
}

.wb-sync__guide ol {
  margin: 0 0 6px 16px;
  padding: 0;
  list-style: decimal;
  color: var(--text-secondary);
  line-height: 1.8;
}

.wb-sync__guide code {
  font-family: var(--font-mono);
  font-size: 11px;
  word-break: break-all;
  color: var(--accent-600);
}

.wb-sync__import-card {
  border: 1px solid var(--stroke-subtle);
  border-radius: 10px;
  background: var(--surface-subtle);
  padding: 10px 12px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.wb-sync__import-name {
  font-size: 12px;
  font-weight: 600;
}

.wb-sync__footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 6px;
}

@media (prefers-reduced-motion: reduce) {
  .wb-sync__skeleton-row {
    animation: none;
  }
  .wb-sync__tab,
  .wb-sync__tab::after,
  .wb-sync__profile,
  .wb-sync__mode {
    transition: none;
  }
}
</style>
