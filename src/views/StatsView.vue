<template>
  <div class="h-full flex flex-col bg-theme">
    <div class="flex-1 overflow-y-auto p-6">
      <div class="max-w-4xl mx-auto space-y-6">
        <div class="flex items-center gap-3">
          <h2 class="text-lg font-semibold">📊 统计仪表盘</h2>
          <span class="text-xs px-2 py-0.5 rounded-full bg-[var(--surface-hover)] text-[var(--text-tertiary)]">
            {{ totalBookmarks }} 个书签
          </span>
        </div>

        <!-- 1. 分类分布 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-4">📁 分类分布</h3>
          <div class="space-y-2.5" v-if="categoryStats.length > 0">
            <div v-for="cat in categoryStats" :key="cat.id" class="flex items-center gap-3">
              <span class="w-24 text-sm truncate text-right text-[var(--text-secondary)]">{{ cat.icon }} {{ cat.name }}</span>
              <div class="flex-1 h-6 bg-[var(--surface-hover)] rounded-full overflow-hidden">
                <div class="h-full rounded-full transition-all duration-500" :style="{ width: cat.percent + '%', background: cat.color || 'var(--accent-500)' }"></div>
              </div>
              <span class="w-20 text-xs text-[var(--text-tertiary)] text-right">{{ cat.count }} ({{ cat.percent }}%)</span>
            </div>
          </div>
          <div v-else class="text-sm text-[var(--text-tertiary)] text-center py-4">暂无数据</div>
        </section>

        <!-- 2. 添加趋势 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-4">📈 添加趋势（最近 12 个月）</h3>
          <div v-if="monthlyTrend.length > 0" class="relative" style="height: 200px;">
            <svg :width="chartWidth" :height="200" class="w-full h-full" :viewBox="'0 0 ' + chartWidth + ' 200'">
              <!-- Y轴网格线 -->
              <line v-for="n in 5" :key="'grid-'+n" :x1="40" :y1="10 + (n-1)*45" :x2="chartWidth - 10" :y2="10 + (n-1)*45"
                    stroke="var(--stroke-subtle)" stroke-width="0.5" />
              <!-- Y轴标签 -->
              <text v-for="n in 5" :key="'label-'+n" :x="35" :y="14 + (n-1)*45" text-anchor="end" font-size="10" fill="var(--text-tertiary)">
                {{ Math.round(maxTrend - (n-1) * (maxTrend / 4)) }}
              </text>
              <!-- 折线 -->
              <polyline fill="none" stroke="var(--accent-500)" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"
                        :points="trendPoints" />
              <!-- 填充区域 -->
              <polygon :points="trendAreaPoints" fill="var(--accent-500)" opacity="0.1" />
              <!-- 数据点 + X轴标签 -->
              <g v-for="(pt, i) in monthlyTrend" :key="'pt-'+i">
                <title>{{ pt.label }}：{{ pt.count }} 个书签</title>
                <circle :cx="pt.x" :cy="pt.y" r="3.5" fill="var(--accent-500)" />
                <circle :cx="pt.x" :cy="pt.y" r="2" fill="var(--surface-base)" />
                <text :x="pt.x" :y="195" text-anchor="middle" font-size="10" fill="var(--text-tertiary)">{{ pt.label }}</text>
              </g>
            </svg>
          </div>
          <div v-else class="text-sm text-[var(--text-tertiary)] text-center py-4">暂无数据</div>
        </section>

        <!-- 4. 使用频率 TOP 10 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-4">🔥 使用频率 TOP 10</h3>
          <div class="space-y-2" v-if="topFrequent.length > 0">
            <div v-for="(item, idx) in topFrequent" :key="item.id" class="flex items-center gap-3">
              <span class="w-5 text-xs text-[var(--text-tertiary)] text-right font-mono">{{ idx + 1 }}</span>
              <span class="flex-1 text-sm truncate" :title="item.title">{{ item.title }}</span>
              <span class="text-xs text-[var(--text-tertiary)] w-16 text-right">{{ item.openCount }} 次</span>
              <div class="w-32 h-2 bg-[var(--surface-hover)] rounded-full overflow-hidden">
                <div class="h-full rounded-full transition-all duration-500" style="background: var(--accent-500)" :style="{ width: item.percent + '%' }"></div>
              </div>
            </div>
          </div>
          <div v-else class="text-sm text-[var(--text-tertiary)] text-center py-4">暂无使用记录</div>
        </section>

        <!-- 5. 书签健康状态 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-4">🩺 书签健康状态</h3>
          <!-- 本地服务 / 需代理 独立维度：与工作台侧栏口径一致，可点击跳转 -->
          <div class="grid grid-cols-2 gap-2.5 mb-4">
            <button
              type="button"
              class="rounded-lg p-3 text-left transition-transform hover:scale-[1.02]"
              style="background: var(--status-local-bg)"
              :disabled="localServiceCount === 0"
              title="查看本地 / 内网服务书签"
              @click="openCollectionView('local')"
            >
              <div class="text-xl font-semibold" style="color: var(--status-local)">{{ localServiceCount }}</div>
              <div class="text-[12px] text-[var(--text-secondary)]">本地服务（含未启动）</div>
            </button>
            <button
              type="button"
              class="rounded-lg p-3 text-left transition-transform hover:scale-[1.02]"
              style="background: var(--status-proxy-bg)"
              :disabled="proxyRequiredCount === 0"
              title="查看需要代理才能访问的书签"
              @click="openCollectionView('proxy')"
            >
              <div class="text-xl font-semibold" style="color: var(--status-proxy)">{{ proxyRequiredCount }}</div>
              <div class="text-[12px] text-[var(--text-secondary)]">需代理访问</div>
            </button>
          </div>
          <div v-if="totalBookmarks > 0" class="space-y-3">
            <div v-for="st in healthBars" :key="st.key" class="flex items-center gap-3">
              <span class="w-20 text-sm text-right text-[var(--text-secondary)]">{{ st.label }}</span>
              <div class="flex-1 h-8 bg-[var(--surface-hover)] rounded-lg overflow-hidden relative">
                <div class="h-full rounded-lg transition-all duration-500 flex items-center pl-3"
                     :style="{ width: st.percent + '%', background: st.color, minWidth: st.count > 0 ? '28px' : '0' }">
                  <span v-if="st.percent > 8" class="text-white text-xs font-medium">{{ st.count }}</span>
                </div>
                <span v-if="st.percent <= 8 && st.count > 0" class="absolute left-3 top-1/2 -translate-y-1/2 text-xs text-[var(--text-tertiary)]">{{ st.count }}</span>
              </div>
              <span class="w-16 text-xs text-[var(--text-tertiary)] text-right">{{ st.percent }}%</span>
            </div>
          </div>
          <div v-else class="text-sm text-[var(--text-tertiary)] text-center py-4">暂无数据</div>
        </section>

        <!-- 6. 站点类型分布 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-4">🧩 站点类型分布</h3>
          <div class="space-y-2.5" v-if="siteTypeStats.length > 0">
            <div v-for="item in siteTypeStats" :key="item.name" class="flex items-center gap-3">
              <span class="w-24 text-sm truncate text-right text-[var(--text-secondary)]">{{ item.name }}</span>
              <div class="flex-1 h-5 bg-[var(--surface-hover)] rounded-full overflow-hidden">
                <div class="h-full rounded-full transition-all duration-500" :style="{ width: item.percent + '%', background: 'var(--accent-sky)' }"></div>
              </div>
              <span class="w-20 text-xs text-[var(--text-tertiary)] text-right">{{ item.count }} ({{ item.percent }}%)</span>
            </div>
          </div>
          <div v-else class="text-sm text-[var(--text-tertiary)] text-center py-4">暂无数据</div>
        </section>

        <!-- 7. 站点安全概览 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-4">🛡️ 站点安全概览</h3>
          <div class="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
            <button
              type="button"
              class="rounded-lg p-3 bg-[var(--status-dead-bg)] text-left transition-transform hover:scale-[1.02]"
              :disabled="securityStats.danger === 0"
              title="查看高危风险链接"
              @click="openRiskyView()"
            >
              <div class="text-xl font-semibold text-[var(--status-dead)]">{{ securityStats.danger }}</div>
              <div class="text-[12px] text-[var(--text-secondary)]">高危风险</div>
            </button>
            <button
              type="button"
              class="rounded-lg p-3 bg-[var(--status-warn-bg)] text-left transition-transform hover:scale-[1.02]"
              :disabled="securityStats.caution === 0"
              title="查看疑似风险链接"
              @click="openRiskyView()"
            >
              <div class="text-xl font-semibold text-[var(--status-warn)]">{{ securityStats.caution }}</div>
              <div class="text-[12px] text-[var(--text-secondary)]">存在疑点</div>
            </button>
            <div class="rounded-lg p-3 bg-[var(--status-ok-bg)]">
              <div class="text-xl font-semibold text-[var(--status-ok)]">{{ securityStats.safe }}</div>
              <div class="text-[12px] text-[var(--text-secondary)]">安全站点</div>
            </div>
            <div class="rounded-lg p-3 bg-[var(--surface-subtle)]">
              <div class="text-xl font-semibold text-[var(--text-tertiary)]">{{ securityStats.trusted }}</div>
              <div class="text-[12px] text-[var(--text-secondary)]">已信任</div>
            </div>
          </div>
          <div v-if="securityStats.risky.length" class="mt-3 space-y-1.5">
            <button
              v-for="item in securityStats.risky"
              :key="item.bookmark.id"
              type="button"
              class="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 bg-[var(--surface-subtle)] text-left hover:bg-[var(--surface-hover)]"
              :title="item.model.summary || '查看该风险书签'"
              @click="openRiskyBookmark(item.bookmark.id)"
            >
              <span
                class="shrink-0 rounded-full px-1.5 py-0.5 text-[11px] font-semibold"
                :class="item.model.isDanger ? 'text-[var(--status-dead)] bg-[var(--status-dead-bg)]' : 'text-[var(--status-warn)] bg-[var(--status-warn-bg)]'"
              >{{ item.model.label }}</span>
              <span class="min-w-0 flex-1 truncate text-xs">{{ item.bookmark.title || item.bookmark.url }}</span>
              <span class="shrink-0 text-[11px] text-[var(--text-tertiary)]">{{ item.model.score }} 分</span>
            </button>
          </div>
          <p class="mt-3 text-[12px] text-[var(--text-tertiary)]">
            已检测 {{ securityStats.checked }} / {{ securityStats.total }} 条
            <template v-if="securityStats.lastChecked"> · 最近检测 {{ securityStats.lastCheckedLabel }}</template>
          </p>
        </section>

        <!-- 8. 服务器地区 TOP -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-4">🌍 服务器地区 TOP</h3>
          <div class="space-y-2.5" v-if="regionStats.length > 0">
            <div v-for="item in regionStats" :key="item.name" class="flex items-center gap-3">
              <span class="w-24 text-sm truncate text-right text-[var(--text-secondary)]">{{ item.name }}</span>
              <div class="flex-1 h-5 bg-[var(--surface-hover)] rounded-full overflow-hidden">
                <div class="h-full rounded-full transition-all duration-500" :style="{ width: item.percent + '%', background: 'var(--status-ok)' }"></div>
              </div>
              <span class="w-20 text-xs text-[var(--text-tertiary)] text-right">{{ item.count }} ({{ item.percent }}%)</span>
            </div>
          </div>
          <div v-else class="text-sm text-[var(--text-tertiary)] text-center py-4">暂无数据</div>
        </section>

      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, onMounted } from 'vue'
