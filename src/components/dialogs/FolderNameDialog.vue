<template>
  <PromptDialog
    :title="title"
    :label="label"
    :placeholder="placeholder"
    :default-value="defaultValue"
    :confirm-text="confirmText"
    @submit="$emit('submit', $event)"
    @cancel="$emit('cancel')"
  />
</template>

<script setup>
/**
 * 文件夹命名弹窗：只是 PromptDialog 的语义化封装。
 * 新建传「创建」，重命名传「保存」，避免按钮文案错写。
 */
import PromptDialog from './PromptDialog.vue'

defineProps({
  title: { type: String, default: '文件夹名称' },
  label: { type: String, default: '文件夹名称' },
  placeholder: { type: String, default: '输入文件夹名称' },
  defaultValue: { type: String, default: '' },
  confirmText: { type: String, default: '确定' }
})

defineEmits(['submit', 'cancel'])
</script>
