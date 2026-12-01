<template>
  <div class="h-screen flex flex-col bg-theme text-[var(--text-primary)]">
    <template v-if="!contentHidden">
      <Transition name="fade">
        <TopNavBar v-if="route.name !== 'home'" class="shrink-0" />
      </Transition>

      <!-- 路由出口：轻量淡切，避免页面瞬闪 -->
      <div class="flex-1 min-h-0">
        <router-view v-slot="{ Component }">
          <Transition name="wb-page" mode="out-in">
            <component :is="Component" />
          </Transition>
        </router-view>
      </div>

      <!-- 后台作业状态栏（底部，替代旧的右下角浮窗） -->
      <JobStatusBar />
    </template>

    <!-- 全局通知：Teleport 到 body，层级永远高于弹窗 / 菜单 / 抽屉 -->
    <Teleport to="body">
      <div
        class="toast-host fixed bottom-12 left-1/2 -translate-x-1/2 flex w-[min(92vw,420px)] flex-col gap-2 md:left-auto md:right-5 md:translate-x-0 md:w-auto pointer-events-none"
        :data-job-expanded="jobs.expanded ? 'true' : 'false'"
      >
        <transition-group name="toast">
          <div
            v-for="t in toasts"
            :key="t.id"
            class="glass rounded-xl px-4 py-2.5 text-xs flex items-center gap-2 w-full md:min-w-[200px] md:w-auto pointer-events-auto"
          >
            <span class="leading-none">{{ toastIcon(t.type) }}</span>
            <span>{{ t.msg }}</span>
          </div>
        </transition-group>
      </div>
    </Teleport>

    <!-- 浮层统一出口 -->
    <OverlayHost />

    <!-- 全局右键上下文菜单（单例，Teleport 到 body） -->
    <ContextMenu
      :open="contextMenuState.open"
      :x="contextMenuState.x"
      :y="contextMenuState.y"
      :items="contextMenuState.items"
      @select="onMenuSelect"
      @close="closeMenu"
    />

    <!-- 应用锁定 -->
    <LockScreen />
  </div>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import TopNavBar from './components/shell/TopNavBar.vue'
import JobStatusBar from './components/shell/JobStatusBar.vue'
import OverlayHost from './components/shell/OverlayHost.vue'
import LockScreen from './components/shell/LockScreen.vue'
import ContextMenu from './components/shell/ContextMenu.vue'
import { useSettingsStore } from './stores/settings.js'
import { useJobsStore } from './stores/jobs.js'
import { useBookmarksStore } from './stores/bookmarks.js'
import { useVaultStore } from './stores/vault.js'
import { useUiStore } from './stores/ui.js'
import { useOverlay } from './composables/useOverlay.js'
import { contextMenuState, closeMenu } from './composables/useAppContextMenu.js'
import { SHORTCUT_REGISTRY } from './composables/useKeyboardShortcuts.js'
import { applySiteInspection } from './utils/siteCard.js'

const route = useRoute()

const settings = useSettingsStore()
const jobs = useJobsStore()
const bm = useBookmarksStore()
const vault = useVaultStore()
const overlay = useOverlay()
const toasts = ref([])
let toastId = 0

/** 锁屏（含启动阶段的锁屏预读）期间不挂载任何业务视图，避免明文闪现。 */
const contentHidden = computed(
  () => !settings.loaded || settings.bootLockEnabled || settings.lockActive
)

/** F1 全局速查表：主工作台不渲染 TopNavBar，因此必须挂在根组件 */
function onGlobalKeydown(event) {
  if (event.defaultPrevented) return
  if (event.key !== 'F1') return
  if (overlay.stack.value.length > 0) return
  event.preventDefault()
  overlay.open('shortcutHelp', {
    items: SHORTCUT_REGISTRY.map((item) => ({ keys: item.keys, label: item.label }))
  })
}

/**
 * 全局 toast。
 * @param {string} msg
 * @param {'info'|'success'|'error'|'warn'} [type]
 */
function toast(msg, type = 'info') {
  const id = ++toastId
  toasts.value.push({ id, msg, type })
  setTimeout(() => {
    toasts.value = toasts.value.filter((t) => t.id !== id)
  }, 2800)
}
// 在 Vue 挂载前就暴露 toast，防竞态
window.$toast = toast

/**
 * toast 图标。
 * @param {string} type
 * @returns {string}
 */
function toastIcon(type) {
  return { info: 'ℹ️', success: '✅', error: '❌', warn: '⚠️' }[type] || 'ℹ️'
}

/** 菜单项点击：先关菜单再执行动作，避免动作里的浮层被菜单层遮挡 */
function onMenuSelect(item) {
  closeMenu()
  try {
    item?.action?.()
  } catch (err) {
    console.error('[context-menu]', err)
  }
}

let offs = []
/** 空闲调度句柄：卸载时必须取消，否则回调会打到已销毁的 store / 视图 */
const idleHandles = []
let unloaded = false

// 文件拖放不走 Tauri 原生事件：`tauri.conf.json` 里 `dragDropEnabled: false`
// （开启会让 HTML5 拖放整体失效），原生 `onDragDropEvent` 永远不会触发。
// 真实路径由 `useUrlDrop` 读取 `dataTransfer.files` 内容后交给 `io:previewImportContent`。

function runIdle(fn, timeout) {
  if (unloaded) return
  if (typeof window.requestIdleCallback === 'function') {
    // 记录调度方式：idle 句柄与 timeout 句柄的取消 API 不同，混用会误取消同号定时器
    idleHandles.push({
      kind: 'idle',
      id: window.requestIdleCallback(() => {
        if (!unloaded) fn()
      }, { timeout })
    })
  } else {
    const handle = setTimeout(() => {
      if (!unloaded) fn()
    }, Math.min(timeout, 1500))
    idleHandles.push({ kind: 'timeout', id: handle })
  }
}

