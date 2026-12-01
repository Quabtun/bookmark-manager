<template>
  <Transition name="wb-rise">
    <div v-if="job" class="jobbar" :data-hidden="jobs.hidden" :data-status="job.status">
      <div class="jobbar__line" :style="{ transform: `scaleX(${jobPercent / 100})` }"></div>

    <template v-if="!jobs.hidden">
      <div class="jobbar__main">
        <span class="jobbar__dot" :data-status="job.status"></span>
        <span class="jobbar__label">{{ jobs.labelOf(job.kind) }}</span>
        <span class="jobbar__status" :data-status="job.status">{{ statusLabel }}</span>
        <span class="jobbar__counts">
          {{ finishedCount }} / {{ job.total }}
          <template v-if="job.failed"> · 失败 {{ job.failed }}</template>
          <template v-if="job.skipped"> · 跳过 {{ job.skipped }}</template>
        </span>
        <span class="jobbar__percent">{{ jobPercent }}%</span>
        <!-- 多任务徽标：不必先展开日志抽屉就知道还有几个任务在跑 -->
        <button
          v-if="jobs.activeJobs.length > 1"
          class="jobbar__badge"
          :title="`共 ${jobs.activeJobs.length} 个任务，点击切换`"
          @click="toggleDrawer"
        >{{ jobs.activeJobs.length }} 个任务</button>
        <span v-if="currentDomain" class="jobbar__domain" :title="job.currentUrl">
          {{ currentDomain }}
        </span>

        <div class="jobbar__actions">
          <button v-if="job.status === 'running'" class="jobbar__btn" @click="jobs.pause(job.id)">暂停</button>
          <button
            v-else-if="job.status === 'paused'"
            class="jobbar__btn"
            :class="{ 'jobbar__btn--primary': job.kind === 'inspect' }"
            @click="jobs.resume(job.id)"
          >
            {{ job.kind === 'inspect' ? `继续巡检 (${finishedCount}/${job.total})` : '继续' }}
          </button>
          <button
            v-if="job.status === 'running' || job.status === 'paused' || job.status === 'pending'"
            class="jobbar__btn"
            @click="jobs.cancel(job.id)"
          >取消</button>
          <button class="jobbar__btn" @click="toggleDrawer">
            {{ jobs.expanded ? '收起日志' : '日志' }}
          </button>
          <button
            v-if="isFinished"
            class="jobbar__btn"
            title="清理已完成/已取消任务"
            @click="jobs.clearFinished()"
          >清理</button>
          <button class="jobbar__btn jobbar__btn--icon" title="隐藏状态栏" @click="jobs.hidden = true">
            <FluentIcon name="close" :size="11" />
          </button>
        </div>
      </div>

      <Transition name="wb-collapse">
        <div v-if="jobs.expanded" class="jobbar__drawer-wrap wb-collapse">
          <div class="jobbar__drawer">
        <div class="jobbar__drawer-head">
          <span>运行日志</span>
          <span class="jobbar__drawer-id">{{ job.id }}</span>
          <button class="jobbar__link" @click="jobs.expanded = false">收起</button>
        </div>

        <!-- 多任务快速切换 -->
        <div v-if="jobs.activeJobs.length > 1" class="jobbar__tabs">
          <span class="jobbar__tabs-label">任务 {{ jobs.activeJobs.length }}</span>
          <button
            v-for="item in jobs.activeJobs"
            :key="item.id"
            class="jobbar__tab"
            :data-on="item.id === job.id"
            :title="`${jobs.labelOf(item.kind)} · ${item.done || 0}/${item.total || 0}`"
            @click="selectedId = item.id"
          >
            {{ jobs.labelOf(item.kind) }} {{ Math.round(Number(item.percent) || 0) }}%
          </button>
        </div>

        <div ref="logEl" class="jobbar__logs">
          <div
            v-for="(line, index) in logs"
            :key="line.seq || index"
            class="jobbar__log"
            :data-level="line.level"
          >
            <span class="jobbar__ts">{{ formatTime(line.ts) }}</span>
            <span>{{ line.message }}</span>
          </div>
          <div v-if="!logs.length" class="jobbar__empty">
            {{ logsLoading ? '正在读取持久化日志…' : '暂无日志' }}
          </div>
        </div>
          </div>
        </div>
      </Transition>
    </template>

    <button v-else class="jobbar__restore" title="显示任务状态" @click="jobs.hidden = false"></button>
    </div>
  </Transition>
