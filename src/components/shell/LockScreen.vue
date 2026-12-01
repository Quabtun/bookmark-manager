<template>
  <transition name="fade">
    <div v-if="visible" class="lock-screen">
      <div class="lock-screen__card">
        <span class="lock-screen__logo">
          <FluentIcon name="bookmark" :size="22" :stroke-width="1.8" />
        </span>
        <h1 class="lock-screen__title">BookmarkPro 已锁定</h1>
        <p class="lock-screen__hint">输入主密码解锁本地书签库</p>

        <form v-if="!booting" class="lock-screen__form" @submit.prevent="unlock">
          <input
            ref="inputEl"
            v-model="password"
            type="password"
            class="input lock-screen__input"
            placeholder="主密码"
            autocomplete="current-password"
            @input="error = ''"
          />
          <button class="btn-primary lock-screen__submit" type="submit" :disabled="checking">
            {{ checking ? '验证中…' : '解锁' }}
          </button>
        </form>
        <p v-else class="lock-screen__hint">正在加载本地安全配置…</p>

        <p v-if="error" :key="errorTick" class="lock-screen__error">{{ error }}</p>
        <p class="lock-screen__meta">本地锁屏 · 空闲 5 分钟自动锁定</p>
      </div>
    </div>
  </transition>
</template>

<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import FluentIcon from './FluentIcon.vue'
import { useSettingsStore } from '../../stores/settings.js'
import { clearBootCaches } from '../../stores/bookmarks.js'
import { shouldStartIdleLock } from '../../utils/lockGuard.js'

const settings = useSettingsStore()
const password = ref('')
const error = ref('')
const checking = ref(false)
const inputEl = ref(null)
const errorTick = ref(0)

/** 每次出现错误都重新触发一次轻量抖动 */
watch(error, (value) => {
  if (value) errorTick.value += 1
})

const booting = computed(() => settings.bootLockEnabled || !settings.loaded)
const visible = computed(() => settings.bootLockEnabled || settings.lockActive)

let idleTimer = null
let lastActivityAt = 0

/** 只有「已启用 + 已设密码 + 当前解锁」时才计时；lockActive=false 正是解锁态 */
function lockConfiguredAndUnlocked() {
  return shouldStartIdleLock(settings.settings, settings.lockUnlocked)
}

function resetIdle() {
  clearTimeout(idleTimer)
  if (!lockConfiguredAndUnlocked()) return
  idleTimer = setTimeout(() => {
    settings.lockUnlocked = false
    password.value = ''
    error.value = ''
    clearBootCaches()
    window.__BM_LOCKED__ = true
  }, 5 * 60 * 1000)
}

/** 锁态同步到全局标记，供明文缓存守卫读取 */
function syncLockFlag() {
  window.__BM_LOCKED__ = visible.value === true
}

/** mousemove / wheel 高频触发：限制空闲重置最多每秒一次 */
function onActivity() {
  const now = Date.now()
  if (now - lastActivityAt < 1000) return
  lastActivityAt = now
  resetIdle()
}

const activityEvents = ['mousemove', 'mousedown', 'keydown', 'touchstart', 'wheel']

onMounted(() => {
  activityEvents.forEach((name) => window.addEventListener(name, onActivity, { passive: true }))
  syncLockFlag()
  if (visible.value) {
    clearBootCaches()
    nextTick(() => inputEl.value?.focus())
  }
})

onUnmounted(() => {
  activityEvents.forEach((name) => window.removeEventListener(name, onActivity))
  clearTimeout(idleTimer)
})

watch(visible, async (value) => {
  syncLockFlag()
  if (!value) {
    resetIdle()
    return
  }
  clearBootCaches()
  await nextTick()
  inputEl.value?.focus()
}, { immediate: true })

// 启动锁屏预读结束时 booting 由 true → false，此时需要主动聚焦密码框
watch(booting, async (value) => {
  if (!value && visible.value) {
    await nextTick()
    inputEl.value?.focus()
  }
})

async function unlock() {
  const s = settings.settings || {}
  if (!password.value) {
    error.value = '请输入密码'
    return
  }
  checking.value = true
  try {
    const [saltHex, expected] = String(s.lockPassword || '').split(':')
    if (!saltHex || !expected) throw new Error('锁定配置损坏')
    const salt = new Uint8Array(saltHex.match(/.{2}/g).map((b) => parseInt(b, 16)))
    const keyMaterial = await crypto.subtle.importKey(
      'raw',
      new TextEncoder().encode(password.value),
      'PBKDF2',
      false,
      ['deriveBits']
    )
    const derived = await crypto.subtle.deriveBits(
      { name: 'PBKDF2', salt, iterations: 100000, hash: 'SHA-256' },
      keyMaterial,
      256
    )
    const hashHex = Array.from(new Uint8Array(derived))
      .map((b) => b.toString(16).padStart(2, '0'))
      .join('')
    if (hashHex !== expected) {
      error.value = '密码不正确'
      return
    }
    settings.lockUnlocked = true
    password.value = ''
    resetIdle()
  } catch (err) {
    error.value = String(err?.message || err || '解锁失败')
  } finally {
    checking.value = false
  }

  // 供自动化/调试读取：锁定状态只存在于当前会话
  window.__BM_LOCKED__ = !settings.lockUnlocked
}
</script>
