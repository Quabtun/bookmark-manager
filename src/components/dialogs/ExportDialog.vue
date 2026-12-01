<template>
  <div
    ref="rootEl"
    class="wb-export-root w-[620px] max-w-[94vw] glass rounded-xl shadow-glass p-5"
    tabindex="-1"
    @keydown.enter="onEnterKey"
  >
    <header class="flex items-center gap-2 mb-4">
      <FluentIcon name="upload" :size="16" />
      <h3 class="text-sm font-semibold">导出书签</h3>
      <button class="icon-button ml-auto" title="关闭 (Esc)" :disabled="busy" @click="close">✕</button>
    </header>

    <section class="mb-4">
      <div class="wb-export__label">导出范围</div>
      <div class="wb-export__grid">
        <button
          v-for="item in scopeOptions"
          :key="item.id"
          type="button"
          class="wb-export__card"
          :data-active="scope === item.id"
          :disabled="item.disabled"
          :title="item.disabled ? item.disabledHint : item.hint"
          @click="selectScope(item)"
        >
          <span class="wb-export__card-title">{{ item.label }}</span>
          <span class="wb-export__card-count tabular-nums">{{ item.countLabel }}</span>
        </button>
      </div>
    </section>

    <section class="mb-3">
      <div class="wb-export__label">导出格式</div>
      <div class="wb-export__grid wb-export__grid--format">
        <button
          v-for="item in formatOptions"
          :key="item.id"
          type="button"
          class="wb-export__card"
          :data-active="format === item.id"
          @click="format = item.id"
        >
          <span class="wb-export__card-title">{{ item.label }}</span>
          <span class="wb-export__card-count">{{ item.ext }}</span>
        </button>
      </div>
    </section>

    <p v-if="isArchive" class="wb-export__notice">
      <FluentIcon name="info" :size="13" />
      <span>加密归档将导出当前环境的完整书签库（含分类与设置）</span>
    </p>

    <label v-if="scope === 'all'" class="wb-export__check">
      <input v-model="includeRecycled" type="checkbox" />
      <span>包含回收站中的书签</span>
    </label>

    <p class="wb-export__hint">
      <template v-if="isArchive">
        将导出当前环境的完整书签库（<b class="tabular-nums">{{ exportCount }}</b> 条）
      </template>
      <template v-else-if="scope === 'category'">
        「{{ categoryName || '当前文件夹' }}」及其子文件夹共
        <b class="tabular-nums">{{ exportCount }}</b> 条书签（已自动排除回收站）
      </template>
      <template v-else>
        将导出 <b class="tabular-nums">{{ exportCount }}</b> 条书签
        <template v-if="scope !== 'all'">（已自动排除回收站）</template>
      </template>
    </p>

    <button type="button" class="wb-export__browser" :disabled="busy" @click="openBrowserSync">
      <FluentIcon name="globe" :size="13" />
      <span class="flex-1 text-left">直接导出到常用浏览器（按结构去重）…</span>
      <FluentIcon name="chevronRight" :size="12" />
    </button>

    <footer class="flex items-center justify-end gap-2 mt-4">
      <button class="btn-ghost text-xs" :disabled="busy" @click="close">取消</button>
      <button class="btn-accent text-xs" :disabled="busy || exportCount === 0" @click="submit">
        {{ busy ? '导出中…' : '选择保存位置并导出' }}
      </button>
    </footer>
  </div>
</template>

<script setup>
/**
 * 统一导出弹窗：范围（选中 / 当前文件夹 / 当前视图 / 全部）+ 格式（html/json/csv/md/加密归档）。
 * 所有颜色都走 `style.css` 的语义化 tokens，亮暗主题自动跟随。
 */
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useOverlay } from '../../composables/useOverlay.js'

const props = defineProps({
  selectedIds: { type: Array, default: () => [] },
  categoryId: { type: String, default: '' },
  categoryName: { type: String, default: '' },
  /** 该分类及其子孙分类下、不在回收站的书签总数（不受搜索过滤影响） */
  categoryCount: { type: Number, default: 0 },
  viewIds: { type: Array, default: () => [] },
  viewLabel: { type: String, default: '当前视图' },
  totalCount: { type: Number, default: 0 },
  /** 回收站条数：勾选「包含回收站」时用于精确展示导出数量 */
  recycledCount: { type: Number, default: 0 },
  defaultScope: { type: String, default: '' },
  /** 打开时预选的格式（浏览器同步的降级入口会传 html） */
  defaultFormat: { type: String, default: 'json' },
  onDone: { type: Function, default: null },
  onCancel: { type: Function, default: null }
})

const emit = defineEmits(['done', 'cancel'])
const overlay = useOverlay()
const rootEl = ref(null)

const busy = ref(false)
const includeRecycled = ref(false)
/** 导出格式必须先于依赖它的 `isArchive` 声明，否则会踩 TDZ */
const FORMAT_IDS = ['html', 'json', 'csv', 'markdown', 'archive']
const format = ref(FORMAT_IDS.includes(props.defaultFormat) ? props.defaultFormat : 'json')

