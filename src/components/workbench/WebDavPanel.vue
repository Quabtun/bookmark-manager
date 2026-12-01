<template>
  <teleport to="body">
    <transition name="wb-modal" appear>
      <div v-if="modelValue" class="fixed inset-0 z-[var(--z-overlay)] flex items-center justify-center p-4 bg-black/40 backdrop-blur-sm" @click.self="close">
        <div class="wb-modal__dialog wb-webdav glass rounded-xl p-5 max-h-[86vh] overflow-y-auto">
          <header class="flex items-center gap-3 mb-4">
            <span class="wb-webdav__icon"><FluentIcon name="upload" :size="16" /></span>
            <div class="min-w-0 flex-1">
              <h3 class="text-title">WebDAV 私有云同步</h3>
              <p class="text-meta">坚果云 / Nextcloud / 群晖 NAS，增量时间戳双向合并</p>
            </div>
            <button class="wb-icon-btn" @click="close"><FluentIcon name="close" :size="14" /></button>
          </header>

          <div class="wb-webdav__grid">
            <label class="wb-field">
              <span class="wb-field__label">服务器地址</span>
              <input v-model="form.url" class="input wb-field__input wb-mono" placeholder="https://dav.jianguoyun.com/dav/" spellcheck="false" />
            </label>
            <label class="wb-field">
              <span class="wb-field__label">用户名</span>
              <input v-model="form.username" class="input wb-field__input" placeholder="邮箱 / 账号" spellcheck="false" />
            </label>
            <label class="wb-field">
              <span class="wb-field__label">应用密码</span>
              <input v-model="form.password" type="password" class="input wb-field__input" :placeholder="config.hasPassword ? '已保存（留空不修改）' : '应用专用密码'" />
            </label>
            <label class="wb-field">
              <span class="wb-field__label">远端文件</span>
              <input v-model="form.remotePath" class="input wb-field__input wb-mono" placeholder="bookmarkpro-sync.json" spellcheck="false" />
            </label>
          </div>

          <div class="wb-webdav__options">
            <label class="wb-webdav__switch">
              <input v-model="form.enabled" type="checkbox" />
              <span>开启自动同步</span>
            </label>
            <label class="wb-webdav__interval">
              <span>间隔</span>
              <input v-model.number="form.intervalMinutes" type="number" min="5" max="1440" class="input wb-field__input" />
              <span>分钟</span>
            </label>
            <label class="wb-webdav__switch" title="允许连接 NAS / 局域网 WebDAV">
              <input v-model="form.allowPrivateNetwork" type="checkbox" />
              <span>允许局域网</span>
            </label>
            <label class="wb-webdav__switch" title="明文 HTTP 会泄露 Basic Auth，默认禁止">
              <input v-model="form.allowInsecureHttp" type="checkbox" />
              <span>允许 HTTP</span>
            </label>
          </div>

          <div class="wb-webdav__status">
            <span class="wb-metric__label">状态</span>
            <b>{{ store.statusText }}</b>
            <span v-if="config.lastSyncAt" class="wb-webdav__time">{{ lastSyncLabel }}</span>
          </div>

          <footer class="wb-webdav__foot">
            <button class="btn" :disabled="store.testing || !hydrated" @click="onTest">{{ store.testing ? '测试中…' : '测试连接' }}</button>
            <button class="btn-primary" :disabled="store.syncing || !hydrated" @click="onSync">{{ store.syncing ? '同步中…' : '立即同步' }}</button>
            <button class="btn" :disabled="!hydrated" @click="onSave">保存配置</button>
            <button class="btn btn-danger ml-auto" :disabled="!hydrated" @click="onClear">清空</button>
          </footer>
        </div>
      </div>
    </transition>
  </teleport>
</template>

<script setup>
import { computed, reactive, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useWebDavStore } from '../../stores/webdav.js'

const props = defineProps({ modelValue: Boolean })
const emit = defineEmits(['update:modelValue'])
const store = useWebDavStore()

const form = reactive({
  url: '',
  username: '',
  password: '',
  remotePath: 'bookmarkpro-sync.json',
  enabled: false,
  intervalMinutes: 30,
  allowPrivateNetwork: false,
  allowInsecureHttp: false
})

const config = computed(() => store.config)
// 配置拉取完成前禁用所有写操作，避免用空表单覆盖已存配置
const hydrated = ref(false)
let hydrateSeq = 0

const lastSyncLabel = computed(() => {
  const ts = Number(config.value.lastSyncAt || 0)
  if (!ts) return ''
  return new Date(ts).toLocaleString('zh-CN', { hour12: false })
})

watch(
  () => props.modelValue,
  async (visible) => {
    if (!visible) {
      hydrated.value = false
      return
    }
    hydrated.value = false
    const seq = ++hydrateSeq
    try {
      await store.load()
    } catch (err) {
      if (seq !== hydrateSeq) return
      window.$toast?.('WebDAV 配置加载失败: ' + (err?.message || err), 'error')
      return
    }
    if (seq !== hydrateSeq) return
    Object.assign(form, {
      url: store.config.url || '',
      username: store.config.username || '',
      password: '',
      remotePath: store.config.remotePath || 'bookmarkpro-sync.json',
      enabled: !!store.config.enabled,
      intervalMinutes: store.config.intervalMinutes || 30,
      allowPrivateNetwork: store.config.allowPrivateNetwork === true,
      allowInsecureHttp: store.config.allowInsecureHttp === true
    })
    hydrated.value = true
  },
  { immediate: true }
)

function payload() {
  return {
    url: form.url.trim(),
    username: form.username.trim(),
    password: form.password,
    remotePath: form.remotePath.trim() || 'bookmarkpro-sync.json',
    enabled: form.enabled,
    intervalMinutes: Number(form.intervalMinutes) || 30,
    allowPrivateNetwork: !!form.allowPrivateNetwork,
    allowInsecureHttp: !!form.allowInsecureHttp
  }
}

async function onSave() {
  if (!hydrated.value) return
  const saved = await store.save(payload())
  if (saved) form.password = ''
}

async function onTest() {
  if (!hydrated.value) return
  const saved = await store.save(payload())
  if (!saved) return
  await store.test()
}

async function onSync() {
  if (!hydrated.value) return
  const saved = await store.save(payload())
  if (!saved) return
  await store.sync()
}

async function onClear() {
  if (!hydrated.value) return
  try {
    await window.api.invoke('webdav:clear')
    await store.load()
    Object.assign(form, { url: '', username: '', password: '', remotePath: 'bookmarkpro-sync.json', enabled: false, intervalMinutes: 30, allowPrivateNetwork: false, allowInsecureHttp: false })
    window.$toast?.('WebDAV 配置已清空', 'info')
  } catch {
    window.$toast?.('清空失败', 'error')
  }
}

function close() {
  emit('update:modelValue', false)
}
</script>
