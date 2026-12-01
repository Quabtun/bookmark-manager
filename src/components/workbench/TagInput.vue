<template>
  <div ref="wrapEl" class="wb-tag-input" @click="focusInput">
    <TransitionGroup name="wb-chip">
      <span v-for="tag in tags" :key="tag" class="wb-tag">
        {{ tag }}
        <button class="wb-tag__remove" title="移除标签" @click.stop="remove(tag)">
          <FluentIcon name="close" :size="10" />
        </button>
      </span>
    </TransitionGroup>
    <input
      ref="inputEl"
      v-model="draft"
      class="wb-tag-input__field"
      :placeholder="tags.length ? '添加标签…' : '输入标签后回车'"
      @keydown="onKeydown"
      @focus="onFocus"
      @blur="onBlur"
    />
    <Teleport to="body">
      <Transition name="wb-pop">
        <div
          v-if="focused && suggestions.length"
          ref="suggestEl"
          class="wb-popover wb-tag-input__suggest wb-tag-input__suggest--fixed"
          :style="suggestStyle"
        >
          <button v-for="item in suggestions" :key="item.tag" class="wb-select-tree__item" @mousedown.prevent="pick(item.tag)">
            <span class="truncate">{{ item.tag }}</span>
            <span class="ml-auto text-[12px] text-[var(--text-tertiary)]">{{ item.count }}</span>
          </button>
        </div>
      </Transition>
    </Teleport>
  </div>
</template>

<script setup>
import { computed, nextTick, onUnmounted, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { bindPanelReposition, computeFixedPanelStyle } from '../../utils/fixedPanel.js'

const props = defineProps({
  tags: { type: Array, default: () => [] }
})
const emit = defineEmits(['update:tags'])

const bm = useBookmarksStore()
const inputEl = ref(null)
const wrapEl = ref(null)
const suggestEl = ref(null)
const suggestStyle = ref({})
const draft = ref('')
const focused = ref(false)

const suggestions = computed(() => {
  const q = draft.value.trim().toLowerCase()
  return bm.allTags
    .filter((item) => !props.tags.includes(item.tag))
    .filter((item) => !q || item.tag.toLowerCase().includes(q))
    .slice(0, 6)
})

function focusInput() {
  inputEl.value?.focus()
}

/** 联想面板 Teleport 到 body：固定定位 + 空间不足上翻，避免被弹窗滚动容器裁切 */
function updateSuggestPosition() {
  const rect = wrapEl.value?.getBoundingClientRect?.()
  if (!rect) return
  const height = Math.min(190, suggestions.value.length * 32 + 10)
  suggestStyle.value = computeFixedPanelStyle(rect, height, window.innerHeight)
}

let unbindReposition = null
function syncReposition(active) {
  unbindReposition?.()
  unbindReposition = null
  if (!active) return
  updateSuggestPosition()
  unbindReposition = bindPanelReposition(updateSuggestPosition)
}

let blurTimer = null

function onFocus() {
  focused.value = true
  // 120ms 内重聚焦：必须取消上一次失焦的收起定时器，否则联想框会被立刻收掉
  clearTimeout(blurTimer)
  // 展开前先同步定位，避免首帧从错误位置跳入
  updateSuggestPosition()
  nextTick(updateSuggestPosition)
  syncReposition(true)
}

watch(
  () => suggestions.value.length,
  async (count) => {
    if (count > 0 && focused.value) {
      await nextTick()
      updateSuggestPosition()
    }
  }
)

watch(focused, (active) => {
  if (!active) syncReposition(false)
})

function commit() {
  const value = draft.value.trim().replace(/,$/, '')
  if (!value) return
  if (!props.tags.includes(value)) emit('update:tags', [...props.tags, value])
  draft.value = ''
}

function pick(tag) {
  if (!props.tags.includes(tag)) emit('update:tags', [...props.tags, tag])
  draft.value = ''
}

function remove(tag) {
  emit('update:tags', props.tags.filter((t) => t !== tag))
}

function onKeydown(event) {
  if (event.key === 'Enter' || event.key === ',') {
    event.preventDefault()
    commit()
  } else if (event.key === 'Backspace') {
    onBackspace()
  }
}

function onBackspace() {
  if (draft.value || props.tags.length === 0) return
  emit('update:tags', props.tags.slice(0, -1))
}

function onBlur() {
  blurTimer = setTimeout(() => {
    focused.value = false
    commit()
  }, 120)
}

onUnmounted(() => {
  clearTimeout(blurTimer)
  unbindReposition?.()
})
</script>