/** 加密归档导的是整库，选中 / 文件夹 / 视图这些范围对它没有意义 */
const isArchive = computed(() => format.value === 'archive')

const scopeOptions = computed(() => {
  const archive = isArchive.value
  return [
    {
      id: 'selection',
      label: '已选书签',
      countLabel: `已选 ${props.selectedIds.length} 条`,
      disabled: archive || props.selectedIds.length === 0,
      disabledHint: archive ? '加密归档固定导出整库' : '先勾选若干书签',
      hint: '只导出当前勾选的书签'
    },
    {
      id: 'category',
      label: '当前文件夹',
      countLabel: props.categoryId
        ? `${props.categoryName || '当前文件夹'}（含子文件夹）${props.categoryCount} 条`
        : '未进入文件夹',
      disabled: archive || !props.categoryId,
      disabledHint: archive ? '加密归档固定导出整库' : '请先选中一个文件夹',
      hint: '导出该文件夹及其所有子文件夹'
    },
    {
      id: 'view',
      label: props.viewLabel || '当前视图',
      countLabel: `${props.viewIds.length} 条`,
      disabled: archive || props.viewIds.length === 0,
      disabledHint: archive ? '加密归档固定导出整库' : '当前视图为空',
      hint: '导出当前筛选结果'
    },
    {
      id: 'all',
      label: '全部有效书签',
      countLabel: `${props.totalCount} 条`,
      // 全部有效为 0 但回收站里还有内容时仍要可选：那是「包含回收站」唯一的用途
      disabled: props.totalCount === 0 && props.recycledCount === 0,
      disabledHint: '库里还没有书签',
      hint: '默认排除回收站'
    }
  ]
})

const formatOptions = [
  { id: 'html', label: 'Chrome 书签', ext: '.html' },
  { id: 'json', label: 'JSON 备份', ext: '.json' },
  { id: 'csv', label: '表格（Excel）', ext: '.csv' },
  { id: 'markdown', label: 'Markdown', ext: '.md' },
  { id: 'archive', label: '加密归档', ext: '.json 加密' }
]

/** 首个可用的范围作为默认值 */
function firstAvailable() {
  const wanted = props.defaultScope
  const list = scopeOptions.value
  if (wanted && list.some((item) => item.id === wanted && !item.disabled)) return wanted
  return list.find((item) => !item.disabled)?.id || 'all'
}

const scope = ref(firstAvailable())

function selectScope(item) {
  if (item.disabled) return
  scope.value = item.id
}

// 切到加密归档时把范围锁到 all：归档是整库快照（含分类与设置），
// 保留一个不可用的「已选 3 条」只会误导用户；但已处于 all 时不重置任何勾选，
// 否则切一次格式就把用户的「包含回收站」显式选择吞掉了。
watch(isArchive, (archive) => {
  if (!archive) return
  if (scope.value !== 'all') scope.value = 'all'
})

/**
 * 忙态锁定：导出大库时 Esc / 点遮罩关掉弹窗会让请求变成「发了但没人接收」。
 * OverlayHost 不注入 overlayId，只能按 name 反查自身。
 */
const overlayId = computed(
  () => overlay.stack.value.find((item) => item.name === 'exportDialog')?.id || null
)
watch(
  busy,
  (isBusy) => {
    if (overlayId.value) overlay.setClosable(overlayId.value, !isBusy)
  },
  { immediate: true }
)

const exportCount = computed(() => {
  switch (scope.value) {
    case 'selection':
      return props.selectedIds.length
    case 'category':
      // 文件夹范围必须用递归统计：viewIds 受搜索 / 标签筛选影响，会少算
      return props.categoryCount
    case 'view':
      return props.viewIds.length
    default:
      // 勾选「包含回收站」时才把这部分计入预览条数，与后端 filter_active 口径一致
      return props.totalCount + (includeRecycled.value ? props.recycledCount : 0)
  }
})

function close() {
  if (busy.value) return
  emit('cancel')
}

/**
 * 快捷入口：关闭自身并打开浏览器同步中心，透传当前范围与计数。
 * 结构化去重、自动备份与运行态拦截全部由 BrowserSyncDialog 负责。
 */
function openBrowserSync() {
  if (busy.value) return
  overlay.closeByName('exportDialog')
  overlay.open('browserSync', {
    initialTab: 'export',
    scope: scope.value,
    ids:
      scope.value === 'selection'
        ? [...props.selectedIds]
        : scope.value === 'view'
          ? [...props.viewIds]
          : [],
    categoryId: props.categoryId,
    categoryName: props.categoryName,
    viewIds: [...props.viewIds],
    totalCount: props.totalCount
  })
}

/**
 * Enter 提交：输入控件与按钮自行处理（按钮的原生 Enter 会触发 click），
 * 这里只接管弹窗空白区域的回车，避免同一次按键触发两次导出。
 */
function onEnterKey(event) {
  // 空范围时按钮是禁用的，Enter 不能成为绕过禁用保护的后门
  if (event.key !== 'Enter' || busy.value || exportCount.value === 0) return
  const tag = event.target?.tagName
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || tag === 'BUTTON') return
  event.preventDefault()
  submit()
}