onMounted(() => {
  // 关键：不 await —— 设置加载不阻塞首屏渲染。
  // 主题/布局在设置返回后由 store 内部 watch 应用，骨架先出来。
  settings.load()
    .then(() => {
      // 启动空闲期真正执行一次静默更新检查（受 settings.updater.autoCheck 控制）
      const runUpdateCheck = () => {
        if (settings.settings?.updater?.autoCheck === false) return
        window.api
          .invoke('updater:check', true)
          .then((info) => {
            // 静默检查只在「确实有更新」时给一次非阻塞提示，绝不打断首屏
            if (info?.state === 'available' && info?.latestVersion) {
              window.$toast?.(
                `发现新版本 v${info.latestVersion}，可在「设置 → 关于与更新」查看`,
                'info'
              )
            }
          })
          .catch(() => {})
      }
      // 威胁库预热：过期时静默同步一次，失败绝不打扰首屏
      const warmThreatFeeds = () => {
        const security = settings.settings?.security || {}
        if (security.enabled === false || security.enableLocalFeeds === false) return
        Promise.resolve(window.api.invoke('security:feedStatus'))
          .then((status) => {
            if (!status || typeof status !== 'object') return
            if (!status.stale && status.updatedAt) return
            return window.api.invoke('security:syncFeeds')
          })
          .catch(() => {})
      }
      runIdle(runUpdateCheck, 3000)
      runIdle(warmThreatFeeds, 4000)
    })
    .catch((err) => {
      console.error('[boot] 设置加载失败', err)
      // 加载失败不能让首屏永久停在骨架；锁屏配置缺失时按未启用处理
      settings.loaded = true
    })
  // 后台任务订阅不参与首屏：首帧之后再拉任务列表
  const initJobs = () => jobs.init().catch(() => {})
  runIdle(initJobs, 900)
  offs.push(
    window.api.on('bm:favicon-updated', ({ id, favicon }) => {
      // 后台图标任务完成后同步内存中的书签，避免列表仍显示旧图标
      const item = bm.bookmarks.find((b) => b.id === id)
      if (item) item.favicon = favicon
      // 先清缓存再派发，确保各 Favicon 组件重读的是新文件
      if (favicon) useUiStore().clearFavicon(favicon)
      window.dispatchEvent(new CustomEvent('favicon-updated', { detail: { id, favicon } }))
    })
  )
  // 单条校验完成：就地合并状态 / 官方跳转 / Server / 远端标题，无需等待整批任务结束
  offs.push(
    window.api.on('bm:validate-updated', (patch) => {
      if (!patch?.id) return
      const item = bm.bookmarks.find((b) => b.id === patch.id)
      if (!item) return
      const { id, ...rest } = patch
      Object.assign(item, rest)
    })
  )
  // 全维站点巡检完成：一次性合并状态 / 位置 / WHOIS / 站点画像 / 图标 / 预览
  offs.push(
    window.api.on('bm:site-inspected', (patch) => {
      if (!patch?.id) return
      const item = bm.bookmarks.find((b) => b.id === patch.id)
      if (!item) return
      const { id, ...rest } = patch
      const ui = useUiStore()
      // 先清缓存并合并数据，再派发事件：监听方读到的 bookmark.favicon 必须已是新值
      if (rest.favicon) ui.clearFavicon(rest.favicon)
      if (rest.previewHash) ui.clearPreview(item.url)
      applySiteInspection(item, rest)
      if (rest.favicon) {
        window.dispatchEvent(new CustomEvent('favicon-updated', { detail: { id, favicon: rest.favicon } }))
      }
      if (rest.previewHash) {
        window.dispatchEvent(
          new CustomEvent('preview-updated', {
            detail: { id, url: item.url, previewHash: rest.previewHash }
          })
        )
      }
    })
  )
  // 服务器信息 / WHOIS / 预览完成：即时更新单条书签
  offs.push(
    window.api.on('bm:geo-updated', ({ id, geo }) => {
      const item = bm.bookmarks.find((b) => b.id === id)
      if (item) item.geo = geo
    })
  )
  offs.push(
    window.api.on('bm:whois-updated', ({ id, whois }) => {
      const item = bm.bookmarks.find((b) => b.id === id)
      if (item) item.whois = whois
    })
  )
  // 后台预览任务完成：清除负缓存并就地更新 previewHash，卡片通过 watch 实时刷新
  offs.push(
    window.api.on('bm:preview-updated', ({ id, url, previewHash, description }) => {
      const ui = useUiStore()
      if (url) ui.clearPreview(url)
      const item = bm.bookmarks.find((b) => b.id === id)
      if (item) {
        item.previewHash = previewHash
        if (!item.description && description) item.description = description
      }
      window.dispatchEvent(new CustomEvent('preview-updated', { detail: { id, url, previewHash } }))
    })
  )
  // 空闲自动上锁必须在根组件托管：切到 /settings、/stats 也不会失效
  vault.startIdleWatch()
  window.addEventListener('keydown', onGlobalKeydown)
})
onUnmounted(() => {
  unloaded = true
  // 取消所有空闲调度：否则回调会在组件销毁后访问已释放的 store / DOM
  idleHandles.forEach(({ kind, id }) => {
    if (kind === 'idle') {
      if (typeof cancelIdleCallback === 'function') cancelIdleCallback(id)
    } else {
      clearTimeout(id)
    }
  })
  idleHandles.length = 0
  offs.forEach((f) => f && f())
  offs = []
  window.removeEventListener('keydown', onGlobalKeydown)
  vault.stopIdleWatch()
  jobs.dispose()
})
</script>
