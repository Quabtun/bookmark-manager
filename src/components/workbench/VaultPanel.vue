<template>
  <teleport to="body">
    <transition name="wb-modal" appear>
      <div v-if="modelValue" class="fixed inset-0 z-[var(--z-overlay)] flex items-center justify-center p-4 bg-black/40 backdrop-blur-sm" @click.self="close">
        <div class="wb-modal__dialog wb-webdav glass rounded-xl p-5" style="width:min(520px,94vw)">
          <header class="flex items-center gap-3 mb-4">
            <span class="wb-webdav__icon" style="background:linear-gradient(135deg,#8b5cf6,#6366f1)">
              <FluentIcon name="key" :size="16" />
            </span>
            <div class="min-w-0 flex-1">
              <h3 class="text-title">私密保险箱</h3>
              <p class="text-meta">AES-256-GCM · 空闲 5 分钟自动上锁</p>
            </div>
            <button class="wb-icon-btn" @click="close"><FluentIcon name="close" :size="14" /></button>
          </header>

          <div class="wb-vault__status">
            <span class="wb-vault__dot" :data-locked="vault.locked" :data-active="vault.active"></span>
            <b>{{ vault.locked ? '已锁定' : vault.active ? '已解锁' : '未启用' }}</b>
            <span v-if="vault.active" class="wb-vault__count">{{ vault.count }} 条受保护书签</span>
          </div>

          <!-- 未启用：选择分类 + 设置主密码 -->
          <template v-if="!vault.active">
            <div class="wb-vault__section-title">选择要保护的分类</div>
            <div class="wb-vault__categories">
              <label v-for="cat in cats.sorted" :key="cat.id" class="wb-vault__category">
                <input v-model="selectedIds" type="checkbox" :value="cat.id" />
                <span class="w-2.5 h-2.5 rounded-full shrink-0" :style="{ background: cat.color || '#64748b' }"></span>
                <span class="truncate">{{ cat.name }}</span>
                <span class="wb-vault__cat-count">{{ wb.categoryCounts[cat.id] || 0 }}</span>
              </label>
            </div>
            <div class="wb-webdav__grid mt-3">
              <label class="wb-field">
                <span class="wb-field__label">主密码</span>
                <input v-model="password" type="password" class="input wb-field__input" placeholder="至少 4 个字符" />
              </label>
              <label class="wb-field">
                <span class="wb-field__label">确认密码</span>
                <input v-model="confirm" type="password" class="input wb-field__input" placeholder="再次输入" />
              </label>
            </div>
            <p class="wb-vault__hint">启用后，所选分类及其子分类下的书签会在上锁时整行加密移出主库，日常不可见。</p>
            <footer class="wb-webdav__foot">
              <button class="btn-primary" :disabled="vault.busy" @click="enable">
                {{ vault.busy ? '处理中…' : '启用保险箱' }}
              </button>
            </footer>
          </template>

          <!-- 已启用且锁定：输入密码解锁 -->
          <template v-else-if="vault.locked">
            <div class="wb-vault__section-title">输入主密码解锁</div>
            <label class="wb-field">
              <span class="wb-field__label">主密码</span>
              <input v-model="password" type="password" class="input wb-field__input" placeholder="主密码" @keydown.enter="doUnlock" />
            </label>
            <footer class="wb-webdav__foot">
              <button class="btn-primary" :disabled="vault.busy" @click="doUnlock">
                {{ vault.busy ? '解密中…' : '解锁并恢复' }}
              </button>
            </footer>
          </template>

          <!-- 已启用且解锁：上锁 / 关闭 -->
          <template v-else>
            <div class="wb-vault__section-title">受保护的分类</div>
            <div class="wb-vault__chips">
              <span v-for="id in vault.status.categoryIds" :key="id" class="wb-filter-chip">
                {{ cats.byId[id]?.name || id }}
              </span>
            </div>
            <p class="wb-vault__hint">当前书签已解密并可见。点击「立即上锁」会重新加密并移出主库。</p>
            <footer class="wb-webdav__foot">
              <button class="btn-primary" :disabled="vault.busy" @click="doLock">
                {{ vault.busy ? '加密中…' : '立即上锁' }}
              </button>
              <button class="btn ml-auto" :disabled="vault.busy" @click="doDisable">关闭保险箱</button>
            </footer>
          </template>
        </div>
      </div>
    </transition>
  </teleport>
</template>

<script setup>
import { ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useVaultStore } from '../../stores/vault.js'
import { useCategoriesStore } from '../../stores/categories.js'
import { useWorkbenchStore } from '../../stores/workbench.js'

const props = defineProps({ modelValue: Boolean })
const emit = defineEmits(['update:modelValue'])

const vault = useVaultStore()
const cats = useCategoriesStore()
const wb = useWorkbenchStore()

const selectedIds = ref([])
const password = ref('')
const confirm = ref('')

watch(
  () => props.modelValue,
  async (visible) => {
    if (!visible) return
    password.value = ''
    confirm.value = ''
    await vault.load()
    selectedIds.value = [...(vault.status.categoryIds || [])]
  },
  { immediate: true }
)

async function enable() {
  if (password.value !== confirm.value) {
    window.$toast?.('两次输入的密码不一致', 'warn')
    return
  }
  const result = await vault.setup(password.value, selectedIds.value)
  if (result) {
    password.value = ''
    confirm.value = ''
  }
}

async function doUnlock() {
  if (!password.value) return
  const result = await vault.unlock(password.value)
  if (result) password.value = ''
}

async function doLock() {
  await vault.lock()
}

async function doDisable() {
  // vault.disable 内部已按结果 toast，这里不再重复弹成功提示
  await vault.disable()
}

function close() {
  emit('update:modelValue', false)
}
</script>
