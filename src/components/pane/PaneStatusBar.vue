<template>
  <footer class="shrink-0 px-3 py-1.5 flex items-center gap-2 text-[11px] text-[var(--text-tertiary)] border-t border-[var(--stroke-subtle)] select-none">
    <span>共 {{ total }} 条</span>
    <span>·</span>
    <span>第 {{ page }} / {{ totalPages }} 页</span>
    <div class="flex-1"></div>
    <button type="button"
            class="btn-ghost text-[10px] py-0"
            :disabled="page <= 1"
            @click="go(page - 1)">‹ 上一页</button>
    <button type="button"
            class="btn-ghost text-[10px] py-0"
            :disabled="page >= totalPages"
            @click="go(page + 1)">下一页 ›</button>
  </footer>
</template>

<script setup>
const props = defineProps({
  total: { type: Number, default: 0 },
  page: { type: Number, default: 1 },
  totalPages: { type: Number, default: 1 }
})
const emit = defineEmits(['update:page'])

/**
 * 翻页（越界直接忽略，由外层负责钳制）。
 * @param {number} next
 */
function go(next) {
  if (next < 1 || next > props.totalPages) return
  emit('update:page', next)
}
</script>
