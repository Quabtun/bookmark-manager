<template>
  <ul class="wb-tree" role="tree">
    <li v-for="node in nodes" :key="node.id" role="treeitem" :aria-expanded="hasChildren(node) ? isExpanded(node.id) : undefined">
      <div
        class="wb-tree__row"
        :data-active="selectedId === node.id"
        :data-drop="dropState?.id === node.id ? dropState.position : ''"
        :style="{ paddingLeft: 8 + depth * 12 + 'px' }"
        :draggable="editingId !== node.id"
        @click="$emit('select', node.id)"
        @dragstart.stop="onDragStart($event, node)"
        @dragend="onDragEnd"
        @dragenter.prevent="onDragOver($event, node)"
        @dragover.prevent="onDragOver($event, node)"
        @dragleave="onDragLeave($event, node.id)"
        @drop.prevent.stop="onDrop($event, node)"
        @contextmenu="onContextMenu($event, node)"
      >
        <button
          v-if="hasChildren(node)"
          class="wb-tree__chevron"
          :data-open="isExpanded(node.id)"
          :title="isExpanded(node.id) ? '收起' : '展开'"
          @click.stop="$emit('toggle', node.id)"
        >
          <FluentIcon name="chevronRight" :size="12" />
        </button>
        <span v-else class="wb-tree__chevron-placeholder"></span>

        <label class="wb-tree__color" :style="{ background: node.color || '#64748b' }" title="设置颜色" @click.stop>
          <input
            type="color"
            :value="node.color || '#64748b'"
            @change="$emit('recolor', { id: node.id, color: $event.target.value })"
          />
        </label>

        <input
          v-if="editingId === node.id"
          ref="renameInput"
          class="wb-tree__rename"
          :value="node.name"
          @click.stop
          @keydown.enter.prevent="commitRename(node, $event)"
          @keydown.esc.prevent="$emit('end-rename')"
          @blur="commitRename(node, $event)"
        />
        <span
          v-else
          class="wb-tree__name"
          :title="node.name"
          @dblclick.stop="$emit('start-rename', node.id)"
        >{{ node.name }}</span>

        <span v-if="counts[node.id]" class="wb-tree__count">{{ counts[node.id] }}</span>

        <button class="wb-tree__add" title="新建子文件夹" @click.stop="$emit('add-child', node.id)">
          <FluentIcon name="plus" :size="12" />
        </button>
        <button class="wb-tree__more" title="更多操作" @click.stop="$emit('context', node, $event)">
          <FluentIcon name="more" :size="13" />
        </button>
      </div>

      <Transition name="wb-collapse">
        <div
          v-if="hasChildren(node) && isExpanded(node.id)"
          class="wb-tree__children wb-collapse"
        >
          <FolderTree
            :nodes="node.children"
            :depth="depth + 1"
            :selected-id="selectedId"
            :expanded-ids="expandedIds"
            :counts="counts"
            :editing-id="editingId"
            @select="$emit('select', $event)"
            @toggle="$emit('toggle', $event)"
            @add-child="$emit('add-child', $event)"
            @start-rename="$emit('start-rename', $event)"
            @end-rename="$emit('end-rename')"
            @rename="$emit('rename', $event)"
            @recolor="$emit('recolor', $event)"
            @drag-start="$emit('drag-start', $event)"
            @drag-end="$emit('drag-end')"
            @drop="$emit('drop', $event)"
            @context="onChildContext"
          />
        </div>
      </Transition>
    </li>
  </ul>
</template>

<script setup>
import { nextTick, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useWorkbenchStore } from '../../stores/workbench.js'
import { dragBookmarkIds, isEditableTarget, shouldClearDropOnLeave } from '../../utils/dragDrop.js'

defineOptions({ name: 'FolderTree' })

const props = defineProps({
  nodes: { type: Array, default: () => [] },
  depth: { type: Number, default: 0 },
  selectedId: { type: String, default: '' },
  expandedIds: { type: Object, default: () => new Set() },
  counts: { type: Object, default: () => ({}) },
  editingId: { type: String, default: '' }
})

const emit = defineEmits([
  'select', 'toggle', 'add-child', 'start-rename', 'end-rename', 'rename',
  'recolor', 'drag-start', 'drag-end', 'drop', 'context'
])

const wb = useWorkbenchStore()
const renameInput = ref(null)
const dropState = ref(null)

watch(
  () => props.editingId,
  async (id) => {
    if (!id) return
    await nextTick()
    const input = Array.isArray(renameInput.value) ? renameInput.value[0] : renameInput.value
    input?.focus()
    input?.select?.()
  }
)

const hasChildren = (node) => Array.isArray(node.children) && node.children.length > 0
const isExpanded = (id) => props.expandedIds.has(id)

function commitRename(node, event) {
  const name = String(event.target.value || '').trim()
  if (name && name !== node.name) emit('rename', { id: node.id, name })
  emit('end-rename')
}

function onChildContext(node, event) {
  emit('context', node, event)
}

/** 重命名输入框内右键保留原生复制/粘贴菜单 */
function onContextMenu(event, node) {
  if (isEditableTarget(event.target)) return
  event.preventDefault()
  event.stopPropagation()
  emit('context', node, event)
}

function onDragStart(event, node) {
  wb.startDragCategory(node.id)
  // Chromium/WebView2 必须写入 dataTransfer，拖拽才会真正开始
  try {
    event.dataTransfer?.setData('text/category-id', node.id)
    event.dataTransfer?.setData('text/plain', node.id)
    if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move'
  } catch {
    /* 忽略 */
  }
  emit('drag-start', node.id)
}

function onDragEnd() {
  wb.endDrag()
  dropState.value = null
  emit('drag-end')
}

/** 书签拖拽时永远落为子项，不做前后插入 */
function isBookmarkDrag(event) {
  if (wb.dragPayload?.type === 'bookmark') return true
  const types = Array.from(event.dataTransfer?.types || [])
  return types.includes('text/bookmark-id')
}

function isCategoryDrag(event) {
  if (wb.dragPayload?.type === 'category') return true
  const types = Array.from(event.dataTransfer?.types || [])
  return types.includes('text/category-id')
}

function onDragOver(event, node) {
  if (isBookmarkDrag(event)) {
    if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
    dropState.value = { id: node.id, position: 'inside' }
    return
  }
  if (!isCategoryDrag(event)) return
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
  const rect = event.currentTarget.getBoundingClientRect()
  const offset = event.clientY - rect.top
  const position = offset < rect.height * 0.28 ? 'before' : offset > rect.height * 0.72 ? 'after' : 'inside'
  dropState.value = { id: node.id, position }
}

/** 子元素之间移动时 relatedTarget 仍在当前行内，不能清空落点 */
function onDragLeave(event, id) {
  if (!shouldClearDropOnLeave(event)) return
  if (dropState.value?.id === id) dropState.value = null
}

function onDrop(event, node) {
  const bookmarkIds = isBookmarkDrag(event) ? dragBookmarkIds(event, wb.dragPayload) : []
  const categoryId = isCategoryDrag(event)
    ? wb.dragPayload?.sourceId || event.dataTransfer?.getData('text/category-id') || ''
    : ''
  const position = bookmarkIds.length || !categoryId
    ? 'inside'
    : dropState.value?.id === node.id
      ? dropState.value.position
      : 'inside'
  dropState.value = null
  emit('drop', {
    targetId: node.id,
    position,
    bookmarkIds,
    bookmarkId: bookmarkIds[0] || '',
    categoryId
  })
}
</script>
