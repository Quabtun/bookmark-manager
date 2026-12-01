<template>
  <Teleport to="body">
    <Transition name="wb-pop" appear>
      <div v-if="visible" ref="cardEl" class="wb-hover-card" :style="positionStyle">
      <div class="wb-hover-card__cover" :style="coverStyle">
        <img
          v-if="coverUrl"
          :src="coverUrl"
          alt=""
          draggable="false"
          :data-fit="coverFit"
          :data-loaded="coverLoaded"
          @load="onCoverLoad"
          @error="onCoverError"
        />
        <div v-else class="wb-hover-card__nameplate" :style="nameplateStyle">
          <div class="wb-hover-card__site-head">
            <BookmarkFavicon :bookmark="bookmark" :size="26" />
            <span class="wb-hover-card__site-name">{{ card.siteName }}</span>
            <span v-if="card.siteType" class="wb-hover-card__site-type">{{ card.siteType }}</span>
          </div>
          <p v-if="card.summary" class="wb-hover-card__site-summary">{{ card.summary }}</p>
          <span v-if="card.badge" class="wb-hover-card__site-tech">{{ card.badge }}</span>
        </div>
        <span class="wb-hover-card__badge" :data-status="bookmark.status || 'unknown'">
          {{ statusLabel }}
        </span>
      </div>
      <div class="wb-hover-card__body">
        <div class="wb-hover-card__title">{{ bookmark.title || bookmark.url }}</div>
        <div class="wb-hover-card__domain">{{ domain }}</div>
        <p v-if="description" class="wb-hover-card__desc">{{ description }}</p>
        <div class="wb-hover-card__meta">
          <span
            v-if="card.security.isRisky"
            class="wb-hover-card__security"
            :data-level="card.security.effectiveLevel"
            :title="card.security.summary"
          >
            <FluentIcon name="shield" :size="11" />
            {{ card.security.label }}
          </span>
          <span v-if="bookmark.domainChanged || bookmark.redirected" class="wb-hover-card__flag">
            {{ bookmark.domainChanged ? '官方新址' : '已跳转' }}
          </span>
          <span v-if="geoLabel" class="wb-hover-card__geo">{{ geoLabel }}</span>
          <span v-if="bookmark.readStatus === 'reading'" class="wb-hover-card__geo">稍后阅读</span>
        </div>
      </div>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import BookmarkFavicon from './BookmarkFavicon.vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useUiStore } from '../../stores/ui.js'
import { useSettingsStore } from '../../stores/settings.js'
import { siteCardModel, statusDisplayOf } from '../../utils/siteCard.js'

const props = defineProps({
  bookmark: { type: Object, default: () => ({}) },
  x: { type: Number, default: 0 },
  y: { type: Number, default: 0 },
  /** 由父级控制显示：v-if 必须在 Transition 内部，退场动画才不会被组件卸载打断 */
  visible: { type: Boolean, default: true }
})

const ui = useUiStore()
const settings = useSettingsStore()
const cardEl = ref(null)
const cardHeight = ref(310)
const coverUrl = ref('')
const previewDescription = ref('')
const coverFit = ref('cover')
const coverLoaded = ref(false)

