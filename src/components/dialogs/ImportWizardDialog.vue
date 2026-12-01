<template>
  <div class="w-[600px] max-w-[94vw] max-h-[88vh] overflow-y-auto glass rounded-xl shadow-glass p-5">
    <header class="flex items-center gap-2 mb-4">
      <FluentIcon name="download" :size="16" />
      <h3 class="text-sm font-semibold">导入书签</h3>
      <span class="text-[12px] text-[var(--text-tertiary)]">{{ sourceLabel }}</span>
      <button class="icon-button ml-auto" title="取消" :disabled="busy" @click="$emit('cancel')">✕</button>
    </header>

    <div class="grid grid-cols-5 gap-2 mb-3">
      <div v-for="stat in stats" :key="stat.label" class="rounded-lg bg-[var(--surface-subtle)] px-2 py-2 text-center">
        <div class="text-base font-semibold tabular-nums">{{ stat.value }}</div>
        <div class="text-[12px] text-[var(--text-tertiary)]">{{ stat.label }}</div>
      </div>
    </div>

    <!-- 非法协议 / 无效行：必须明确告知用户被跳过了多少条 -->
    <div v-if="skippedInvalid > 0" class="wb-import__notice">
      <FluentIcon name="warning" :size="13" />
      <span>已自动跳过 <b class="tabular-nums">{{ skippedInvalid }}</b> 条无效 / 非网页链接（仅支持 http 与 https）</span>
    </div>

    <!-- 强制新建独立环境：不再提供「导入到旧环境文件夹」 -->
    <section class="wb-import__env">
      <div class="wb-import__env-head">
        <FluentIcon name="sparkle" :size="13" />
        <span class="font-semibold">自动创建新环境</span>
        <span class="wb-import__env-badge">独立环境</span>
      </div>
      <p class="wb-import__env-note">
        本次导入将自动创建一个全新的独立环境并切换过去，不会影响当前环境书签。
      </p>
      <label class="wb-import__env-field">
        <span class="wb-import__env-label">新环境名称</span>
        <input
          v-model="envName"
          class="wb-import__env-input"
          type="text"
          maxlength="120"
          placeholder="导入书签"
          :disabled="busy"
        />
      </label>
      <p v-if="envNameError" class="wb-import__env-error">{{ envNameError }}</p>
      <div class="wb-import__env-colors">
        <span class="wb-import__env-label">主题色</span>
        <button
          v-for="color in COLOR_PRESETS"
          :key="color"
          type="button"
          class="wb-import__color"
          :data-on="envColor === color"
          :style="{ background: color }"
          :title="color"
          :disabled="busy"
          @click="envColor = color"
        ></button>
      </div>
    </section>

    <div class="mb-4">
      <div class="text-[12px] font-semibold text-[var(--text-tertiary)] mb-2">文件内重复处理策略</div>
      <div class="flex flex-col gap-1.5">
        <label class="flex items-start gap-2 text-xs cursor-pointer">
          <input v-model="policy" type="radio" value="skip" class="mt-0.5" />
          <span><b>跳过重复</b>（推荐）—— 同一文件内重复的 URL 只导入第一条</span>
        </label>
        <label class="flex items-start gap-2 text-xs cursor-pointer">
          <input v-model="policy" type="radio" value="merge" class="mt-0.5" />
          <span><b>合并重复</b> —— 重复项不重复入库，仅保留首条记录</span>
        </label>
        <label class="flex items-start gap-2 text-xs cursor-pointer">
          <input v-model="policy" type="radio" value="keep" class="mt-0.5" />
          <span><b>全部保留</b> —— 重复项也分别写入（可能产生重复书签）</span>
        </label>
      </div>
    </div>

    <div v-if="plan.conflicts?.length" class="mb-2">
      <div class="flex items-center gap-2 mb-1.5">
        <span class="text-[12px] font-semibold text-[var(--text-tertiary)]">文件内重复预览</span>
        <span class="text-[12px] text-[var(--text-tertiary)]">
          {{ plan.exactCount }} 条精确重复 · {{ plan.similarCount }} 条相似
        </span>
      </div>
      <div class="max-h-[210px] overflow-y-auto rounded-lg border border-[var(--stroke-subtle)] divide-y divide-[var(--divider)]">
        <div v-for="(conflict, index) in plan.conflicts" :key="index" class="flex items-center gap-2 px-2.5 py-1.5">
          <span class="wb-import__tag shrink-0" :data-tone="conflict.reason === 'exact' ? 'dup' : 'similar'">
            {{ conflict.reason === 'exact' ? '重复' : `相似 ${Math.round(conflict.score * 100)}%` }}
          </span>
          <div class="min-w-0 flex-1">
            <div class="truncate text-xs">{{ conflict.incoming.title }}</div>
            <div class="truncate text-[12px] text-[var(--text-tertiary)]">{{ conflict.incoming.url }}</div>
          </div>
          <div class="min-w-0 flex-1 text-right">
            <div class="truncate text-[12px] text-[var(--text-secondary)]">{{ conflict.existing.title }}</div>
            <div class="truncate text-[12px] text-[var(--text-tertiary)]">{{ conflict.existing.url }}</div>
          </div>
        </div>
      </div>
      <p v-if="plan.conflictsTruncated" class="mt-1 text-[12px] text-[var(--text-tertiary)]">
        仅展示前 80 条重复，导入时会按所选策略处理全部条目。
      </p>
    </div>

    <Transition name="fade">
      <div v-if="result" class="rounded-lg border border-[var(--stroke-subtle)] bg-[var(--surface-subtle)] px-3 py-3 text-xs">
        <div class="mb-1 font-semibold text-[var(--text-primary)]">
          <template v-if="result.env?.name">已创建并切换到新环境「{{ result.env.name }}」</template>
          <template v-else>导入完成</template>
        </div>
        <div class="text-[var(--text-secondary)]">
          新增 {{ result.imported ?? 0 }} 条 · 新建分类 {{ result.categoriesCreated ?? 0 }} 个
          <template v-if="!result.env?.name">
            · 合并 {{ result.merged ?? 0 }} 条 · 跳过 {{ result.skipped ?? 0 }} 条
          </template>
        </div>
      </div>
    </Transition>

    <footer class="flex items-center justify-end gap-2 mt-4">
      <span class="mr-auto text-[12px] text-[var(--text-tertiary)]">
        新分类 {{ plan.categoryCount }} 个 · 共 {{ plan.total }} 条
      </span>
      <template v-if="!result">
        <button class="btn-ghost text-xs" :disabled="busy" @click="$emit('cancel')">取消</button>
        <button class="btn-accent text-xs" :disabled="busy || !!envNameError" @click="apply">
          {{ busy ? '导入中…' : '新建环境并导入' }}
        </button>
      </template>
      <button v-else class="btn-accent text-xs" @click="$emit('done', result)">完成</button>
    </footer>
  </div>
