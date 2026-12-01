<template>
  <teleport to="body">
    <transition name="wb-modal" appear>
      <div v-if="modelValue" class="fixed inset-0 z-[var(--z-overlay)] flex items-center justify-center p-4 bg-black/40 backdrop-blur-sm" @click.self="close">
        <div class="wb-modal__dialog w-full max-w-3xl glass rounded-xl shadow-glass p-5 max-h-[86vh] flex flex-col">
          <div class="flex items-start justify-between gap-4 mb-4">
            <div>
              <h3 class="text-lg font-semibold">书签环境管理</h3>
              <p class="text-xs text-slate-400 mt-1 leading-relaxed">
                每个环境拥有完全独立的书签、分类树、搜索索引、回收站与保险箱；切换环境不会互相影响。
              </p>
            </div>
            <button class="text-slate-400 hover:text-slate-600 text-xl leading-none" title="关闭" @click="close">×</button>
          </div>

          <div class="flex-1 overflow-y-auto space-y-2 pr-1">
            <div
              v-for="env in environments"
              :key="env.id"
              class="rounded-xl p-3.5 border transition"
              :class="env.id === currentEnvId
                ? 'bg-accent/10 border-accent/30'
                : 'bg-slate-50 dark:bg-slate-700/40 border-transparent'"
            >
              <div class="flex items-start gap-3">
                <span
                  class="w-10 h-10 shrink-0 rounded-xl flex items-center justify-center text-white text-base font-bold shadow-sm"
                  :style="{ background: env.color || '#2563eb' }"
                >
                  {{ envBadge(env) }}
                </span>

                <div class="flex-1 min-w-0">
                  <div class="flex items-center gap-2 flex-wrap">
                    <span class="font-semibold text-sm truncate">{{ env.name }}</span>
                    <span v-if="env.id === currentEnvId" class="text-[11px] px-1.5 py-0.5 rounded bg-accent/15 text-accent">当前</span>
                    <span v-if="env.isDefault" class="text-[11px] px-1.5 py-0.5 rounded bg-slate-200 dark:bg-slate-600/60 text-slate-500 dark:text-slate-300">默认</span>
                  </div>
                  <div v-if="env.description" class="text-[12px] text-slate-400 mt-0.5 truncate">{{ env.description }}</div>
                  <div class="text-[12px] text-slate-400 mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5">
                    <span>{{ env.bookmarkCount || 0 }} 条书签</span>
                    <span>·</span>
                    <span>{{ env.categoryCount || 0 }} 个文件夹</span>
                    <span>·</span>
                    <span>{{ formatSize(env.dbSizeBytes) }}</span>
                    <span>·</span>
                    <span>{{ env.vaultLocked ? '保险箱已锁' : '保险箱未锁' }}</span>
                    <span v-if="env.recycledCount">· 回收站 {{ env.recycledCount }}</span>
                  </div>
                </div>

                <div class="flex items-center gap-1 shrink-0 self-center">
                  <button
                    v-if="env.id !== currentEnvId"
                    class="btn-ghost text-xs"
                    @click="doSwitch(env)"
                  >一键切换</button>
                  <span v-else class="text-xs text-slate-400 px-2">使用中</span>
                  <button class="btn-ghost text-xs" title="导出该环境为 JSON" @click="doExport(env)">导出</button>
                  <button class="btn-ghost text-xs" title="编辑环境信息" @click="openEdit(env)">编辑</button>
                  <button
                    v-if="!env.isDefault && env.id !== currentEnvId"
                    class="btn-ghost text-xs text-red-400"
                    title="删除环境"
                    @click="doDelete(env)"
                  >删除</button>
                </div>
              </div>
            </div>

            <div v-if="environments.length === 0" class="text-center text-xs text-slate-400 py-10">
              暂无环境，点击下方按钮创建第一个独立书签库。
            </div>
          </div>

          <div class="flex items-center justify-between gap-3 mt-4 pt-4 border-t border-slate-200/50 dark:border-slate-700/50">
            <p class="text-[12px] text-slate-400 leading-relaxed">
              切换为热切换，无需重启；当前环境的后台任务会先暂停，再加载目标环境的独立数据库。
            </p>
            <button class="btn-accent text-xs shrink-0" @click="openCreate">＋ 新建环境</button>
          </div>
        </div>

        <!-- 新建环境 -->
        <teleport to="body">
          <Transition name="wb-modal">
            <div v-if="createDialog.visible" class="fixed inset-0 z-[calc(var(--z-overlay)+50)] flex items-center justify-center p-4 bg-black/40 backdrop-blur-sm" @click.self="createDialog.visible = false">
              <div class="wb-modal__dialog w-full max-w-xl glass rounded-xl shadow-glass p-5 max-h-[88vh] overflow-y-auto">
              <h3 class="text-base font-semibold mb-1">新建书签环境</h3>
              <p class="text-[12px] text-slate-400 mb-3">环境会创建独立的 SQLite 书签库，后续新增、删除、搜索、保险箱完全隔离。</p>

              <label class="text-xs text-slate-500">环境名称</label>
              <input
                ref="createInput"
                v-model="createDialog.name"
                class="input text-sm mt-1 mb-3"
                placeholder="例如：工作书签 / 学习资料"
                @keydown.enter="doCreate"
              />

              <div class="text-xs text-slate-500 mb-1.5">创建方式</div>
              <div class="grid grid-cols-1 sm:grid-cols-3 gap-2 mb-3">
                <button
                  v-for="mode in CREATE_MODES"
                  :key="mode.id"
                  class="rounded-lg border p-3 text-left transition"
                  :class="createDialog.mode === mode.id
                    ? 'border-accent/60 bg-accent/10'
                    : 'border-[var(--stroke-subtle)] hover:bg-slate-50 dark:hover:bg-slate-700/40'"
                  @click="createDialog.mode = mode.id"
                >
                  <div class="flex items-center gap-1.5 text-sm font-medium">
                    <FluentIcon :name="mode.icon" :size="14" />
                    {{ mode.label }}
                  </div>
                  <div class="text-[11px] text-slate-400 mt-1 leading-relaxed">{{ mode.hint }}</div>
                </button>
              </div>

              <label v-if="createDialog.mode === 'empty'" class="flex items-center gap-2 text-xs text-slate-500 cursor-pointer mb-3">
                <input v-model="createDialog.withDefaultCategories" type="checkbox" class="rounded" />
                预置常用默认分类（开发 / 设计 / 学习 / 工具…）
              </label>

              <div class="grid grid-cols-2 gap-3">
                <div>
                  <div class="text-xs text-slate-500 mb-1">主题色</div>
                  <div class="flex flex-wrap items-center gap-1.5">
                    <button
                      v-for="color in COLOR_PRESETS"
                      :key="color"
                      class="w-6 h-6 rounded-full border-2 transition"
                      :class="createDialog.color === color ? 'border-slate-900 dark:border-white scale-110' : 'border-transparent'"
                      :style="{ background: color }"
                      :title="color"
                      @click="createDialog.color = color"
                    ></button>
                  </div>
                </div>
                <div>
                  <div class="text-xs text-slate-500 mb-1">图标</div>
                  <div class="flex flex-wrap items-center gap-1">
                    <button
                      v-for="icon in ICON_PRESETS"
                      :key="icon"
                      class="w-7 h-7 rounded-lg text-sm transition"
                      :class="createDialog.icon === icon ? 'bg-accent/15 ring-1 ring-accent/40' : 'hover:bg-slate-100 dark:hover:bg-slate-700/50'"
                      :title="icon"
                      @click="createDialog.icon = icon"
                    >{{ icon }}</button>
                  </div>
                </div>
              </div>

              <label class="text-xs text-slate-500 block mt-3">简介（可选）</label>
              <input v-model="createDialog.description" class="input text-sm mt-1" placeholder="一句话说明这个环境的用途" />

              <label class="flex items-center gap-2 text-xs text-slate-500 cursor-pointer mt-3">
                <input v-model="createDialog.switchAfterCreate" type="checkbox" class="rounded" />
                创建后立即切换到新环境
              </label>

              <div class="flex justify-end gap-2 mt-4">
                <button class="btn-ghost text-xs" @click="createDialog.visible = false">取消</button>
                <button class="btn-accent text-xs" :disabled="creating" @click="doCreate">
                  {{ creating ? '创建中…' : '创建环境' }}
                </button>
              </div>
            </div>
            </div>
          </Transition>
        </teleport>

        <!-- 编辑环境 -->
        <teleport to="body">
          <Transition name="wb-modal">
            <div v-if="editDialog.visible" class="fixed inset-0 z-[calc(var(--z-overlay)+50)] flex items-center justify-center p-4 bg-black/40 backdrop-blur-sm" @click.self="editDialog.visible = false">
              <div class="wb-modal__dialog w-full max-w-md glass rounded-xl shadow-glass p-5">
              <h3 class="text-base font-semibold mb-3">编辑环境信息</h3>

              <label class="text-xs text-slate-500">名称</label>
              <input v-model="editDialog.name" class="input text-sm mt-1 mb-3" placeholder="环境名称" />

              <div class="text-xs text-slate-500 mb-1">主题色</div>
              <div class="flex flex-wrap items-center gap-1.5 mb-3">
                <button
                  v-for="color in COLOR_PRESETS"
                  :key="color"
                  class="w-6 h-6 rounded-full border-2 transition"
                  :class="editDialog.color === color ? 'border-slate-900 dark:border-white scale-110' : 'border-transparent'"
                  :style="{ background: color }"
                  :title="color"
                  @click="editDialog.color = color"
                ></button>
              </div>

              <div class="text-xs text-slate-500 mb-1">图标</div>
              <div class="flex flex-wrap items-center gap-1 mb-3">
                <button
                  v-for="icon in ICON_PRESETS"
                  :key="icon"
                  class="w-7 h-7 rounded-lg text-sm transition"
                  :class="editDialog.icon === icon ? 'bg-accent/15 ring-1 ring-accent/40' : 'hover:bg-slate-100 dark:hover:bg-slate-700/50'"
                  :title="icon"
                  @click="editDialog.icon = icon"
                >{{ icon }}</button>
              </div>

              <label class="text-xs text-slate-500">简介</label>
              <input v-model="editDialog.description" class="input text-sm mt-1" placeholder="环境用途说明" />

              <div class="flex justify-end gap-2 mt-4">
                <button class="btn-ghost text-xs" @click="editDialog.visible = false">取消</button>
                <button class="btn-accent text-xs" :disabled="saving" @click="doSaveEdit">
                  {{ saving ? '保存中…' : '保存' }}
                </button>
              </div>
            </div>
            </div>
          </Transition>
        </teleport>
      </div>
    </transition>
  </teleport>
