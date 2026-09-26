/**
 * 自动分类（P1-02）：调用 classify:apply 并把结果批量写回，含快照保护。
 */
import { ref } from 'vue'
import { useConfirm } from './useConfirm.js'
import { useBookmarksStore } from '../stores/bookmarks.js'

export function useAutoCategorize() {
  const bm = useBookmarksStore()
  const confirmAction = useConfirm()

  /** 是否正在自动分类 */
  const running = ref(false)

  /** 应用内确认后执行；UI 是异步浮层，所以逻辑放在回调里而不是 await confirm() */
  function autoClassify() {
    confirmAction(
      '将自动分类所有书签。\n手动分类过的书签默认保留。\n系统会先自动保存一条快照，可随时恢复。\n\n继续？',
      run,
      { title: '自动分类', confirmText: '开始分类' }
    )
  }

  async function run() {
    running.value = true
    try {
      const result = await bm.applyAutoClassify({ protectManual: true })
      if (result && Array.isArray(result)) {
        window.$toast('自动分类完成（已自动保存快照）', 'success')
        await bm.load()
      }
    } catch (e) {
      window.$toast('自动分类异常: ' + (e.message || e), 'error')
      console.error('[autoClassify] 异常:', e)
    } finally {
      running.value = false
    }
  }

  return { autoClassify, running }
}
