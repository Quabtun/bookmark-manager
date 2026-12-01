# 旧数据迁移 · 标准导入导出 · 冲突解决

> 对应实现：
> `src-tauri/src/db/legacy.rs`、`src-tauri/src/service/netscape.rs`、
> `service/importer.rs`、`service/archive.rs`、`service/io.rs`、
> 前端 `components/dialogs/ImportWizardDialog.vue` + `composables/useImportWizard.js`。

---

## 1. 旧数据一键迁移

### 1.1 触发与检测

应用启动时 `Db::open()` 完成建表后调用 `legacy::import_if_needed(db)`：

```text
检测 <dataDir>/ 下：
  categories.json
  bookmarks.json
  settings.json
  snapshots.json
  category-environments.json
```

存在 `<dataDir>/.sqlite-migrated` 时只补默认分类，不再重复导入。

### 1.2 迁移流程

```text
for each legacy file:
  1. read_json → 解析失败则跳过该文件（原文件保留，绝不删）
  2. 预处理：
     - categories：父分类缺失 → parentId 降级为 null，避免外键失败
     - bookmarks：categoryId / manualCategoryId / autoCategorySuggested
       指向不存在的分类 → 置空
  3. 写入：
     - 分类：categories::replace_all（单事务）
     - 书签：bookmarks::upsert_tx（单事务，逐条容错）
     - 设置：kv::set(SETTINGS_KEY)
     - 快照：snapshots 表
     - 分类环境：kv::set("category-environments")
  4. 成功后 backup_and_retire：
     a. 复制 <file> → <file>.bak（若不存在）
     b. 复制成功后才把原文件改名为 <file>.migrated-<ts>
     c. 复制失败 → 保留原文件，不删除任何数据
  5. 写入 kv("legacy:migrated", { at, dataDir, backup: "*.json.bak" })
```

### 1.3 数据完整性

| 用户数据 | 保留方式 |
| --- | --- |
| 书签 URL / 标题 / 描述 | 原样写入已知列 |
| 分类关联 | `category_id`，父分类缺失时降级为未分类 |
| 自定义备注 | `notes` 列（含 Markdown） |
| 置顶状态 | `pinned` |
| 标签 | `bookmark_tags` + FTS |
| 快照 | `snapshots` 表 |
| 设置 / 分类环境 | `kv` 表 |
| 未知字段 | `extra` JSON 列原样保留 |

**幂等性**：迁移完成后写 marker，重复启动不会重复导入；每个文件独立
`.bak` + `.migrated-*`，用户可随时回退。

**失败策略**：单个文件损坏只跳过该文件；数据库写事务失败时原文件不改名、
不写 marker，下次启动自动重试。

前端在首页挂载时调用 `legacy:status`，首次迁移显示一次提示：
「旧版数据已迁移到 SQLite，原文件已备份为 .bak」。

---

## 2. Netscape Bookmark HTML

### 2.1 解析模型

文件名：`src-tauri/src/service/netscape.rs`。

```text
frames: Vec<Option<String>>    # 目录栈；None = 根/透明容器
pending_folder: Option<String> # <H3> 读取到、尚未绑定 <DL> 的目录名
current_path = frames 中 Some(name) 拼接 " / "
```

状态转移：

| 输入 | 动作 |
| --- | --- |
| `<DL>` | `pending_folder.take()` 有值 → 入栈 `Some(name)` 并记录路径；否则入栈 `None` |
| `</DL>` | 出栈 |
| `<H3 …>name</H3>` | `pending_folder = decode(name)`（只看最近一个） |
| `<DT><A HREF="…">title</A>` | 以 `current_path` 为目录 emit 书签 |
| `<DD>text` | 追加为最近一条书签的 description（若为空） |
| `<!-- … -->` | 跳过 |
| `<HR>` / `<META>` / `<TITLE>` / `<H1>` | 忽略 |

容错：

- 标签大小写不敏感；属性可带引号/单引号/不带引号；
- 允许缺少 `</DL>`，文件结束自动收敛；
- 支持 `&amp; &lt; &gt; &quot; &apos; &#39; &nbsp; &#NNN; &#xHH;`；
- 只接受 `http://` / `https://`，其余协议跳过；
- 标题为空时回退为 URL。

解析结果：

```rust
ParsedBookmark { url, title, description, folder, tags, add_date }
ParseResult { bookmarks, folders }   // folders 含空文件夹路径
```

### 2.2 导出格式（Chrome 原生可导入）

```html
<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1700000000" LAST_MODIFIED="1700000000">开发</H3>
    <DL><p>
        <DT><A HREF="https://github.com/" ADD_DATE="1700000001" TAGS="代码,开源">GitHub</A>
        <DD>代码托管
        <DT><H3>前端</H3>
        <DL><p>
            <DT><A HREF="https://vuejs.org/" ADD_DATE="1700000002">Vue</A>
        </DL><p>
    </DL><p>
    <DT><A HREF="https://root.example/">根书签</A>
</DL><p>
```

- 目录递归、无限层级；先写当前目录书签，再写子目录；
- 根书签写在根 `<DL>`；
- `ADD_DATE` / `LAST_MODIFIED` 使用秒级时间戳；
- `TAGS` 为逗号分隔（Chrome 忽略，Firefox 可保留）；
- 所有文本与属性做 HTML 转义；
- 单元测试 `export_roundtrip_keeps_tree` 验证导出 → 再解析后树结构一致。

---

## 3. 导入冲突解决

