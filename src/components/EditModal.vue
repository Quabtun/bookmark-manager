<template>
  <teleport to="body">
    <transition name="wb-modal">
      <div v-if="modelValue" class="fixed inset-0 z-[var(--z-overlay)] flex items-center justify-center p-4 bg-black/40 backdrop-blur-sm"
           @click.self="close">
        <div class="wb-modal__dialog w-full max-w-lg glass rounded-lg shadow-glass p-5 max-h-[90vh] overflow-y-auto">
          <div class="flex items-center justify-between mb-4">
            <h3 class="text-lg font-semibold">新建书签</h3>
            <button @click="close" class="text-slate-400 hover:text-slate-600 text-xl leading-none">×</button>
          </div>

          <div class="space-y-3">
            <!-- URL -->
            <div class="relative">
              <label class="text-xs text-slate-500 flex items-center gap-2">
                <span>URL *</span>
                <span v-if="fetching" class="text-accent animate-pulse text-[12px]">⏳ 抓取中…</span>
                <span v-if="fetchOk" class="text-green-500 text-[12px]">✅ 已获取</span>
              </label>
              <input v-model="form.url" @blur="onUrlBlur" @keydown.enter.prevent="onUrlBlur" @input="scheduleSuggest"
                     class="input mt-1 font-mono text-sm" placeholder="https://example.com" />
            </div>

            <!-- 标题 -->
            <div>
              <label class="text-xs text-slate-500">标题</label>
              <input v-model="form.title" class="input mt-1" placeholder="留空则自动抓取" @input="scheduleSuggest" />
            </div>

            <!-- 描述 -->
            <div>
              <label class="text-xs text-slate-500">描述</label>
              <textarea v-model="form.description" rows="2" class="input mt-1"
                        placeholder="粘贴 URL 后自动抓取，也可手动修改"></textarea>
            </div>

            <!-- 分类 + 标签 -->
            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="text-xs text-slate-500">分类</label>
                <div class="mt-1">
                  <CategorySelect
                    :model-value="form.categoryId || ''"
                    placeholder="未分类"
                    @update:model-value="form.categoryId = $event || null; suggestedCategoryId = ''"
                  />
                </div>
                <Transition name="fade">
                  <button
                    v-if="suggestedCategory && !form.categoryId"
                    type="button"
                    class="mt-1 flex items-center gap-1 text-[12px] px-2 py-0.5 rounded-md bg-[var(--accent-50)] text-[var(--accent-600)] hover:bg-[var(--accent-100)] font-medium transition"
                    @click="adoptSuggestion"
                  >
                    💡 推荐分类：{{ suggestedCategory.name }} · 采纳
                  </button>
                </Transition>
              </div>
              <div>
                <label class="text-xs text-slate-500">标签</label>
                <div class="mt-1">
                  <TagInput :tags="form.tags" @update:tags="form.tags = $event" />
                </div>
              </div>
            </div>

            <!-- 备注 -->
            <div>
              <label class="text-xs text-slate-500">备注</label>
              <textarea v-model="form.notes" rows="2" class="input mt-1" placeholder="可选"></textarea>
            </div>
          </div>

          <div class="flex items-center justify-end gap-2 mt-5 pt-4 border-t border-slate-200/50 dark:border-slate-700/50">
            <button @click="close" class="btn-ghost">取消</button>
            <button @click="onSave" class="btn-primary" :disabled="!form.url.trim()">添加</button>
          </div>
        </div>
      </div>
    </transition>
  </teleport>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import CategorySelect from './workbench/CategorySelect.vue'
import TagInput from './workbench/TagInput.vue'
import { useCategoriesStore } from '../stores/categories.js'

const props = defineProps({ modelValue: Boolean })
const emit = defineEmits(['update:modelValue', 'save'])

const cats = useCategoriesStore()

const form = ref({})
const fetching = ref(false)
const fetchOk = ref(false)

// ---------- 新建时的自动分类建议 ----------
const suggestedCategoryId = ref('')
const suggestedCategory = computed(() =>
  suggestedCategoryId.value ? cats.byId[suggestedCategoryId.value] || null : null
)
let suggestTimer = null

function scheduleSuggest() {
  clearTimeout(suggestTimer)
  suggestTimer = setTimeout(runSuggest, 500)
}

async function runSuggest() {
  if (!props.modelValue) return
  const url = (form.value.url || '').trim()
  if (!/^https?:\/\//i.test(url) || form.value.categoryId) {
    suggestedCategoryId.value = ''
    return
  }
  try {
    const id = await window.api.invoke('classify:suggest', {
      url,
      title: form.value.title || '',
      description: form.value.description || '',
      tags: form.value.tags || []
    })
    suggestedCategoryId.value = id && cats.byId[id] ? id : ''
  } catch {
    suggestedCategoryId.value = ''
  }
}

function adoptSuggestion() {
  if (!suggestedCategoryId.value) return
  form.value.categoryId = suggestedCategoryId.value
  suggestedCategoryId.value = ''
}

watch(() => props.modelValue, (visible) => {
  if (!visible) return
  form.value = {
    url: '',
    title: '',
    description: '',
    categoryId: null,
    notes: '',
    tags: []
  }
  fetching.value = false
  fetchOk.value = false
  suggestedCategoryId.value = ''
  clearTimeout(suggestTimer)
}, { immediate: true })

function close() {
  clearTimeout(suggestTimer)
  emit('update:modelValue', false)
}

/** Esc 关闭并阻止事件继续传播，避免背景快捷键同时响应 */
function onKeydown(event) {
  if (!props.modelValue || event.key !== 'Escape') return
  event.preventDefault()
  event.stopPropagation()
  close()
}

onMounted(() => window.addEventListener('keydown', onKeydown, true))
onUnmounted(() => window.removeEventListener('keydown', onKeydown, true))

// ---------- URL 自动抓取 ----------
async function onUrlBlur() {
  const url = (form.value.url || '').trim()
  if (!url || !/^https?:\/\//i.test(url)) return
  // 如果已经有标题和描述，跳过（用户可能手动填了）
  if (form.value.title && form.value.description) return
  fetching.value = true
  fetchOk.value = false
  try {
    const preview = await window.api.invoke('preview:generate', url)
    if (preview && !preview.error) {
      if (!form.value.title) form.value.title = preview.title || ''
      if (!form.value.description) form.value.description = preview.description || ''
      fetchOk.value = true
    }
  } catch {
    /* 抓取失败不影响使用 */
  }
  fetching.value = false
  // 标题/简介自动填入后重新跑一次分类建议，避免建议基于空标题
  if (fetchOk.value) scheduleSuggest()
}

function onSave() {
  const data = {
    ...form.value,
    tags: [...(form.value.tags || [])]
  }
  emit('save', data)
  close()
}
</script>