</template>

<script setup>
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import FluentIcon from './shell/FluentIcon.vue'
import { useConfirm } from '../composables/useConfirm.js'
import { useWorkspaceStore } from '../stores/workspace.js'

const props = defineProps({
  modelValue: Boolean,
  initialAction: { type: String, default: '' }
})
const emit = defineEmits(['update:modelValue', 'switched'])

const confirmAction = useConfirm()
const workspace = useWorkspaceStore()
const createInput = ref(null)
const creating = ref(false)
const saving = ref(false)

const environments = computed(() => workspace.environments)
const currentEnvId = computed(() => workspace.currentEnvId)

const COLOR_PRESETS = ['#2563eb', '#0ea5e9', '#10b981', '#f59e0b', '#ef4444', '#ec4899', '#8b5cf6', '#64748b']
const ICON_PRESETS = ['📚', '💼', '🧪', '🌱', '⭐', '🎨', '🧭', '🗂️']
const CREATE_MODES = [
  { id: 'empty', label: '空白环境', icon: 'inbox', hint: '0 书签，可从零开始整理' },
  { id: 'structure', label: '仅复制分类结构', icon: 'folder', hint: '复制当前文件夹树，书签为空' },
  { id: 'mirror', label: '完整镜像当前环境', icon: 'copy', hint: '复制全部书签、分类与离线正文' }
]