</template>

<script setup>
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import FluentIcon from './FluentIcon.vue'
import { useJobsStore } from '../../stores/jobs.js'
import { useSettingsStore } from '../../stores/settings.js'
import { jobPercentOf, runAutoResumeOnce } from '../../utils/jobStatus.js'

const jobs = useJobsStore()
const settings = useSettingsStore()
const logEl = ref(null)
const selectedId = ref('')
const logsLoading = ref(false)
const autoResumeState = { tried: false, enabled: true }

/** 优先展示用户手动切换的任务，否则展示主任务 */
const job = computed(() => {
  const active = jobs.activeJobs
  const picked = active.find((item) => item.id === selectedId.value)
  return picked || active[0] || jobs.jobs[0] || null
})

const logs = computed(() => (job.value ? jobs.logs[job.value.id] || [] : []))
const jobPercent = computed(() => jobPercentOf(job.value))
const finishedCount = computed(() => {
  if (!job.value) return 0
  return (job.value.done || 0) + (job.value.failed || 0) + (job.value.skipped || 0)
})
const isFinished = computed(() =>
  job.value ? ['completed', 'canceled', 'failed'].includes(job.value.status) : false
)

const currentDomain = computed(() => {
  const raw = String(job.value?.currentUrl || '').trim()
  if (!raw) return ''
  try {
    return new URL(raw).hostname.replace(/^www\./, '')
  } catch {
    return raw
  }
})

const STATUS_LABEL = {
  pending: '排队中',
  running: '运行中',
  paused: '已暂停',
  completed: '已完成',
  canceled: '已取消',
  failed: '失败'
}
const statusLabel = computed(() => STATUS_LABEL[job.value?.status] || job.value?.status || '')

function formatTime(ts) {
  if (!ts) return ''
  const date = new Date(ts)
  return date.toLocaleTimeString('zh-CN', { hour12: false })
}

/** 展开日志：内存为空时拉取持久化日志，避免重启后抽屉一片空白 */
async function loadLogsIfNeeded() {
  const current = job.value
  if (!current || logs.value.length) return
  logsLoading.value = true
  try {
    await jobs.ensureLogs(current.id)
  } finally {
    logsLoading.value = false
  }
}

function toggleDrawer() {
  jobs.expanded = !jobs.expanded
  if (jobs.expanded) loadLogsIfNeeded()
}

watch(
  () => logs.value.length,
  async () => {
    await nextTick()
    if (logEl.value) logEl.value.scrollTop = logEl.value.scrollHeight
  }
)

watch(
  () => (jobs.expanded ? job.value?.id : ''),
  (id) => {
    if (id) loadLogsIfNeeded()
  }
)

/** 新建任务必须抢到焦点：否则会被旧暂停任务的 selectedId 挡住，看起来「没反应」 */
watch(
  () => jobs.lastCreatedId,
  (id) => {
    if (!id) return
    selectedId.value = id
    jobs.hidden = false
  }
)

/** 启动后自动续跑上次中断的巡检（只尝试一次；用户手动暂停绝不会被撤销） */
function maybeAutoResume() {
  autoResumeState.enabled = settings.settings?.autoInspectOnStartup !== false
  runAutoResumeOnce(autoResumeState, jobs.jobs, (id) => {
    jobs.resume(id).then((result) => {
      if (result) {
        const done = (result.done || 0) + (result.failed || 0) + (result.skipped || 0)
        window.$toast?.(`已自动继续巡检 (${done}/${result.total || 0})`, 'info')
        jobs.expanded = false
      }
    })
  })
}

onMounted(async () => {
  // 必须先建好事件订阅再续跑：否则 resume 后的进度/完成事件无人接收
  await jobs.init().catch(() => {})
  if (!jobs.jobs.length) await jobs.load().catch(() => {})
  maybeAutoResume()
})
</script>