onMounted(async () => {
  // 首帧后接管焦点，Enter 才能在这个非输入框弹窗上真正触发导出
  await nextTick()
  rootEl.value?.focus?.()
})

/** 组装 IPC 载荷：范围决定 ids / categoryId，格式决定走哪个通道 */
function buildPayload() {
  const payload = { format: format.value === 'archive' ? 'json' : format.value }
  if (scope.value === 'selection') payload.ids = [...props.selectedIds]
  else if (scope.value === 'category') payload.categoryId = props.categoryId
  else if (scope.value === 'view') payload.ids = [...props.viewIds]
  if (scope.value === 'all') payload.includeRecycled = includeRecycled.value
  return payload
}

async function submit() {
  // 与按钮 disabled 保持同一判据：0 条时不发 IPC，避免后端空转或产出空文件
  if (busy.value || exportCount.value === 0) return
  // 加密归档走既有密码流程：后端负责 PBKDF2 加密与写盘
  if (format.value === 'archive') {
    busy.value = true
    try {
      let password = ''
      const asked = await new Promise((resolve) => {
        overlay.open('prompt', {
          title: '设置归档密码',
          label: '加密归档',
          placeholder: '至少 6 位，请妥善保管',
          type: 'password',
          confirmText: '下一步',
          onSubmit: (value) => resolve(String(value || '')),
          onCancel: () => resolve('')
        })
      })
      password = asked
      if (!password) return
      // 第二个参数携带 includeRecycled：归档默认不含回收站，用户勾选后才带上
      const result = await window.api.invoke('io:exportArchive', password, {
        includeRecycled: includeRecycled.value
      })
      if (!result) return
      if (result.error) {
        window.$toast?.(result.error, 'error')
        return
      }
      if (result.canceled) return
      // 成功提示统一由 useExport 的 onDone 给出（文件名 + 条数），这里只上报结果
      emit('done', result)
    } catch (err) {
      window.$toast?.(`导出失败: ${err?.message || err}`, 'error')
    } finally {
      busy.value = false
    }
    return
  }

  busy.value = true
  try {
    const result = await window.api.invoke('io:exportCustom', buildPayload())
    if (!result) return
    if (result.canceled) return
    if (result.error) {
      window.$toast?.(`导出失败: ${result.error}`, 'error')
      return
    }
    if (result.exported) {
      // 成功提示统一由 useExport 的 onDone 给出（含真实条数与文件名）
      emit('done', result)
    }
  } catch (err) {
    window.$toast?.(`导出失败: ${err?.message || err}`, 'error')
  } finally {
    busy.value = false
  }
}
</script>

<style scoped>
/* 焦点环只在键盘导航时出现：本容器只是为了接管 Enter，不应长留描边 */
.wb-export-root:focus {
  outline: none;
}

.wb-export__label {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-tertiary);
  margin-bottom: 8px;
}

.wb-export__grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}

.wb-export__grid--format {
  grid-template-columns: repeat(3, minmax(0, 1fr));
}

.wb-export__card {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 3px;
  padding: 8px 10px;
  border-radius: 8px;
  border: 1px solid var(--stroke-subtle);
  background: var(--surface-subtle);
  color: var(--text-primary);
  text-align: left;
  cursor: pointer;
  transition: border-color var(--dur-fast) var(--ease-standard),
    background var(--dur-fast) var(--ease-standard),
    transform var(--dur-fast) var(--ease-out-expo);
}

.wb-export__card:hover:not(:disabled) {
  border-color: var(--stroke-strong);
}

.wb-export__card:active:not(:disabled) {
  transform: scale(0.99);
}

.wb-export__card[data-active="true"] {
  border-color: var(--accent-500);
  background: color-mix(in srgb, var(--accent-500) 10%, transparent);
}

.wb-export__card:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.wb-export__card-title {
  font-size: 12px;
  font-weight: 600;
}

.wb-export__card-count {
  font-size: 11px;
  color: var(--text-tertiary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
}

.wb-export__check {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-secondary);
  margin-top: 4px;
  cursor: pointer;
}

/* 归档模式说明条：中性信息色，避免与「包含回收站」选项抢视觉 */
.wb-export__notice {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 6px;
  padding: 7px 10px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 8px;
  background: var(--surface-subtle);
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
}

.wb-export__hint {
  margin-top: 10px;
  font-size: 12px;
  color: var(--text-tertiary);
}

.wb-export__hint b {
  color: var(--text-primary);
  font-weight: 600;
}

.wb-export__browser {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  margin-top: 12px;
  padding: 9px 12px;
  border-radius: 10px;
  border: 1px dashed var(--stroke-strong);
  background: var(--surface-subtle);
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
  transition: border-color var(--dur-fast) var(--ease-standard), color var(--dur-fast) var(--ease-standard);
}

.wb-export__browser:hover:not(:disabled) {
  border-color: var(--accent-500);
  color: var(--accent-600);
}

.wb-export__browser:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

@media (prefers-reduced-motion: reduce) {
  .wb-export__card,
  .wb-export__browser {
    transition: none;
  }
}
</style>