const createDialog = reactive({
  visible: false,
  name: '',
  mode: 'empty',
  withDefaultCategories: true,
  switchAfterCreate: true,
  color: COLOR_PRESETS[0],
  icon: ICON_PRESETS[0],
  description: ''
})

const editDialog = reactive({
  visible: false,
  id: '',
  name: '',
  color: COLOR_PRESETS[0],
  icon: ICON_PRESETS[0],
  description: ''
})

watch(
  () => props.modelValue,
  async (visible) => {
    if (!visible) return
    await workspace.load()
    if (props.initialAction === 'create') openCreate()
  },
  { immediate: true }
)

function close() {
  emit('update:modelValue', false)
}

/** Esc 只处理内层子弹窗：关闭子弹窗并阻止冒泡，外层统一交给 OverlayHost */
function onKeydown(event) {
  if (event.key !== 'Escape') return
  if (createDialog.visible) {
    event.preventDefault()
    event.stopPropagation()
    createDialog.visible = false
    return
  }
  if (editDialog.visible) {
    event.preventDefault()
    event.stopPropagation()
    editDialog.visible = false
  }
}

onMounted(() => window.addEventListener('keydown', onKeydown, true))
onUnmounted(() => window.removeEventListener('keydown', onKeydown, true))

function formatSize(bytes) {
  const value = Number(bytes) || 0
  if (value < 1024) return `${value} B`
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`
  if (value < 1024 * 1024 * 1024) return `${(value / 1024 / 1024).toFixed(1)} MB`
  return `${(value / 1024 / 1024 / 1024).toFixed(2)} GB`
}

function envBadge(env) {
  const icon = String(env.icon || '').trim()
  if (icon && [...icon].length <= 2 && !/^[a-z-]+$/i.test(icon)) return icon
  return String(env.name || '?').slice(0, 1).toUpperCase()
}

function openCreate() {
  Object.assign(createDialog, {
    visible: true,
    name: '',
    mode: 'empty',
    withDefaultCategories: true,
    switchAfterCreate: true,
    color: COLOR_PRESETS[0],
    icon: ICON_PRESETS[0],
    description: ''
  })
  nextTick(() => createInput.value?.focus())
}

async function doCreate() {
  if (creating.value) return
  const name = createDialog.name.trim()
  if (!name) {
    window.$toast?.('请输入环境名称', 'error')
    return
  }
  creating.value = true
  try {
    const env = await workspace.create({
      name,
      color: createDialog.color,
      icon: createDialog.icon,
      description: createDialog.description.trim(),
      mode: createDialog.mode,
      withDefaultCategories: createDialog.mode === 'empty' && createDialog.withDefaultCategories,
      switchAfterCreate: createDialog.switchAfterCreate
    })
    if (!env) return
    createDialog.visible = false
    // 只有真正发生环境切换才通知外层并关闭管理弹窗；
    // 非切换新建由 workspace.create 内部 load() 刷新列表，弹窗保持打开。
    if (createDialog.switchAfterCreate) {
      emit('switched', env.id)
      close()
    }
  } finally {
    creating.value = false
  }
}

async function doSwitch(env) {
  const ok = await workspace.switchTo(env.id)
  if (ok) {
    emit('switched', env.id)
    close()
  }
}

async function doExport(env) {
  await workspace.exportEnv(env.id)
}

function openEdit(env) {
  Object.assign(editDialog, {
    visible: true,
    id: env.id,
    name: env.name,
    color: env.color || COLOR_PRESETS[0],
    icon: env.icon || ICON_PRESETS[0],
    description: env.description || ''
  })
}

async function doSaveEdit() {
  if (saving.value) return
  const name = editDialog.name.trim()
  if (!name) {
    window.$toast?.('环境名称不能为空', 'error')
    return
  }
  saving.value = true
  try {
    const updated = await workspace.update(editDialog.id, {
      name,
      color: editDialog.color,
      icon: editDialog.icon,
      description: editDialog.description.trim()
    })
    if (updated) {
      editDialog.visible = false
      // 编辑不涉及切换：仅关闭内层编辑框，管理弹窗保持打开、列表已由 store 刷新
    }
  } finally {
    saving.value = false
  }
}

function doDelete(env) {
  confirmAction(
    `确定删除环境「${env.name}」？\n\n该环境的独立 SQLite 书签库将被永久删除，此操作不可恢复。`,
    async () => {
      const ok = await workspace.remove(env.id)
      if (ok) {
        window.$toast?.('环境已删除', 'info')
        // 删除不是切换：workspace.remove 已刷新列表，保持管理弹窗打开
      }
    },
    { title: '删除环境', confirmText: '永久删除' }
  )
}
</script>
