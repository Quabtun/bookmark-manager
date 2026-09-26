<template>
  <ToolbarMenuButton
    label="智能夹"
    icon="📌"
    caption="智能文件夹"
    align="right"
    :items="items"
    @select="onSelect"
  />
</template>

<script setup>
import { computed } from 'vue'
import ToolbarMenuButton from '../pane/ToolbarMenuButton.vue'
import { useSmartFolder } from '../../composables/useSmartFolder.js'

const props = defineProps({
  /** 该菜单所属的窗（保存时按此窗生成条件摘要） */
  side: { type: String, default: 'right' }
})
const emit = defineEmits(['apply', 'remove', 'save'])

const smart = useSmartFolder()

/** 下拉项：应用区 + 保存入口 + 删除区 */
const items = computed(() => {
  const list = smart.folders.value.map((f) => ({
    id: 'apply:' + f.id,
    icon: smart.activeId(props.side) === f.id ? '✔' : '✨',
    label: `${f.name}（${smart.countOf(f.id)}）`
  }))
  if (list.length === 0) {
    list.push({ id: 'none', icon: '（', label: '暂无智能文件夹', disabled: true })
  }
  list.push({ type: 'separator' })
  list.push({ id: 'save', icon: '＋', label: '保存当前窗为智能文件夹' })
  if (smart.folders.value.length > 0) {
    list.push({ type: 'separator' })
    for (const f of smart.folders.value) {
      list.push({ id: 'remove:' + f.id, icon: '✕', label: '删除 ' + f.name, danger: true })
    }
  }
  return list
})

/**
 * 下拉项分发。
 * @param {string} id
 */
function onSelect(id) {
  if (id === 'save') {
    emit('save', props.side)
    return
  }
  if (id.startsWith('apply:')) {
    emit('apply', props.side, id.slice(6))
    return
  }
  if (id.startsWith('remove:')) {
    emit('remove', id.slice(7))
  }
}
</script>