const domain = computed(() => {
  try {
    return new URL(props.bookmark.url).hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
})

const description = computed(() => props.bookmark.description || previewDescription.value || '')
const trustedDomains = computed(() => settings.settings.security?.trustedDomains || [])
const card = computed(() => siteCardModel(props.bookmark, trustedDomains.value))

const geoLabel = computed(() => card.value.geoLabel)

const nameplateStyle = computed(() => {
  const color = card.value.themeColor
  if (!color) return {}
  return {
    background: `linear-gradient(135deg, color-mix(in srgb, ${color} 24%, transparent), color-mix(in srgb, ${color} 8%, transparent))`,
    '--hover-accent': color
  }
})

/** 统一状态展示模型：与卡片 / 列表 / 表格 / 检视栏同源 */
const statusLabel = computed(() => statusDisplayOf(props.bookmark).label)

/** 光标旁定位，右下溢出时回弹到视口内（高度取实测值，不写死 310） */
const positionStyle = computed(() => {
  if (typeof window === 'undefined') return {}
  const width = 320
  const height = cardHeight.value || 310
  let left = props.x + 16
  let top = props.y + 16
  if (left + width > window.innerWidth - 12) left = Math.max(12, props.x - width - 16)
  if (top + height > window.innerHeight - 12) top = Math.max(12, window.innerHeight - height - 12)
  return { left: `${left}px`, top: `${top}px` }
})

/** 实测卡片高度，供视口底边钳制 */
function measureHeight() {
  const height = cardEl.value?.offsetHeight
  if (height) cardHeight.value = height
}

watch(
  () => [props.visible, props.x, props.y, props.bookmark?.url, props.bookmark?.previewHash, coverUrl.value],
  async () => {
    if (!props.visible) return
    await nextTick()
    measureHeight()
  },
  { immediate: true }
)

const coverStyle = computed(() => {
  let hue = 0
  for (const ch of domain.value) hue = (hue * 31 + ch.charCodeAt(0)) % 360
  return {
    '--hover-hue': hue,
    '--hover-hue-2': (hue + 42) % 360
  }
})

async function loadPreview() {
  coverUrl.value = ''
  previewDescription.value = ''
  coverFit.value = 'cover'
  coverLoaded.value = false
  const url = props.bookmark.url
  if (!url) return
  try {
    const entry = await ui.getPreview(url)
    // 过时守卫：悬停快速划过多行时，先发出的请求结果不能盖掉当前卡片
    if (props.bookmark.url !== url) return
    if (entry?.imageDataUrl) coverUrl.value = entry.imageDataUrl
    if (entry?.preview?.description) previewDescription.value = entry.preview.description
    if (!entry?.preview) {
      ui.ensurePreview(url, { bookmarkId: props.bookmark.id, priority: 20 })
    }
  } catch {
    /* 无预览时使用渐变 + favicon */
  }
  await nextTick()
  measureHeight()
}

watch(
  () => [props.bookmark.url, props.bookmark.previewHash],
  loadPreview,
  { immediate: true }
)

function onPreviewUpdated(event) {
  if (event?.detail?.url === props.bookmark.url) loadPreview()
}

function onCoverLoad(event) {
  const img = event?.target
  if (!img) return
  coverLoaded.value = true
  const width = Number(img.naturalWidth) || 0
  const height = Number(img.naturalHeight) || 0
  if (props.bookmark.siteInfo?.imageFit === 'contain') {
    coverFit.value = 'contain'
    return
  }
  if (!width || !height) return
  coverFit.value = width <= 256 || width / height < 1.25 ? 'contain' : 'cover'
}

function onCoverError() {
  coverUrl.value = ''
}

onMounted(() => window.addEventListener('preview-updated', onPreviewUpdated))
onUnmounted(() => window.removeEventListener('preview-updated', onPreviewUpdated))
</script>

<style scoped>
.wb-hover-card {
  position: fixed;
  z-index: var(--z-hover);
  width: 320px;
  overflow: hidden;
  border: 1px solid var(--stroke-subtle);
  border-radius: 12px;
  background: var(--acrylic);
  backdrop-filter: var(--acrylic-blur);
  -webkit-backdrop-filter: var(--acrylic-blur);
  box-shadow: var(--shadow-flyout);
  pointer-events: none;
}

.wb-hover-card__cover {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  height: 132px;
  background: linear-gradient(
    135deg,
    hsl(var(--hover-hue, 220) 46% 86%),
    hsl(var(--hover-hue-2, 260) 42% 78%)
  );
}

.wb-hover-card__cover img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  opacity: 0;
  transition: opacity var(--dur-base) var(--ease-standard);
}

