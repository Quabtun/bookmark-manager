<template>
  <div class="w-[420px] max-w-[92vw] glass rounded-lg shadow-glass p-5">
    <h3 class="text-sm font-semibold mb-3">保存为智能文件夹</h3>
    <input
      ref="nameInputRef"
      v-model="name"
      class="input text-sm mb-3"
      placeholder="输入智能文件夹名称"
      @keydown.enter.prevent="submit"
    />
    <div class="text-xs text-[var(--text-tertiary)] mb-2">
      当前窗（{{ sideText }}）筛选条件摘要：
    </div>
    <div class="text-xs space-y-1 mb-3 win-section p-3">
      <div v-for="row in summary" :key="row.label">
        <span class="text-[var(--text-secondary)]">{{ row.label }}：</span>{{ row.value }}
      </div>
      <div v-if="summary.length === 0">（无筛选条件）</div>
    </div>
    <div class="flex justify-end gap-2">
      <button class="btn-ghost text-xs" @click="emit('cancel')">取消</button>
      <button class="btn-accent text-xs" :disabled="!name.trim()" @click="submit">保存</button>
    </div>
  </div>
</template>

<script setup>
import { computed, nextTick, onMounted, ref } from 'vue'

const props = defineProps({
  /** 触发入口所在窗 */
  side: { type: String, default: 'right' },
  /** 条件摘要行：[{ label, value }]，由 useSmartFolder.summary(side) 生成 */
  summary: { type: Array, default: () => [] }
})
const emit = defineEmits(['submit', 'cancel'])

const name = ref('')
const nameInputRef = ref(null)
const sideText = computed(() => (props.side === 'left' ? '待分类区' : '分类区'))

onMounted(() => {
  nextTick(() => nameInputRef.value?.focus())
})

function submit() {
  const v = name.value.trim()
  if (!v) return
  emit('submit', v)
}
</script>
