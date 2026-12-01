<template>
  <div class="w-[560px] max-w-[94vw] glass rounded-xl shadow-glass p-5">
    <header class="flex items-center gap-2 mb-3">
      <FluentIcon name="plus" :size="16" />
      <h3 class="text-sm font-semibold">批量粘贴 URL</h3>
      <button class="icon-button ml-auto" title="关闭 (Esc)" :disabled="busy" @click="close">✕</button>
    </header>

    <p class="text-[12px] text-[var(--text-tertiary)] mb-2 leading-relaxed">
      每行一条链接；也可写成「标题 | https://example.com」。空行与 # 开头的行会被忽略，按 Ctrl+Enter 直接预览。
    </p>

    <textarea
      ref="inputEl"
      v-model="text"
      class="wb-batch-input"
      rows="8"
      spellcheck="false"
      placeholder="https://example.com&#10;Vue 官方文档 | https://vuejs.org/"
      :disabled="busy"
      @keydown.ctrl.enter.prevent="next"
    ></textarea>

    <div class="wb-batch-stats">
      <span class="wb-batch-stats__item" :data-tone="validCount ? 'ok' : 'muted'">
        识别到 <b class="tabular-nums">{{ validCount }}</b> 条有效 http(s) 链接
      </span>
      <span v-if="invalidCount" class="wb-batch-stats__item" data-tone="warn">
        / <b class="tabular-nums">{{ invalidCount }}</b> 条无效行将自动跳过
      </span>
    </div>

    <div class="wb-batch-field">
      <span class="wb-batch-field__label">新环境名称</span>
      <input
        v-model="envName"
        class="wb-batch-field__input"
        type="text"
        maxlength="120"
        placeholder="留空自动命名"
        :disabled="busy"
      />
    </div>

    <footer class="flex items-center justify-end gap-2 mt-4">
      <button class="btn-ghost text-xs" :disabled="busy" @click="close">取消</button>
      <button
        class="btn-accent text-xs"
        :disabled="busy || validCount === 0"
        @click="next"
      >
        {{ busy ? '解析中…' : '下一步：预览导入' }}
      </button>
    </footer>
  </div>
</template>

<script setup>
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useOverlay } from '../../composables/useOverlay.js'

const emit = defineEmits(['done', 'cancel'])

const overlay = useOverlay()
const text = ref('')
/** 可选的新环境名称：留空由后端按「批量粘贴链接 · 日期」自动命名 */
const envName = ref('')
const busy = ref(false)
const inputEl = ref(null)

/**
 * 忙态锁定：解析期间 Esc / 点遮罩关掉弹窗，解析结果回来时就没有接收方了。
 * OverlayHost 不注入 overlayId，只能按 name 反查自身。
 */
const overlayId = computed(
  () => overlay.stack.value.find((item) => item.name === 'batchAddUrls')?.id || null
)
watch(
  busy,
  (isBusy) => {
    if (overlayId.value) overlay.setClosable(overlayId.value, !isBusy)
  },
  { immediate: true }
)

/** 与分析逻辑同源：只用 URL 构造器判定，规则与后端 `is_valid_http_url` 对齐 */
function isValidHttpUrl(raw) {
  const value = String(raw || '').trim()
  if (!value) return false
  try {
    const parsed = new URL(value)
    return ['http:', 'https:'].includes(parsed.protocol) && !!parsed.hostname
  } catch {
    return false
  }
}

/** 逐行解析，返回有效条目与无效行数（与 BatchAddUrls 的实时统计共用） */
function analyze(value) {
  let valid = 0
  let invalid = 0
  for (const line of String(value || '').split('\n')) {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith('#')) continue
    const urlPart = trimmed.includes('|')
      ? trimmed.slice(trimmed.indexOf('|') + 1).trim()
      : trimmed.includes('\t')
        ? trimmed.slice(trimmed.indexOf('\t') + 1).trim()
        : trimmed
    if (isValidHttpUrl(urlPart)) valid += 1
    else invalid += 1
  }
  return { valid, invalid }
}

const stats = computed(() => analyze(text.value))
const validCount = computed(() => stats.value.valid)
const invalidCount = computed(() => stats.value.invalid)

function close() {
  if (busy.value) return
  emit('cancel')
}

async function next() {
  if (busy.value || validCount.value === 0) return
  busy.value = true
  try {
    const plan = await window.api.invoke('io:previewImportText', {
      text: text.value
    })
    if (!plan || plan.canceled) return
    if (plan.error) {
      // 保留用户输入，便于修正后重试
      window.$toast?.(plan.error, 'error')
      return
    }
    // 用户自定义名称优先；留空沿用后端建议名（批量粘贴链接 · 日期）
    const customName = String(envName.value || '').trim()
    if (customName) plan.suggestedEnvName = customName
    emit('done', { plan })
  } catch (err) {
    window.$toast?.(`解析失败: ${err?.message || err}`, 'error')
  } finally {
    busy.value = false
  }
}

onMounted(async () => {
  await nextTick()
  inputEl.value?.focus?.()
})
</script>

<style scoped>
.wb-batch-input {
  width: 100%;
  resize: vertical;
  min-height: 132px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--stroke-subtle);
  background: var(--surface-subtle);
  color: var(--text-primary);
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.6;
  outline: none;
  transition: border-color var(--dur-fast) var(--ease-standard);
}

.wb-batch-input:focus {
  border-color: var(--accent-500);
}

.wb-batch-input:disabled {
  opacity: 0.6;
}

.wb-batch-stats {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 8px;
  font-size: 12px;
  color: var(--text-tertiary);
}

.wb-batch-stats__item b {
  font-weight: 600;
}

.wb-batch-stats__item[data-tone="ok"] b {
  color: var(--accent-600);
}

.wb-batch-stats__item[data-tone="warn"] b {
  color: var(--status-warn);
}

.wb-batch-field {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 14px;
}

.wb-batch-field__label {
  flex: 0 0 auto;
  font-size: 12px;
  color: var(--text-tertiary);
}

.wb-batch-field__input {
  flex: 1 1 auto;
  min-width: 0;
  height: 32px;
  padding: 0 10px;
  border-radius: 8px;
  border: 1px solid var(--stroke-subtle);
  background: var(--surface-subtle);
  color: var(--text-primary);
  font-size: 12px;
  outline: none;
  transition: border-color var(--dur-fast) var(--ease-standard);
}

.wb-batch-field__input:focus {
  border-color: var(--accent-500);
}

.wb-batch-field__input:disabled {
  opacity: 0.6;
}

/* 尊重系统减弱动效偏好 */
@media (prefers-reduced-motion: reduce) {
  .wb-batch-input {
    transition: none;
  }
}
</style>
