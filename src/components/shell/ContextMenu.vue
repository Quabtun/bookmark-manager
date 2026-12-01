<template>
  <Teleport to="body">
    <Transition name="wb-pop" appear>
      <div
        v-if="open"
        ref="rootEl"
        class="ctx-panel ctx-root"
        role="menu"
        tabindex="-1"
        :style="{ left: pos.x + 'px', top: pos.y + 'px' }"
        @mousedown.stop
        @contextmenu.prevent.stop
      >
      <template v-for="(item, index) in items" :key="item.id || 'i' + index">
        <div v-if="item.type === 'separator'" class="menu-separator"></div>
        <div v-else-if="item.type === 'heading'" class="menu-heading">{{ item.label }}</div>
        <div v-else-if="item.type === 'label'" class="ctx-label">{{ item.label }}</div>
        <div v-else class="ctx-item-wrap" @mouseenter="onHover(index, $event)">
          <button
            type="button"
            class="menu-item ctx-item"
            :class="{ 'menu-item-danger': item.danger, 'is-active': activeIndex === index }"
            :disabled="item.disabled"
            @click="choose(item)"
          >
            <FluentIcon v-if="item.icon" :name="item.icon" :size="14" class="ctx-item__icon" />
            <span class="ctx-item__label">{{ item.label }}</span>
            <span v-if="item.shortcut" class="ctx-item__shortcut">{{ item.shortcut }}</span>
            <FluentIcon v-if="hasChildren(item)" name="chevronRight" :size="12" class="ctx-item__arrow" />
          </button>

          <!-- 一级子菜单（移至文件夹 / 稍后阅读状态） -->
          <Transition name="wb-pop">
            <div
              v-if="hasChildren(item) && subIndex === index"
              class="ctx-panel ctx-subpanel"
              :class="{ 'ctx-subpanel--left': subLeft }"
              :style="{ top: subTop + 'px' }"
              @mouseenter="subIndex = index"
            >
            <div v-if="needsSubFilter(item)" class="ctx-subfilter">
              <FluentIcon name="search" :size="12" />
              <input
                v-model="subQuery"
                class="ctx-subfilter__input"
                placeholder="搜索文件夹（支持拼音）"
                @keydown.stop
                @mousedown.stop
              />
            </div>
            <template v-for="(child, ci) in filteredSubChildren(item)" :key="child.id || 'c' + ci">
              <div v-if="child.type === 'separator'" class="menu-separator"></div>
              <div v-else-if="child.type === 'heading'" class="menu-heading">{{ child.label }}</div>
              <button
                v-else
                type="button"
                class="menu-item ctx-item"
                :class="{ 'menu-item-danger': child.danger }"
                :disabled="child.disabled"
                @click="choose(child)"
              >
                <FluentIcon v-if="child.icon" :name="child.icon" :size="14" class="ctx-item__icon" />
                <span class="ctx-item__label">{{ child.label }}</span>
                <span v-if="child.shortcut" class="ctx-item__shortcut">{{ child.shortcut }}</span>
                <FluentIcon v-if="child.checked" name="check" :size="12" class="ctx-item__arrow" />
              </button>
            </template>
            </div>
          </Transition>
        </div>
      </template>
    </div>
    </Transition>
  </Teleport>
</template>

<script setup>
import { computed, nextTick, onUnmounted, reactive, ref, watch } from 'vue'
import FluentIcon from './FluentIcon.vue'
import { filterSubmenuItems } from '../../utils/folderState.js'

const props = defineProps({
  open: { type: Boolean, default: false },
  x: { type: Number, default: 0 },
  y: { type: Number, default: 0 },
  items: { type: Array, default: () => [] }
})

const emit = defineEmits(['select', 'close'])

const rootEl = ref(null)
const pos = reactive({ x: 0, y: 0 })
const activeIndex = ref(-1)
const subIndex = ref(null)
const subLeft = ref(false)
const subTop = ref(0)
const subQuery = ref('')

const hasChildren = (item) => Array.isArray(item.children) && item.children.length > 0
const needsSubFilter = (item) => hasChildren(item) && item.children.length > 12
const filteredSubChildren = (item) => filterSubmenuItems(item?.children, subQuery.value)

/** 可键盘聚焦的顶层项（跳过分隔线 / 标题 / 禁用项） */
const actionable = computed(() =>
  props.items
    .map((item, index) => ({ item, index }))
    .filter(({ item }) => item && !item.type && !item.disabled)
)

/** 视口边缘回弹：右下溢出时贴边，保证菜单完整可见（先同步落位再测量，杜绝首帧跳闪） */
async function place() {
  pos.x = Math.max(8, props.x)
  pos.y = Math.max(8, props.y)
  await nextTick()
  const el = rootEl.value
  if (!el) return
  const width = el.offsetWidth || 240
  const height = el.offsetHeight || 0
  const maxX = Math.max(8, window.innerWidth - width - 8)
  const maxY = Math.max(8, window.innerHeight - height - 8)
  pos.x = Math.max(8, Math.min(props.x, maxX))
  pos.y = Math.max(8, Math.min(props.y, maxY))
}

function reset() {
  activeIndex.value = -1
  subIndex.value = null
  subLeft.value = false
  subTop.value = 0
  subQuery.value = ''
}

function onHover(index, event) {
  if (subIndex.value !== index) subQuery.value = ''
  activeIndex.value = index
  const item = props.items[index]
  if (!hasChildren(item)) {
    subIndex.value = null
    return
  }
  subIndex.value = index
  const rect = event?.currentTarget?.getBoundingClientRect?.()
  if (!rect) return
  // 右侧放不下子菜单时向左展开；高度遵守 min(60vh, 480px) 上限
  subLeft.value = rect.right + 260 > window.innerWidth - 8
  const height = Math.min(item.children.length * 30 + 12, Math.min(window.innerHeight * 0.6, 480))
  let offset = 0
  if (rect.top + height > window.innerHeight - 8) {
    offset = window.innerHeight - 8 - rect.top - height
  }
  if (rect.top + offset < 8) offset = 8 - rect.top
  subTop.value = offset
}

