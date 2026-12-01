/**
 * 浮层栈（模块级单例）。
 *
 * 关键点：`stack` 定义在**模块作用域**而非 composable 函数体内，
 * 保证任意组件调用 `useOverlay()` 拿到的都是同一个栈。
 * 这是整个浮层方案能否工作的前提，请勿改为函数内声明。
 */
import { computed, ref } from 'vue'

/** @type {import('vue').Ref<Array<{id:number,name:string,props:Record<string,any>,closable:boolean}>>} */
const stack = ref([])

/** 自增 id，用于精确关闭 */
let seed = 0

/** @type {import('vue').ComputedRef<{id:number,name:string,props:Record<string,any>,closable:boolean}|null>} */
const top = computed(() => (stack.value.length > 0 ? stack.value[stack.value.length - 1] : null))

/**
 * 打开一个浮层。
 * @param {string} name  overlayRegistry 中注册的名字
 * @param {Object} props 传给目标组件的 props；约定以 onXxx 命名的函数作为回调（不需要事件总线）
 * @param {{closable?: boolean}} [opts] closable=false 表示不可被 ESC / 遮罩点击关闭
 * @returns {number} 本次打开的浮层 id
 */
function open(name, props = {}, opts = {}) {
  const id = ++seed
  const item = {
    id,
    name,
    props: { ...props },
    closable: opts.closable !== false
  }
  stack.value = [...stack.value, item]
  return id
}

/** 按 id 关闭 */
function close(id) {
  const next = stack.value.filter((item) => item.id !== id)
  if (next.length !== stack.value.length) stack.value = next
}

/** 关闭栈顶（ESC / 遮罩点击） */
function closeTop() {
  if (stack.value.length === 0) return
  const item = stack.value[stack.value.length - 1]
  if (item.closable === false) return
  close(item.id)
}

/** 按 name 关闭；存在多个同名浮层时关闭最上层那个 */
function closeByName(name) {
  for (let i = stack.value.length - 1; i >= 0; i -= 1) {
    if (stack.value[i].name === name) {
      close(stack.value[i].id)
      return
    }
  }
}

/** 是否打开了某个 name 的浮层 */
function isOpen(name) {
  return stack.value.some((item) => item.name === name)
}

/** 关闭全部（保留 closable=false 的浮层） */
function closeAll() {
  stack.value = stack.value.filter((item) => item.closable !== false)
}

/**
 * 动态切换某个浮层的可关闭性。
 * 导入向导等长任务在 busy 期间必须禁止 Esc / 遮罩关闭。
 * @param {number} id
 * @param {boolean} closable
 */
function setClosable(id, closable) {
  if (!id) return
  const next = stack.value.map((item) =>
    item.id === id ? { ...item, closable: closable !== false } : item
  )
  stack.value = next
}

export function useOverlay() {
  return { stack, top, open, close, closeTop, closeByName, isOpen, closeAll, setClosable }
}