import { useRouter } from 'vue-router'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useSettingsStore } from '../stores/settings.js'
import { useWorkbenchStore } from '../stores/workbench.js'
import { normalizeCountry, securityModel } from '../utils/siteCard.js'

const bm = useBookmarksStore()
const cats = useCategoriesStore()
const settings = useSettingsStore()
const wb = useWorkbenchStore()
const router = useRouter()

/** 跳到「安全风险」智能视图；可选同时选中单条书签打开检视栏。 */
function openRiskyView(bookmarkId) {
  wb.setCollection('risky')
  if (bookmarkId) wb.selectOne(bookmarkId)
  router.push({ name: 'home' })
}

function openRiskyBookmark(bookmarkId) {
  // selectOne 已同时打开检视栏
  openRiskyView(bookmarkId)
}

/** 跳到指定智能视图（本地服务 / 需代理 / 失效异常），口径与工作台侧栏一致 */
function openCollectionView(collection) {
  wb.setCollection(collection)
  router.push({ name: 'home' })
}

/** 统计口径：排除回收站与已归档书签 */
const activeBookmarks = computed(() => bm.bookmarks.filter((b) => !b.recycled && !b.archived))

const totalBookmarks = computed(() => activeBookmarks.value.length)

onMounted(async () => {
  // 首屏缓存可能只有 60 条：统计页必须基于全量数据
  if (!bm.loaded || bm.bootstrapped) await bm.reload().catch(() => {})
  if (!cats.loaded) await cats.load().catch(() => {})
})

