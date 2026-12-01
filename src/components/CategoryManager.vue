<template>
  <teleport to="body">
    <transition name="wb-modal" appear>
      <div v-if="modelValue" class="fixed inset-0 z-[var(--z-overlay)] flex items-center justify-center p-4 bg-black/40 backdrop-blur-sm" @click.self="close">
        <div class="wb-modal__dialog w-full max-w-lg glass rounded-lg shadow-glass p-5 max-h-[85vh] flex flex-col">
          <div class="flex items-center justify-between mb-4">
            <div>
              <h3 class="text-lg font-semibold">分类与预设标签</h3>
              <p class="text-xs text-slate-400">预设标签会在新建书签时作为快捷选项出现</p>
            </div>
            <button @click="close" class="text-slate-400 hover:text-slate-600 text-xl leading-none">×</button>
          </div>

          <div class="flex-1 overflow-y-auto space-y-2">
            <div v-for="(c, i) in localList" :key="c.id"
                 class="rounded-xl bg-slate-50 dark:bg-slate-700/40 p-3"
                 :style="{ marginLeft: depthOf(c.id) * 14 + 'px' }">
              <!-- 第一行：图标/名称/颜色 -->
              <div class="flex items-center gap-2 mb-1.5">
                <input v-model="c.icon" class="w-8 text-center text-base bg-white dark:bg-slate-700 rounded-lg outline-none py-1" maxlength="2" />
                <input v-model="c.name" class="flex-1 input py-1 text-sm" placeholder="分类名称" />
                <input v-model="c.color" type="color" class="w-7 h-7 rounded cursor-pointer bg-transparent border-0" />
                <button @click="remove(i)" class="text-red-400 hover:text-red-600 text-sm px-1" title="删除">✕</button>
              </div>

              <!-- 第二行：标签编辑 -->
              <div class="flex flex-wrap items-center gap-1 pl-1">
                <span v-for="(t, ti) in (c.tags || [])" :key="ti"
                      class="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[12px] font-medium chip-accent">
                  {{ t }}
                  <button @click="removeTag(i, ti)" class="ml-0.5 hover:text-red-500 leading-none">×</button>
                </span>
                <input v-model="tagInputs[i]"
                       @keydown.enter.prevent="addTag(i)"
                       @keydown.,.prevent="addTag(i)"
                       class="w-16 bg-transparent outline-none text-[12px] py-0.5 text-slate-400"
                       placeholder="+标签" />
              </div>
            </div>
          </div>

          <button @click="addNew" class="btn-ghost mt-3 w-full justify-center">＋ 新增分类</button>

          <div class="flex justify-end gap-2 mt-4 pt-4 border-t border-slate-200/50 dark:border-slate-700/50">
            <button @click="close" class="btn-ghost">取消</button>
            <button @click="saveAll" class="btn-accent" :disabled="!hydrated">保存</button>
          </div>
        </div>
      </div>
    </transition>
  </teleport>
</template>

<script setup>
import { computed, ref, watch } from 'vue'
import { useCategoriesStore } from '../stores/categories.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useWorkbenchStore } from '../stores/workbench.js'
import { useConfirm } from '../composables/useConfirm.js'

const props = defineProps({ modelValue: Boolean })
const emit = defineEmits(['update:modelValue'])
const cats = useCategoriesStore()
const bm = useBookmarksStore()
const confirmAction = useConfirm()

const localList = ref([])
const tagInputs = ref([])
const depthById = computed(() => {
  const map = new Map()
  const byId = new Map(localList.value.map((c) => [c.id, c]))
  for (const c of localList.value) {
    let depth = 0
    let guard = 0
    let parent = c.parentId ? byId.get(c.parentId) : null
    while (parent && guard < 32) {
      depth += 1
      guard += 1
      parent = parent.parentId ? byId.get(parent.parentId) : null
    }
    map.set(c.id, depth)
  }
  return map
})
const depthOf = (id) => depthById.value.get(id) || 0
// 初始数据落定前禁止保存，避免用空列表覆盖已有分类
const hydrated = ref(false)
let hydrateSeq = 0

async function hydrate() {
  const seq = ++hydrateSeq
  if (!cats.loaded) {
    try {
      await cats.load()
    } catch (err) {
      if (seq !== hydrateSeq) return
      window.$toast?.('分类加载失败: ' + (err?.message || err), 'error')
      return
    }
  }
  if (seq !== hydrateSeq) return
  localList.value = JSON.parse(JSON.stringify(cats.sorted.map(c => ({
    ...c,
    tags: c.tags || []
  }))))
  tagInputs.value = localList.value.map(() => '')
  hydrated.value = true
}

watch(() => props.modelValue, (v) => {
  if (!v) {
    hydrated.value = false
    return
  }
  hydrate()
}, { immediate: true })

function close() { emit('update:modelValue', false) }

function addNew() {
  localList.value.push({
    id: 'cat-' + Date.now() + '-' + Math.random().toString(36).slice(2, 5),
    name: '新分类', icon: '📁', color: '#64748b', order: localList.value.length, tags: []
  })
  tagInputs.value.push('')
}

function remove(i) {
  confirmAction('删除此分类？该分类下的书签将变为「未分类」。', () => {
    localList.value.splice(i, 1)
    tagInputs.value.splice(i, 1)
  }, { title: '删除分类', confirmText: '删除' })
}

function addTag(i) {
  const val = (tagInputs.value[i] || '').trim()
  if (!val) return
  if (!localList.value[i].tags) localList.value[i].tags = []
  if (!localList.value[i].tags.includes(val)) {
    localList.value[i].tags.push(val)
  }
  tagInputs.value[i] = ''
}

function removeTag(i, ti) {
  localList.value[i].tags.splice(ti, 1)
}

async function saveAll() {
  if (!hydrated.value) return
  localList.value.forEach((c, i) => { c.order = i })
  try {
    const beforeIds = new Set(cats.categories.map((c) => c.id))
    await cats.save(localList.value)
    // 分类保存成功后同步清理内存书签中指向已删分类的引用，并落库清除手动分类标记
    const remaining = new Set(cats.categories.map((c) => c.id))
    const removed = new Set([...beforeIds].filter((id) => !remaining.has(id)))
    if (removed.size) {
      const affected = bm.bookmarks.filter((b) => removed.has(b.categoryId))
      if (affected.length) {
        // 与右键删文件夹口径一致：categoryId / manualCategoryId / manualSet 一并清空
        const updates = affected.map((b) => ({
          id: b.id,
          data: { categoryId: null, manualCategoryId: null, manualSet: false }
        }))
        const r = await window.api.invoke('bm:updateBatch', updates)
        if (r && r.error) {
          window.$toast?.('清理已删分类的书签失败: ' + r.error, 'error')
        }
        const affectedIds = new Set(affected.map((b) => b.id))
        bm.bookmarks = bm.bookmarks.map((b) =>
          affectedIds.has(b.id)
            ? { ...b, categoryId: null, manualCategoryId: null, manualSet: false }
            : b
        )
      }
      // 当前工作台正停在被删分类时切回全部，避免空白视图
      const wb = useWorkbenchStore()
      if (removed.has(wb.categoryId)) wb.setCollection('all')
    }
    window.$toast('分类与标签已保存', 'success')
    close()
  } catch (err) {
    window.$toast?.('保存失败: ' + (err?.message || err), 'error')
  }
}
</script>
