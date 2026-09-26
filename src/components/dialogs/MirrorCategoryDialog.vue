<template>
  <div class="w-full max-w-md glass rounded-lg shadow-glass p-5">
    <h3 class="text-lg font-semibold mb-1">📋 镜像分类</h3>
    <p class="text-xs text-[var(--text-tertiary)] mb-4">
      将「{{ sourceName }}」镜像到新分类，可选择是否同时复制书签
    </p>
    <div class="space-y-3">
      <div>
        <label class="block text-xs text-[var(--text-secondary)] mb-1">新分类名称</label>
        <input v-model="name" class="input text-sm w-full" />
      </div>
      <div>
        <label class="block text-xs text-[var(--text-secondary)] mb-1">镜像到目标分类（留空则创建新分类）</label>
        <select v-model="targetId" class="input text-sm w-full">
          <option value="">创建新分类</option>
          <option v-for="c in categories" :key="c.id" :value="c.id">{{ c.icon }} {{ c.name }}</option>
        </select>
      </div>
      <label class="flex items-center gap-2 text-sm text-[var(--text-primary)]">
        <input type="checkbox" v-model="copyBookmarks" class="rounded" />
        <span>同时复制书签到目标分类（源分类书签会被移动）</span>
      </label>
    </div>
    <div class="flex justify-end gap-2 mt-4">
      <button class="btn-ghost" @click="emit('cancel')">取消</button>
      <button class="btn-accent" @click="submit">镜像</button>
    </div>
  </div>
</template>

<script setup>
import { ref } from 'vue'

const props = defineProps({
  /** 源分类 id，原样回传给 onSubmit */
  sourceId: { type: String, default: '' },
  sourceName: { type: String, default: '' },
  /** 可选目标分类列表（已由调用方排除源分类自身） */
  categories: { type: Array, default: () => [] },
  /** 默认新分类名，通常「xxx (镜像)」 */
  defaultName: { type: String, default: '' }
})
const emit = defineEmits(['submit', 'cancel'])

const name = ref(props.defaultName || '')
const targetId = ref('')
const copyBookmarks = ref(false)

function submit() {
  emit('submit', {
    sourceId: props.sourceId,
    name: name.value.trim(),
    targetId: targetId.value,
    copyBookmarks: copyBookmarks.value
  })
}
</script>