// 1. 分类分布
const categoryStats = computed(() => {  const all = activeBookmarks.value
  if (all.length === 0) return []
  const map = {}
  for (const b of all) {
    const catId = b.categoryId || 'unclassified'
    map[catId] = (map[catId] || 0) + 1
  }
  const result = Object.entries(map)
    .map(([id, count]) => {
      const cat = cats.byId[id]
      return {
        id, count,
        name: cat ? cat.name : '未分类',
        icon: cat ? cat.icon : '📁',
        color: cat ? cat.color : '#64748b',
        percent: ((count / all.length) * 100).toFixed(1)
      }
    })
    .sort((a, b) => b.count - a.count)
  return result
})

// 2. 状态分布（仅保留底部健康状态条形图，避免重复绘制）
const monthlyTrend = computed(() => {
  const all = activeBookmarks.value
  if (all.length === 0) return []

  const now = new Date()
  const months = []
  for (let i = 11; i >= 0; i--) {
    const d = new Date(now.getFullYear(), now.getMonth() - i, 1)
    const y = d.getFullYear()
    const m = d.getMonth()
    months.push({ y, m, label: (m + 1) + '月' })
  }

  const counts = new Array(12).fill(0)
  for (const b of all) {
    const t = b.addedAt || b.createdAt || 0
    if (!t) continue
    const d = new Date(t)
    for (let i = 0; i < 12; i++) {
      if (d.getFullYear() === months[i].y && d.getMonth() === months[i].m) {
        counts[i]++
        break
      }
    }
  }

  const maxVal = Math.max(...counts, 1)
  const chartW = 600
  const padLeft = 45
  const padRight = 15
  const padTop = 15
  const padBottom = 25
  const plotW = chartW - padLeft - padRight
  const plotH = 200 - padTop - padBottom

  return months.map((m, i) => ({
    label: m.label,
    count: counts[i],
    x: padLeft + (i / 11) * plotW,
    y: padTop + plotH - (counts[i] / maxVal) * plotH
  }))
})