.wb-hover-card__cover img[data-loaded="true"] {
  opacity: 1;
}

.wb-hover-card__cover img[data-fit="contain"] {
  object-fit: contain;
  padding: 12px;
}

.wb-hover-card__nameplate {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 5px;
  padding: 14px 12px 10px;
  background: linear-gradient(
    135deg,
    hsl(var(--hover-hue, 220) 50% 90% / 0.9),
    hsl(var(--hover-hue-2, 260) 46% 84% / 0.88)
  );
}

html.dark .wb-hover-card__nameplate {
  background: linear-gradient(
    135deg,
    hsl(var(--hover-hue, 220) 32% 26% / 0.94),
    hsl(var(--hover-hue-2, 260) 34% 19% / 0.92)
  );
}

.wb-hover-card__site-head {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}

.wb-hover-card__site-name {
  font-size: 12.5px;
  font-weight: 650;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-hover-card__site-type {
  flex: 0 0 auto;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--hover-accent, var(--accent-500)) 18%, transparent);
  color: color-mix(in srgb, var(--hover-accent, var(--accent-500)) 72%, var(--text-primary));
  font-size: 10px;
  line-height: 15px;
}

.wb-hover-card__site-summary {
  margin: 0;
  color: var(--text-secondary);
  font-size: 11.5px;
  line-height: 1.45;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.wb-hover-card__site-tech {
  align-self: flex-start;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--hover-accent, var(--accent-500)) 12%, transparent);
  color: var(--text-tertiary);
  font-size: 10px;
}

.wb-hover-card__badge {
  position: absolute;
  right: 8px;
  top: 8px;
  padding: 2px 7px;
  border-radius: 999px;
  background: rgba(15, 23, 42, 0.66);
  color: #fff;
  font-size: 11px;
}

.wb-hover-card__badge[data-status="ok"] { background: color-mix(in srgb, var(--status-ok) 82%, #000 18%); }
.wb-hover-card__badge[data-status="local_ok"] { background: color-mix(in srgb, var(--status-local) 82%, #000 18%); }
.wb-hover-card__badge[data-status="local_offline"] { background: color-mix(in srgb, var(--status-muted) 82%, #000 18%); }
.wb-hover-card__badge[data-status="proxy_required"] { background: color-mix(in srgb, var(--status-proxy) 82%, #000 18%); }
.wb-hover-card__badge[data-status="redirect"] { background: color-mix(in srgb, var(--status-warn) 82%, #000 18%); }
.wb-hover-card__badge[data-status="warn"] { background: color-mix(in srgb, var(--status-warn) 82%, #000 18%); }
.wb-hover-card__badge[data-status="dead"] { background: color-mix(in srgb, var(--status-dead) 82%, #000 18%); }

.wb-hover-card__body {
  padding: 10px 12px 12px;
}

.wb-hover-card__title {
  font-size: 13px;
  font-weight: 600;
  line-height: 1.4;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.wb-hover-card__domain {
  margin-top: 3px;
  color: var(--text-tertiary);
  font-size: 11px;
}

.wb-hover-card__desc {
  margin: 7px 0 0;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
  display: -webkit-box;
  -webkit-line-clamp: 3;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.wb-hover-card__meta {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 8px;
  flex-wrap: wrap;
}

.wb-hover-card__flag {
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-warn) 18%, transparent);
  color: var(--status-warn);
  font-size: 11px;
  font-weight: 600;
}

.wb-hover-card__security {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-warn) 16%, transparent);
  color: var(--status-warn);
  font-size: 11px;
  font-weight: 600;
}

.wb-hover-card__security[data-level="danger"] {
  background: color-mix(in srgb, var(--status-dead) 16%, transparent);
  color: var(--status-dead);
}

.wb-hover-card__geo {
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--surface-subtle);
  color: var(--text-tertiary);
  font-size: 11px;
}
</style>