### 3.1 计划生成（预览）

```text
parse(html | archive)
  → 归一化书签（url/title/description/tags/categoryId/addedAt）
  → 目录映射 CategoryBuilder（按 " / " 路径复用已有分类，缺失则新建）
  → 建立现有书签索引：
       by_key  = canonical_url → 书签
       by_host = host          → [书签]
  → 逐条检测：
       exact  : canonical_url 完全相同
       similar: 同 host 且 similarity ≥ 0.82
  → 返回 ImportPlan（不写库）
```

`canonical_url` 忽略：

- `http` / `https` 差异；
- `www.` 前缀；
- 末尾 `/`；
- `#fragment`；
- `utm_*` / `fbclid` / `gclid` / `ref` / `spm` 等跟踪参数；
- query 参数顺序。

相似度：

```text
title_sim = 1 - levenshtein(normalize(titleA), normalize(titleB)) / max_len
path_sim  = Jaccard(path 分段)
score     = max(title_sim * 0.7 + path_sim * 0.3, path_sim * 0.9)
```

只与同 host 的现有书签比较，避免 O(n²)。

### 3.2 策略

| 策略 | 行为 |
| --- | --- |
| `skip`（默认） | 冲突项不导入，保留现有数据 |
| `merge` | 合并到现有书签：标签并集、备注追加、描述仅补空、置顶 OR、分类仅在现有为空时补充；**不覆盖用户标题/URL** |
| `keep` | 冲突项作为新书签插入（自动生成新 id） |

`apply` 支持 `overrides: { incomingId: "skip"|"merge"|"keep" }` 做单条覆盖。

### 3.3 协议

| 通道 | 参数 | 返回 |
| --- | --- | --- |
| `io:previewImportHtml` | – | `ImportPreview`（含 token） |
| `io:previewImportJson` | – | `ImportPreview` |
| `io:pickArchive` | – | `{ canceled, path }` |
| `io:previewImportArchive` | `path, password` | `ImportPreview` |
| `io:applyImport` | `{ token, policy, overrides? }` | `{ imported, merged, skipped, categoriesCreated }` |
| `io:exportArchive` | `password` | `{ exported, path, bookmarks }` |
| `legacy:status` | – | 迁移报告或 `null` |

`ImportPreview`：

```json
{
  "token": "imp-…",
  "source": "html|json|archive",
  "total": 120,
  "newCount": 100,
  "exactCount": 15,
  "similarCount": 5,
  "categoryCount": 8,
  "conflicts": [
    {
      "incoming": { "title": "...", "url": "..." },
      "existing": { "id": "...", "title": "...", "url": "..." },
      "reason": "exact|similar",
      "score": 0.86
    }
  ],
  "conflictsTruncated": false
}
```

- 预览最多返回 80 条冲突，导入时处理全部；
- 会话只在内存保留 30 分钟、最多 5 个；
- 应用后 token 立即失效，避免重复导入。

### 3.4 UI 流程

```text
更多操作 → 导入浏览器书签 / JSON / 加密归档
  → 后端选择文件、解析、检测冲突
  → ImportWizardDialog：
      统计（总计/新增/精确重复/相似/新分类）
      策略单选（跳过 / 合并 / 保留）
      冲突列表（左：导入项，右：现有项）
  → 开始导入 → 结果面板（新增/合并/跳过/新分类）
  → 完成 → 关闭并刷新列表
```

加密归档导入：选择文件 → 密码输入（`type=password`）→ 解密 → 同一个向导。
加密归档导出：菜单 → 设置密码（≥6 位）→ 后端加密并写盘。

---

## 4. 加密 JSON 全量归档

外层容器（明文）：

```json
{
  "format": "bookmark-manager-archive",
  "version": 2,
  "kdf": { "name": "PBKDF2-HMAC-SHA256", "iterations": 210000, "salt": "base64" },
  "cipher": { "name": "AES-256-GCM", "iv": "base64" },
  "ciphertext": "base64",
  "meta": { "createdAt": 0, "bookmarks": 0, "categories": 0 }
}
```

- 密钥：PBKDF2-HMAC-SHA256，210000 次迭代，32 字节；
- 加密：AES-256-GCM，12 字节随机 nonce；
- 明文内容：`bookmarks`、`categories`、`settings`、`tags`、`exportedAt`、`version`；
- 密码错误或密文被篡改都会在 GCM 认证阶段失败（统一提示「密码错误或归档已损坏」）；
- 凭据 / Cookie 密文**不进入归档**，避免跨设备解密失败与敏感信息外泄。

---

## 5. 验证

- Rust 测试 **30 项通过**，其中：
  - `db::legacy::tests::migrates_and_creates_bak_files`：分类关联、备注、置顶保留，`.bak` 生成，原文件归档；
  - `netscape::tests::parses_nested_folders_and_metadata`：三层目录、实体、TAGS、DD 描述；
  - `netscape::tests::export_roundtrip_keeps_tree`：导出 → 解析树结构一致；
  - `importer::tests`：URL 归一化、相似度、精确/相似冲突、skip/merge/keep 三种策略；
  - `archive::tests`：加密解密往返、错误密码、篡改密文、短密码拒绝。
- 前端 44 项单测通过；`npm run build:tauri-fe` 通过。
- 浏览器实测：导入向导显示 12/9/2/1 与 3 条冲突；合并策略导入后结果面板显示
  「新增 9 · 合并 3 · 跳过 0」；密码输入框为 masked 且导出流程可触发。