const maxTrend = computed(() => {
  if (monthlyTrend.value.length === 0) return 0
  return Math.max(...monthlyTrend.value.map(m => m.count), 1)
})

const chartWidth = 600

const trendPoints = computed(() => {
  return monthlyTrend.value.map(p => `${p.x},${p.y}`).join(' ')
})

const trendAreaPoints = computed(() => {
  const pts = monthlyTrend.value
  if (pts.length === 0) return ''
  const first = pts[0]
  const last = pts[pts.length - 1]
  const bottom = 200 - 25 // padBottom
  return `${first.x},${bottom} ` + pts.map(p => `${p.x},${p.y}`).join(' ') + ` ${last.x},${bottom}`
})

// 书签健康状态条形图
const HEALTH_COLORS = {
  ok: '#22c55e',
  local_ok: '#0f766e',
  local_offline: '#64748b',
  proxy_required: '#6d4aff',
  dead: '#ef4444',
  warn: '#f59e0b',
  redirect: '#3b82f6',
  unknown: '#94a3b8'
}
const HEALTH_LABELS = {
  ok: '正常',
  local_ok: '本地运行',
  local_offline: '本地未启动',
  proxy_required: '需代理',
  dead: '失效',
  warn: '异常',
  redirect: '跳转',
  unknown: '未检测'
}
/** 固定顺序输出，保证每次打开统计页色块位置稳定 */
const HEALTH_ORDER = [
  'ok',
  'local_ok',
  'local_offline',
  'proxy_required',
  'redirect',
  'warn',
  'dead',
  'unknown'
]
const healthBars = computed(() => {
  const all = activeBookmarks.value
  const total = all.length || 1
  const counts = {}
  for (const b of all) {
    const s = b.status || 'unknown'
    counts[s] = (counts[s] || 0) + 1
  }
  return HEALTH_ORDER.filter((key) => (counts[key] || 0) > 0).map((key) => {
    const count = counts[key] || 0
    return {
      key,
      count,
      label: HEALTH_LABELS[key] || key,
      color: HEALTH_COLORS[key] || '#94a3b8',
      percent: ((count / total) * 100).toFixed(1)
    }
  })
})

