<template>
  <div class="w-[460px] max-w-[92vw] glass rounded-lg shadow-glass p-5">
    <h3 class="text-sm font-semibold mb-4">管理标签</h3>

    <div class="max-h-64 overflow-y-auto space-y-1.5 mb-4">
      <div
        v-for="t in tags"
        :key="t.tag"
        class="flex items-center gap-2 px-3 py-2 rounded-[var(--radius-control)] win-section"
      >
        <span class="flex-1 text-sm truncate">#{{ t.tag }}</span>
        <span class="text-xs text-[var(--text-tertiary)] shrink-0">{{ t.count }} 个书签</span>
        <input
          v-if="renaming === t.tag"
          :ref="setRenameInput"
          v-model="newName"
          class="input w-28 text-xs"
          placeholder="新标签名"
          @keydown.enter.prevent="renameTag(t.tag)"
          @keydown.esc.prevent.stop="renaming = ''"
        />
        <template v-else>
          <button class="text-xs text-[var(--text-secondary)] hover:text-[var(--accent-500)] transition shrink-0" @click="startRename(t.tag)">
            重命名
          </button>
          <button class="text-xs text-[var(--text-secondary)] hover:text-[var(--accent-500)] transition shrink-0" @click="mergeTag(t.tag)">
            合并到…
          </button>
          <button class="text-xs menu-item-danger transition shrink-0 px-2 py-1 rounded-md" @click="deleteTag(t.tag)">删除</button>
        </template>
      </div>
      <div v-if="tags.length === 0" class="text-center py-8 text-xs text-[var(--text-tertiary)]">暂无标签</div>
    </div>

    <div class="flex justify-end">
      <button class="btn-ghost text-xs" @click="emit('cancel')">关闭</button>
    </div>
  </div>
</template>

<script setup>
import { computed, nextTick, ref } from 'vue'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useOverlay } from '../../composables/useOverlay.js'

const emit = defineEmits(['cancel'])
const bm = useBookmarksStore()
const overlay = useOverlay()

const tags = computed(() => bm.allTags)
const renaming = ref('')
const newName = ref('')
const renameInputRef = ref(null)

/** v-for 内的函数 ref：只保留当前渲染的重命名输入框，避免数组导致 focus 失效 */
function setRenameInput(el) {
  if (el) renameInputRef.value = el
}

function startRename(tag) {
  renaming.value = tag
  newName.value = tag
  nextTick(() => {
    const input = Array.isArray(renameInputRef.value)
      ? renameInputRef.value.find(Boolean)
      : renameInputRef.value
    input?.focus?.()
    input?.select?.()
  })
}

async function renameTag(oldTag) {
  const next = newName.value.trim().replace(/^#/, '')
  renaming.value = ''
  if (!next || next === oldTag) return
  let count = 0
  for (const b of bm.bookmarks) {
    if (!(b.tags || []).includes(oldTag)) continue
    await bm.update(b.id, { tags: (b.tags || []).map((t) => (t === oldTag ? next : t)) })
    count += 1
  }
  window.$toast?.(`已将 #${oldTag} 重命名为 #${next}（${count} 个书签）`, 'success')
}

/**
 * 合并标签：改用应用内 PromptDialog 输入弹窗（P1-08，Electron 无原生输入框）。
 * @param {string} tag
 */
function mergeTag(tag) {
  overlay.open('prompt', {
    title: '合并标签',
    label: `将「${tag}」合并到哪个标签？`,
    placeholder: '目标标签名（不带 #）',
    onSubmit: (target) => runMerge(tag, target)
  })
}

async function runMerge(tag, rawTarget) {
  const target = String(rawTarget || '').trim().replace(/^#/, '')
  if (!target || target === tag) return
  let count = 0
  for (const b of bm.bookmarks) {
    if (!(b.tags || []).includes(tag)) continue
    const merged = [...new Set([...(b.tags || []).filter((t) => t !== tag), target])]
    await bm.update(b.id, { tags: merged })
    count += 1
  }
  window.$toast?.(`已将 #${tag} 合并到 #${target}（${count} 个书签）`, 'success')
}

function deleteTag(tag) {
  overlay.open('confirm', {
    title: '删除标签',
    message: `确定从所有书签中移除标签「${tag}」？`,
    confirmText: '移除',
    danger: true,
    onConfirm: async () => {
      let count = 0
      for (const b of bm.bookmarks) {
        if (!(b.tags || []).includes(tag)) continue
        await bm.update(b.id, { tags: (b.tags || []).filter((t) => t !== tag) })
        count += 1
      }
      window.$toast?.(`已移除 #${tag}（${count} 个书签）`, 'success')
    }
  })
}
</script>
