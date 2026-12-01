/**
 * 文件夹树的前端纯函数工具：
 * - 每个环境独立的展开态 key；
 * - 关键字 / 拼音 / 首字母过滤；
 * - 删除文件夹时清理整棵子树的展开态；
 * - 新建/重命名弹窗的按钮文案。
 */

/** 常用分类字符 → 拼音音节（未知字符保留原字符，支持中英混合搜索）。 */
const PINYIN = {
  开: 'kai', 发: 'fa', 设: 'she', 计: 'ji', 学: 'xue', 习: 'xi', 工: 'gong', 具: 'ju',
  社: 'she', 交: 'jiao', 新: 'xin', 闻: 'wen', 购: 'gou', 物: 'wu', 娱: 'yu', 乐: 'le',
  其: 'qi', 他: 'ta', 前: 'qian', 端: 'duan', 后: 'hou', 书: 'shu', 签: 'qian', 文: 'wen',
  档: 'dang', 图: 'tu', 片: 'pian', 视: 'shi', 频: 'pin', 音: 'yin', 收: 'shou', 藏: 'cang',
  未: 'wei', 分: 'fen', 类: 'lei', 星: 'xing', 标: 'biao', 稍: 'shao', 读: 'du', 重: 'chong',
  复: 'fu', 失: 'shi', 效: 'xiao', 异: 'yi', 常: 'chang', 归: 'gui', 回: 'hui', 站: 'zhan',
  数: 'shu', 据: 'ju', 统: 'tong', 置: 'zhi', 隐: 'yin', 私: 'si', 保: 'bao', 险: 'xian',
  箱: 'xiang', 凭: 'ping', 证: 'zheng', 云: 'yun', 同: 'tong', 步: 'bu', 家: 'jia', 庭: 'ting',
  旅: 'lv', 行: 'xing', 财: 'cai', 务: 'wu', 健: 'jian', 康: 'kang', 摄: 'she', 影: 'ying',
  游: 'you', 戏: 'xi', 代: 'dai', 码: 'ma', 编: 'bian', 程: 'cheng', 框: 'kuang', 架: 'jia',
  接: 'jie', 口: 'kou', 库: 'ku', 运: 'yun', 维: 'wei', 产: 'chan', 品: 'pin', 营: 'ying',
  市: 'shi', 场: 'chang', 销: 'xiao', 售: 'shou', 素: 'su', 材: 'cai', 灵: 'ling', 感: 'gan',
  演: 'yan', 讲: 'jiang', 课: 'ke', 程: 'cheng', 试: 'shi', 卷: 'juan', 笔: 'bi', 记: 'ji',
  百: 'bai', 科: 'ke', 小: 'xiao', 说: 'shuo', 动: 'dong', 漫: 'man', 直: 'zhi', 播: 'bo',
  网: 'wang', 盘: 'pan', 转: 'zhuan', 换: 'huan', 下: 'xia', 载: 'zai', 生: 'sheng', 成: 'cheng',
  器: 'qi', 电: 'dian', 子: 'zi', 商: 'shang', 邮: 'you', 件: 'jian', 论: 'lun', 坛: 'tan',
  博: 'bo', 客: 'ke', 微: 'wei', 抖: 'dou', 快: 'kuai', 手: 'shou', 知: 'zhi', 乎: 'hu',
  度: 'du', 搜: 'sou', 索: 'suo', 引: 'yin', 擎: 'qing', 浏: 'liu', 览: 'lan', 插: 'cha',
  扩: 'kuo', 展: 'zhan', 主: 'zhu', 题: 'ti', 壁: 'bi', 纸: 'zhi', 桌: 'zhuo', 面: 'mian',
  系: 'xi', 安: 'an', 全: 'quan', 加: 'jia', 固: 'gu', 密: 'mi', 管: 'guan', 理: 'li',
  作: 'zuo', 区: 'qu', 环: 'huan', 境: 'jing', 默: 'mo', 认: 'ren', 空: 'kong', 白: 'bai',
  镜: 'jing', 像: 'xiang', 导: 'dao', 入: 'ru', 出: 'chu', 剪: 'jian', 贴: 'tie', 板: 'ban',
  链: 'lian', 类: 'lei', 资: 'zi', 源: 'yuan', 教: 'jiao', 育: 'yu', 医: 'yi', 疗: 'liao',
  旅: 'lv', 游: 'you', 食: 'shi', 品: 'pin', 餐: 'can', 饮: 'yin', 房: 'fang', 地: 'di'
}

/** 文本 → 拼音（仅覆盖常用字，未知字符原样保留）。 */
export function pinyinOf(text) {
  let out = ''
  for (const ch of String(text || '').toLowerCase()) {
    out += PINYIN[ch] || ch
  }
  return out
}

/** 文本 → 拼音首字母。 */
export function initialsOf(text) {
  let out = ''
  for (const ch of String(text || '').toLowerCase()) {
    const syllable = PINYIN[ch]
    out += syllable ? syllable[0] : ch
  }
  return out
}

/** 文件夹搜索：名称 / 拼音 / 首字母 / 预置标签任意命中。 */
export function matchesFolderQuery(node, query) {
  const q = String(query || '').trim().toLowerCase()
  if (!q) return true
  const name = String(node?.name || '')
  if (name.toLowerCase().includes(q)) return true
  if (pinyinOf(name).includes(q) || initialsOf(name).includes(q)) return true
  return (node?.tags || []).some((tag) => String(tag).toLowerCase().includes(q))
}

/**
 * 过滤文件夹树：命中节点及其祖先保留；返回需要自动展开的祖先集合。
 * @param {Array} nodes
 * @param {string} query
 * @returns {{nodes: Array, ancestorIds: Set<string>}}
 */
export function filterFolderTree(nodes, query) {
  const q = String(query || '').trim()
  if (!q) return { nodes: nodes || [], ancestorIds: new Set() }
  const ancestorIds = new Set()
  const walk = (list) => {
    const out = []
    for (const node of list || []) {
      const children = walk(node.children)
      const hit = matchesFolderQuery(node, q)
      if (!hit && children.length === 0) continue
      if (children.length > 0) ancestorIds.add(node.id)
      out.push({ ...node, children })
    }
    return out
  }
  return { nodes: walk(nodes), ancestorIds }
}

/** 超长子菜单（>12 项）过滤：分隔线与标题在搜索时隐藏。 */
export function filterSubmenuItems(children, query) {
  const q = String(query || '').trim()
  if (!q) return children || []
  return (children || []).filter((child) => {
    if (!child || child.type) return false
    const label = String(child.label || '').replace(/^[　\s]+/, '')
    return matchesFolderQuery({ name: label }, q)
  })
}

export function expandedFoldersKey(envId) {
  return `wb.expandedFolders.${envId || 'default'}`
}

export function defaultExpandedIds(categories) {
  return new Set((categories || []).filter((c) => !c.parentId).map((c) => c.id))
}

/** 从展开态集合中移除整棵被删除的子树。 */
export function removeExpandedSubtree(expanded, subtreeIds) {
  const next = new Set(expanded)
  for (const id of subtreeIds || []) next.delete(id)
  return next
}

/** 文件夹弹窗按钮文案：新建 = 创建，重命名 = 保存。 */
export function folderDialogConfirmText(mode) {
  return mode === 'rename' ? '保存' : '创建'
}