/** 本地服务 / 需代理 独立卡片：与工作台侧栏口径完全一致，可点击跳转 */
const localServiceCount = computed(
  () => activeBookmarks.value.filter((b) => ['local_ok', 'local_offline'].includes(b.status || '')).length
)
const proxyRequiredCount = computed(
  () => activeBookmarks.value.filter((b) => (b.status || '') === 'proxy_required').length
)

// 4. 使用频率 TOP 10
const topFrequent = computed(() => {
  const all = activeBookmarks.value
    .filter(b => (b.openCount || 0) > 0)
    .sort((a, b) => (b.openCount || 0) - (a.openCount || 0))
    .slice(0, 10)

  const maxOpen = all.length > 0 ? (all[0].openCount || 1) : 1
  return all.map(b => ({
    id: b.id,
    title: b.title || b.url,
    openCount: b.openCount || 0,
    percent: ((b.openCount || 0) / maxOpen * 100).toFixed(1)
  }))
})

/** 站点类型分布：来自全维巡检的 siteInfo.siteType */
const siteTypeStats = computed(() => {
  const all = activeBookmarks.value
  if (all.length === 0) return []
  const map = new Map()
  for (const b of all) {
    const type = String(b.siteInfo?.siteType || '').trim() || '未分类站点'
    map.set(type, (map.get(type) || 0) + 1)
  }
  return [...map.entries()]
    .map(([name, count]) => ({ name, count, percent: ((count / all.length) * 100).toFixed(1) }))
    .sort((a, b) => b.count - a.count)
    .slice(0, 8)
})

/** 站点安全概览：基于 securityModel 聚合，信任域名优先归入「已信任」 */
const securityStats = computed(() => {
  const all = activeBookmarks.value
  const trustedDomains = settings.settings?.security?.trustedDomains || []
  let danger = 0
  let caution = 0
  let safe = 0
  let trusted = 0
  let lastChecked = 0
  let checked = 0
  const risky = []
  for (const bookmark of all) {
    const model = securityModel(bookmark, trustedDomains)
    if (model.trusted) trusted += 1
    else if (model.effectiveLevel === 'danger') danger += 1
    else if (model.effectiveLevel === 'caution') caution += 1
    else if (model.effectiveLevel === 'safe') safe += 1
    // 只有真实分析过（有等级或有检测时间）才计入「已检测」；
    // 仅命中白名单但从未扫描的书签不能算已检测。
    if (model.level !== 'unknown' || model.checkedAt > 0) checked += 1
    if (model.isRisky) risky.push({ bookmark, model })
    if (model.checkedAt > lastChecked) lastChecked = model.checkedAt
  }
  // 高危优先，同级再按风险分降序：避免低分高危被高分疑点挤出 Top-5
  risky.sort((a, b) => {
    if (a.model.isDanger !== b.model.isDanger) return a.model.isDanger ? -1 : 1
    return b.model.score - a.model.score
  })
  return {
    danger,
    caution,
    safe,
    trusted,
    checked,
    total: all.length,
    risky: risky.slice(0, 5),
    lastChecked,
    lastCheckedLabel: lastChecked
      ? new Date(lastChecked).toLocaleString('zh-CN', { hour12: false })
      : ''
  }
})

/** 服务器地区 TOP：国家名统一中文化后聚合 */
const regionStats = computed(() => {
  const all = activeBookmarks.value
  if (all.length === 0) return []
  const map = new Map()
  let located = 0
  for (const b of all) {
    const geo = b.geo
    if (!geo || typeof geo !== 'object') continue
    const country = normalizeCountry(geo.country, geo.countryCode)
    if (!country) continue
    located += 1
    map.set(country, (map.get(country) || 0) + 1)
  }
  if (located === 0) return []
  return [...map.entries()]
    .map(([name, count]) => ({ name, count, percent: ((count / located) * 100).toFixed(1) }))
    .sort((a, b) => b.count - a.count)
    .slice(0, 8)
})
</script>