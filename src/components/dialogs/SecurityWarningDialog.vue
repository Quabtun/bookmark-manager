<template>
  <div class="wb-security-dlg w-[560px] max-w-[94vw] glass rounded-xl shadow-glass p-5" :data-level="security.effectiveLevel">
    <header class="wb-security-dlg__head">
      <span class="wb-security-dlg__icon" :data-level="security.effectiveLevel">
        <FluentIcon name="shield" :size="18" />
      </span>
      <div class="min-w-0 flex-1">
        <h3 class="wb-security-dlg__title">安全风险提示</h3>
        <p class="wb-security-dlg__domain">{{ domain }} · {{ security.label }}<span v-if="security.score"> · 风险分 {{ security.score }}</span></p>
      </div>
      <button class="wb-icon-btn" title="取消访问" @click="$emit('cancel')">
        <FluentIcon name="close" :size="14" />
      </button>
    </header>

    <p class="wb-security-dlg__summary">{{ security.summary || '该链接命中了安全风险规则。' }}</p>

    <div v-if="security.feedsMatched.length || security.cloudMatched.length" class="wb-security-dlg__sources">
      <span v-for="name in security.feedsMatched" :key="'f-' + name" class="wb-security-dlg__source">{{ name }}</span>
      <span v-for="name in security.cloudMatched" :key="'c-' + name" class="wb-security-dlg__source wb-security-dlg__source--cloud">{{ name }}</span>
    </div>

    <ul v-if="security.signals.length" class="wb-security-dlg__signals">
      <li v-for="(signal, index) in visibleSignals" :key="signal.code || index" class="wb-security-dlg__signal">
        <span class="wb-security-dlg__severity" :data-severity="signal.severity">{{ severityLabel(signal.severity) }}</span>
        <div class="min-w-0">
          <div class="wb-security-dlg__signal-title">{{ signal.title }}</div>
          <p v-if="signal.detail && signal.detail !== signal.title" class="wb-security-dlg__signal-detail">{{ signal.detail }}</p>
        </div>
      </li>
    </ul>
    <p v-if="security.signals.length > visibleSignals.length" class="wb-security-dlg__more">
      另有 {{ security.signals.length - visibleSignals.length }} 条信号，可在右侧检视栏查看完整报告。
    </p>

    <p class="wb-security-dlg__hint">
      该地址可能试图窃取账号、投放恶意文件或诱导危险操作。书签管理器只在你确认后才会调用外部浏览器打开。
    </p>

    <footer class="wb-security-dlg__foot">
      <button ref="safeBtn" class="btn-primary text-xs" @click="$emit('cancel')">安全返回（推荐）</button>
      <button class="btn text-xs" @click="$emit('confirm', { trustDomain: true })">信任此站并打开</button>
      <button class="btn-ghost wb-security-dlg__risk text-xs" @click="$emit('confirm', { trustDomain: false })">
        仍要风险访问（仅本次）
      </button>
    </footer>
  </div>
</template>

<script setup>
import { computed, onMounted, ref } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'

const props = defineProps({
  bookmark: { type: Object, default: () => ({}) },
  security: { type: Object, required: true }
})
defineEmits(['confirm', 'cancel'])

const safeBtn = ref(null)
// 安全动作必须是默认焦点：防止回车 / 连点误走「信任高危站点」
onMounted(() => safeBtn.value?.focus?.())

const visibleSignals = computed(() => (props.security.signals || []).slice(0, 4))

const domain = computed(() => {
  try {
    return new URL(props.bookmark?.url || '').hostname.replace(/^www\./, '')
  } catch {
    return props.bookmark?.url || ''
  }
})

const SEVERITY = { critical: '高危', high: '高风险', medium: '中风险', low: '提示' }
function severityLabel(value) {
  return SEVERITY[value] || '风险'
}
</script>

<style scoped>
.wb-security-dlg {
  border: 1px solid color-mix(in srgb, var(--status-dead) 34%, var(--stroke-subtle));
  background: var(--acrylic);
  backdrop-filter: var(--acrylic-blur);
  -webkit-backdrop-filter: var(--acrylic-blur);
}
.wb-security-dlg[data-level="caution"] {
  border-color: color-mix(in srgb, var(--status-warn) 40%, var(--stroke-subtle));
}
.wb-security-dlg__head {
  display: flex;
  align-items: flex-start;
  gap: 10px;
}
.wb-security-dlg__icon {
  width: 34px;
  height: 34px;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: 10px;
  color: var(--status-dead);
  background: color-mix(in srgb, var(--status-dead) 14%, transparent);
}
.wb-security-dlg__icon[data-level="caution"] {
  color: var(--status-warn);
  background: color-mix(in srgb, var(--status-warn) 16%, transparent);
}
.wb-security-dlg__title {
  margin: 0;
  font-size: 14px;
  font-weight: 650;
  color: var(--text-primary);
}
.wb-security-dlg__domain {
  margin: 2px 0 0;
  font-family: var(--font-mono);
  font-size: 11.5px;
  color: var(--text-tertiary);
}
.wb-security-dlg__summary {
  margin: 12px 0 0;
  padding: 9px 11px;
  border-radius: 9px;
  background: var(--surface-subtle);
  color: var(--text-primary);
  font-size: 12.5px;
  line-height: 1.55;
}
.wb-security-dlg__sources {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
  margin-top: 9px;
}
.wb-security-dlg__source {
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-dead) 12%, transparent);
  color: var(--status-dead);
  font-size: 11px;
}
.wb-security-dlg__source--cloud {
  background: color-mix(in srgb, var(--accent-sky) 14%, transparent);
  color: var(--accent-sky);
}
.wb-security-dlg__signals {
  list-style: none;
  margin: 10px 0 0;
  padding: 0;
  max-height: 210px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.wb-security-dlg__signal {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 6px 8px;
  border-radius: 8px;
  background: var(--surface-subtle);
}
.wb-security-dlg__severity {
  flex: 0 0 auto;
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 10.5px;
  color: var(--text-secondary);
  background: var(--surface-hover);
}
.wb-security-dlg__severity[data-severity="critical"] {
  color: var(--status-dead);
  background: color-mix(in srgb, var(--status-dead) 14%, transparent);
}
.wb-security-dlg__severity[data-severity="high"] {
  color: var(--status-warn);
  background: color-mix(in srgb, var(--status-warn) 14%, transparent);
}
.wb-security-dlg__signal-title {
  font-size: 12px;
  color: var(--text-primary);
  line-height: 1.45;
  word-break: break-word;
}
.wb-security-dlg__signal-detail {
  margin: 2px 0 0;
  font-size: 11px;
  color: var(--text-tertiary);
  line-height: 1.45;
  word-break: break-word;
}
.wb-security-dlg__more {
  margin: 7px 0 0;
  font-size: 11px;
  color: var(--text-tertiary);
}
.wb-security-dlg__hint {
  margin: 11px 0 0;
  font-size: 11.5px;
  line-height: 1.55;
  color: var(--text-tertiary);
}
.wb-security-dlg__foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 14px;
}
/* 风险动作弱化为危险幽灵按钮：视觉层级低于「安全返回」 */
.wb-security-dlg__risk {
  color: var(--status-dead);
  border-color: color-mix(in srgb, var(--status-dead) 32%, transparent);
}
.wb-security-dlg__risk:hover {
  background: var(--status-dead-bg);
}
</style>
