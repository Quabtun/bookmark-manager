import { computed, onUnmounted, ref, watch } from 'vue'

/**
 * 纯函数虚拟窗口计算。
 *
 * 给定滚动位置与视口高度，返回需要渲染的行区间与上下占位块高度。
 * 抽成纯函数便于单元测试「10 万条也只渲染固定数量的行」这一不变量。
 *
 * @param {{scrollTop:number, viewportHeight:number, rowHeight:number, count:number, overscan?:number}} options
 */
export function computeVirtualRange({ scrollTop, viewportHeight, rowHeight, count, overscan = 6 }) {
  const total = Math.max(0, count)
  const totalHeight = total * rowHeight
  const start = Math.min(total, Math.max(0, Math.floor(scrollTop / rowHeight) - overscan))
  const visibleRows = Math.ceil(Math.max(0, viewportHeight) / rowHeight) + overscan * 2
  const end = Math.min(total, start + visibleRows)
  const offsetY = start * rowHeight
  const rendered = (end - start) * rowHeight
  return {
    start,
    end,
    offsetY,
    totalHeight,
    paddingBottom: Math.max(0, totalHeight - offsetY - rendered)
  }
}

/**
 * 固定行高虚拟滚动内核。
 *
 * 只渲染「视口 + overscan」范围内的行，其余用上下占位块撑开滚动高度。
 * 10 万条与 100 条走同一条代码路径，滚动时 DOM 节点数量保持常量级。
 *
 * @param {object} options
 * @param {import('vue').Ref<number>} options.count 总行数
 * @param {import('vue').Ref<number>|number} options.rowHeight 行高（含间距）
 * @param {number} [options.overscan=6] 视口外预渲染行数
 */
export function useVirtualList({ count, rowHeight, overscan = 6 }) {
  const scrollEl = ref(null)
  const scrollTop = ref(0)
  const viewportHeight = ref(600)
  const viewportWidth = ref(0)

  const heightOf = () => (typeof rowHeight === 'number' ? rowHeight : rowHeight.value)
  /** overscan 支持 number 或 Ref/Computed，布局切换时实时生效 */
  const overscanOf = () => {
    const value = typeof overscan === 'number' ? overscan : overscan?.value
    return Number.isFinite(Number(value)) ? Number(value) : 6
  }

  let observer = null
  watch(
    scrollEl,
    (el) => {
      if (observer) observer.disconnect()
      if (!el) return
      viewportHeight.value = el.clientHeight
      viewportWidth.value = el.clientWidth
      observer = new ResizeObserver((entries) => {
        for (const entry of entries) {
          // clientWidth / clientHeight 含内边距，与真实可用宽度一致（网格列数公式依赖它）
          viewportHeight.value = entry.target.clientHeight
          viewportWidth.value = entry.target.clientWidth
        }
      })
      observer.observe(el)
    },
    { immediate: true }
  )
  onUnmounted(() => observer && observer.disconnect())

  function onScroll(event) {
    scrollTop.value = event.target.scrollTop
  }

  const range = computed(() =>
    computeVirtualRange({
      scrollTop: scrollTop.value,
      viewportHeight: viewportHeight.value,
      rowHeight: heightOf(),
      count: count.value,
      overscan: overscanOf()
    })
  )

  const visibleIndices = computed(() => {
    const out = []
    for (let i = range.value.start; i < range.value.end; i += 1) out.push(i)
    return out
  })

  /** 把某一项滚动到视口内（键盘导航调用）。 */
  function scrollToIndex(index) {
    const el = scrollEl.value
    if (!el || index < 0) return
    const rowH = heightOf()
    const top = index * rowH
    if (top < el.scrollTop) {
      el.scrollTop = top
    } else if (top + rowH > el.scrollTop + el.clientHeight) {
      el.scrollTop = top + rowH - el.clientHeight
    }
  }

  return {
    scrollEl,
    onScroll,
    viewportWidth,
    visibleIndices,
    offsetY: computed(() => range.value.offsetY),
    totalHeight: computed(() => range.value.totalHeight),
    paddingBottom: computed(() => range.value.paddingBottom),
    scrollToIndex
  }
}