</template>

<script setup>
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useOverlay } from '../../composables/useOverlay.js'

const props = defineProps({
  plan: { type: Object, required: true }
})
const emit = defineEmits(['done', 'cancel'])

/** 与环境管理器一致的主题色盘（取前 6 个作为导入向导快捷色） */
const COLOR_PRESETS = ['#2563eb', '#0ea5e9', '#10b981', '#f59e0b', '#ef4444', '#8b5cf6']

const policy = ref('skip')
const busy = ref(false)
const result = ref(null)
/** 新环境名称：默认预填后端建议名，可编辑；必填且自动裁剪空白 */
const envName = ref(String(props.plan.suggestedEnvName || '导入书签'))
const envColor = ref(COLOR_PRESETS[0])
const envNameError = computed(() =>
  String(envName.value || '').trim() ? '' : '请输入新环境名称'
)
const overlay = useOverlay()
const overlayId = computed(
  () => overlay.stack.value.find((item) => item.name === 'importWizard')?.id || null
)

/** 导入进行中直接锁住自身浮层，遮罩与 Esc 都不再触发关闭（不再靠 DOM class 猜测） */
watch(
  [busy, overlayId],
  ([isBusy, id]) => {
    if (id) overlay.setClosable(id, !isBusy)
  },
  { immediate: true }
)