function choose(item) {
  if (!item || item.disabled) return
  if (hasChildren(item)) {
    if (subIndex.value !== props.items.indexOf(item)) subQuery.value = ''
    subIndex.value = props.items.indexOf(item)
    return
  }
  emit('select', item)
  emit('close')
}

function onDocMouseDown(event) {
  if (!rootEl.value) return
  if (!rootEl.value.contains(event.target)) emit('close')
}

function onWindowScroll(event) {
  if (rootEl.value && event.target instanceof Node && rootEl.value.contains(event.target)) return
  emit('close')
}

function onWindowResize() {
  emit('close')
}

function onKeydown(event) {
  if (!props.open) return
  const target = event.target
  const editing = target?.tagName === 'INPUT' || target?.tagName === 'TEXTAREA' || target?.isContentEditable
  if (editing && event.key !== 'Escape') return
  const list = actionable.value
  if (event.key === 'Escape') {
    event.preventDefault()
    // 阻止穿透到 HomeView.onKeydown：Esc 只关菜单，不清选区、不关检视栏
    event.stopPropagation()
    if (subIndex.value != null) subIndex.value = null
    else emit('close')
    return
  }
  if (event.key === 'Tab') {
    emit('close')
    return
  }
  if (event.key === 'ArrowRight') {
    const item = props.items[activeIndex.value]
    if (item && hasChildren(item)) {
      if (subIndex.value !== activeIndex.value) subQuery.value = ''
      subIndex.value = activeIndex.value
      subLeft.value = pos.x + 260 > window.innerWidth - 8
    }
    event.preventDefault()
    return
  }
  if (event.key === 'ArrowLeft' && subIndex.value != null) {
    event.preventDefault()
    subIndex.value = null
    subQuery.value = ''
    return
  }
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') {
    if (event.key === 'Enter' || event.key === ' ') {
      const item = props.items[activeIndex.value]
      if (!item) return
      event.preventDefault()
      if (hasChildren(item)) subIndex.value = activeIndex.value
      else choose(item)
    }
    return
  }
  event.preventDefault()
  if (list.length === 0) return
  const currentPos = list.findIndex((entry) => entry.index === activeIndex.value)
  let nextPos
  if (event.key === 'ArrowDown') nextPos = currentPos === -1 ? 0 : (currentPos + 1) % list.length
  else nextPos = currentPos === -1 ? list.length - 1 : (currentPos - 1 + list.length) % list.length
  activeIndex.value = list[nextPos].index
  subIndex.value = null
}

watch(
  () => props.open,
  (open) => {
    if (!open) return
    reset()
    place()
  }
)
watch(() => [props.x, props.y, props.items], () => {
  if (props.open) place()
})

// 监听只在菜单打开期间存在，避免常驻文档级监听
let listening = false
function bind() {
  if (listening) return
  listening = true
  document.addEventListener('mousedown', onDocMouseDown, true)
  window.addEventListener('scroll', onWindowScroll, true)
  window.addEventListener('resize', onWindowResize)
  window.addEventListener('keydown', onKeydown, true)
}
function unbind() {
  if (!listening) return
  listening = false
  document.removeEventListener('mousedown', onDocMouseDown, true)
  window.removeEventListener('scroll', onWindowScroll, true)
  window.removeEventListener('resize', onWindowResize)
  window.removeEventListener('keydown', onKeydown, true)
}

watch(
  () => props.open,
  (open) => (open ? bind() : unbind()),
  { immediate: true }
)

onUnmounted(unbind)
</script>

<style scoped>
.ctx-root {
  position: fixed;
  z-index: var(--z-context);
  min-width: 236px;
  max-width: 360px;
}

.ctx-panel {
  padding: 5px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 11px;
  background: var(--acrylic);
  backdrop-filter: var(--acrylic-blur);
  -webkit-backdrop-filter: var(--acrylic-blur);
  box-shadow: var(--shadow-flyout);
}

.ctx-item-wrap {
  position: relative;
}

.ctx-item {
  min-height: 32px;
  height: 32px;
  white-space: nowrap;
}

.ctx-item.is-active {
  background: var(--surface-hover);
}

.ctx-item:disabled {
  opacity: 0.45;
  cursor: default;
}

.ctx-item__icon {
  flex: 0 0 auto;
  opacity: 0.8;
}

.ctx-item__label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ctx-item__shortcut {
  flex: 0 0 auto;
  color: var(--text-tertiary);
  font-size: 11px;
  letter-spacing: 0.02em;
}

.ctx-item__arrow {
  flex: 0 0 auto;
  opacity: 0.7;
}

.ctx-label {
  padding: 5px 10px 3px;
  color: var(--text-tertiary);
  font-size: 11px;
  font-weight: 500;
}

.ctx-subpanel {
  position: absolute;
  top: 0;
  left: calc(100% + 4px);
  width: 248px;
  max-height: min(60vh, 480px);
  overflow-y: auto;
}

.ctx-subfilter {
  position: sticky;
  top: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 2px 2px 5px;
  padding: 0 8px;
  height: 30px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 7px;
  background: var(--surface-base);
  color: var(--text-tertiary);
}

.ctx-subfilter__input {
  flex: 1;
  min-width: 0;
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
}

.ctx-subpanel--left {
  left: auto;
  right: calc(100% + 4px);
}
</style>
