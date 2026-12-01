/**
 * 快捷键速查表（供 SettingsView / TopNavBar / App 的 F1 浮层展示）。
 *
 * 该文件只保留数据注册表；全局键盘分发已统一收敛到 HomeView（工作台）
 * 与 App.vue（F1），不再保留未挂载的通用 dispatcher。
 *
 * 必须与 HomeView 的 onKeydown 实现逐条一致，未实现的组合键不得写入。
 * @type {Array<{keys: string, label: string}>}
 */
export const SHORTCUT_REGISTRY = [
  { keys: 'Ctrl + N', label: '新建书签' },
  { keys: 'Ctrl + K / /', label: '聚焦顶部搜索框' },
  { keys: 'Ctrl + A', label: '全选当前视图的书签' },
  { keys: 'Ctrl + Z', label: '撤销上一步操作' },
  { keys: '↑ / ↓', label: '在卡片间移动焦点' },
  { keys: 'Space', label: '打开 / 收起详情面板' },
  { keys: 'Enter', label: '用系统浏览器打开当前书签' },
  { keys: 'R', label: '打开离线阅读器' },
  { keys: 'Delete', label: '归档选中书签（回收站中为永久删除）' },
  { keys: 'Shift + Delete', label: '移入回收站' },
  { keys: '1 ~ 9', label: '把当前书签归类到前 9 个分类' },
  { keys: 'Esc', label: '清空搜索 / 选区，收起详情面板' },
  { keys: 'F1', label: '打开本速查表' }
]