const SOURCE_LABEL = {
  html: 'Netscape Bookmark HTML',
  json: 'JSON 备份',
  csv: 'CSV / Pocket',
  archive: '加密归档',
  text: '纯文本链接',
  chromium: '本机浏览器',
  firefox: 'Firefox'
}
const sourceLabel = computed(() => SOURCE_LABEL[props.plan.source] || props.plan.source || '')
const skippedInvalid = computed(() => Number(props.plan.skippedInvalid) || 0)
const stats = computed(() => [
  { label: '总计', value: props.plan.total ?? 0 },
  { label: '新增', value: props.plan.newCount ?? 0 },
  { label: '精确重复', value: props.plan.exactCount ?? 0 },
  { label: '相似', value: props.plan.similarCount ?? 0 },
  { label: '新分类', value: props.plan.categoryCount ?? 0 }
])

// 已完成导入后，无论点「完成」、✕、Esc 还是遮罩关闭，都要触发一次收尾事件；
// 外层用一次性标志防止重复刷新 / 重复富化。
onBeforeUnmount(() => {
  if (result.value) emit('done', result.value)
})

async function apply() {
  if (busy.value || envNameError.value) return
  busy.value = true
  try {
    const response = await window.api.invoke('io:applyImport', {
      token: props.plan.token,
      policy: policy.value,
      envName: envName.value.trim(),
      envColor: envColor.value
    })
    if (response?.error) {
      window.$toast?.(response.error, 'error')
      return
    }
    // 先在向导内展示结果，用户点「完成」再关闭浮层
    result.value = response
  } catch (err) {
    window.$toast?.(`导入失败: ${err?.message || err}`, 'error')
  } finally {
    busy.value = false
  }
}
</script>

<style scoped>
.wb-import__env {
  margin-bottom: 16px;
  padding: 12px;
  border-radius: 10px;
  border: 1px solid var(--stroke-subtle);
  background: var(--accent-50);
}

.wb-import__env-head {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-primary);
}

.wb-import__env-badge {
  margin-left: auto;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  color: var(--accent-600);
  background: var(--surface-base);
  border: 1px solid var(--stroke-subtle);
}

.wb-import__env-note {
  margin: 6px 0 10px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-secondary);
}

.wb-import__env-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.wb-import__env-label {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-tertiary);
}

.wb-import__env-input {
  width: 100%;
  height: 32px;
  padding: 0 10px;
  border-radius: 8px;
  border: 1px solid var(--stroke-subtle);
  background: var(--surface-base);
  color: var(--text-primary);
  font-size: 12px;
  outline: none;
  transition: border-color var(--dur-fast) var(--ease-standard);
}

.wb-import__env-input:focus {
  border-color: var(--accent-500);
}

.wb-import__env-input:disabled {
  opacity: 0.6;
}

.wb-import__env-error {
  margin-top: 6px;
  font-size: 12px;
  color: var(--status-warn);
}

.wb-import__env-colors {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 12px;
}

.wb-import__color {
  width: 18px;
  height: 18px;
  border-radius: 999px;
  border: 2px solid transparent;
  box-shadow: 0 0 0 1px var(--stroke-subtle);
  transition: transform var(--dur-fast) var(--ease-standard);
}

.wb-import__color[data-on="true"] {
  border-color: var(--text-primary);
  transform: scale(1.12);
}

.wb-import__color:disabled {
  opacity: 0.5;
}

.wb-import__tag {
  border-radius: 4px;
  padding: 2px 6px;
  font-size: 11px;
  font-weight: 600;
  color: var(--accent-600);
  background: var(--accent-50);
}

.wb-import__tag[data-tone="dup"] {
  color: var(--status-warn);
  background: var(--status-warn-bg);
}

@media (prefers-reduced-motion: reduce) {
  .wb-import__env-input,
  .wb-import__color {
    transition: none;
  }
}
</style>
