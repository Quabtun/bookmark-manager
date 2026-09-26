<template>
  <div ref="anchorRef" class="relative shrink-0">
    <button type="button"
            :class="['inline-flex items-center gap-1.5 whitespace-nowrap px-2.5 py-1 rounded text-[11px] transition',
                     accent ? 'bg-accent text-white hover:opacity-90' : 'btn-ghost']"
            :disabled="disabled"
            :title="title || label"
            @click.stop="toggle">
      <FluentIcon v-if="isIconName(icon)" :name="icon" :size="13" class="shrink-0" />
      <span v-else-if="icon" class="shrink-0 text-[12px]">{{ icon }}</span>
      <span class="truncate">{{ label }}</span>
      <FluentIcon name="chevronDown" :size="9" :stroke-width="2.2" class="opacity-60 shrink-0" />
    </button>

    <teleport to="body">
      <div v-if="open"
           class="fixed z-[500] w-56 max-h-[70vh] overflow-y-auto glass shadow-glass py-1 animate-pop"
           :style="menuStyle">
        <div v-if="caption" class="menu-heading">{{ caption }}</div>
        <template v-for="it in items" :key="it.id || it.label">
          <div v-if="it.type === 'separator'" class="menu-separator"></div>
          <button v-else type="button"
                  class="menu-item"
                  :class="it.danger ? 'menu-item-danger' : ''"
                  :disabled="it.disabled"
                  @click.stop="pick(it)">
            <FluentIcon v-if="isIconName(it.icon)" :name="it.icon" :size="14" class="shrink-0" />
            <span v-else class="w-5 text-center text-sm shrink-0">{{ it.icon || '' }}</span>
            <span class="flex-1 truncate text-left">{{ it.label }}</span>
          </button>
        </template>
        <slot name="extra" :close="close"></slot>
      </div>
    </teleport>
  </div>
</template>

<script setup>
import { onMounted, onUnmounted, ref } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'

/**
 * 判断 icon 字段是 FluentIcon 名称还是 emoji/字符。
 * 约定：纯小写字母串 = 图标名；其余（emoji、≡、▦ 等）按字符渲染。
 * @param {string} [v]
 * @returns {boolean}
 */
function isIconName(v) {
  return typeof v === 'string' && /^[a-z][a-zA-Z]+$/.test(v)
}

const props = defineProps({
  /** 按钮文案 */
  label: { type: String, default: '' },
  /** 按钮前置图标（emoji / 字符） */
  icon: { type: String, default: '' },
  /** 下拉面板顶部小标题 */
  caption: { type: String, default: '' },
  /** tooltip，缺省用 label */
  title: { type: String, default: '' },
  /** 是否用主色实心按钮 */
  accent: { type: Boolean, default: false },
  disabled: { type: Boolean, default: false },
  /** 菜单项：{ id, icon, label, danger?, disabled? } 或 { type:'separator' } */
  items: { type: Array, default: () => [] },
  /** left = 与按钮左对齐；right = 与按钮右对齐 */
  align: { type: String, default: 'left' }
})
const emit = defineEmits(['select'])

const anchorRef = ref(null)
const open = ref(false)
const menuStyle = ref({ left: '0px', top: '0px' })

/** 面板宽度（与 w-56 = 14rem 保持一致） */
const PANEL_WIDTH = 224

/**
 * 依据触发按钮的位置计算下拉面板坐标，并保证不溢出视口。
 * @returns {void}
 */
function computeStyle() {
  const el = anchorRef.value
  if (!el) return
  const rect = el.getBoundingClientRect()
  const margin = 8
  const rawLeft = props.align === 'right' ? rect.right - PANEL_WIDTH : rect.left
  const maxLeft = Math.max(margin, window.innerWidth - PANEL_WIDTH - margin)
  menuStyle.value = {
    left: Math.min(Math.max(margin, rawLeft), maxLeft) + 'px',
    top: (rect.bottom + 4) + 'px'
  }
}

function onOutside(e) {
  if (anchorRef.value && !anchorRef.value.contains(e.target)) close()
}

function close() {
  open.value = false
  document.removeEventListener('click', onOutside)
}

function toggle() {
  open.value = !open.value
  if (open.value) {
    computeStyle()
    setTimeout(() => document.addEventListener('click', onOutside), 0)
  } else {
    document.removeEventListener('click', onOutside)
  }
}

/**
 * 选中某一项：先关闭面板再抛事件，避免面板残留。
 * @param {{id?:string, label?:string}} it
 */
function pick(it) {
  close()
  emit('select', it.id, it)
}

function onWindowKeydown(e) {
  if (e.key === 'Escape' && open.value) {
    e.stopPropagation()
    close()
  }
}

onMounted(() => window.addEventListener('keydown', onWindowKeydown))
onUnmounted(() => {
  document.removeEventListener('click', onOutside)
  window.removeEventListener('keydown', onWindowKeydown)
})

defineExpose({ close })
</script>
