# 书签管理器

一个纯本地运行、注重隐私与安全的桌面书签管理器（Windows）。基于 **Tauri 2 + Rust + SQLite** + Vue 3 + Vite + Tailwind CSS。

## 功能

- **自动校验失效**：批量检测书签状态（正常 / 跳转 / 异常 / 失效），并发校验、可按状态筛选。
- **服务器位置**：在线查询（ip-api）显示国家/省/市、ISP、ASN；可在设置中关闭联网查询。
- **自动获取官网图标**：按 `<link icon>` → `/favicon.ico` → Google S2 优先级抓取，失败回退首字母方块。
- **修改书签**：编辑标题/URL/描述/分类/标签/备注；改 URL 后自动重抓图标。
- **拖动分类**：把书签卡片拖到左侧分类即归类。
- **快速分类**：右键书签弹出分类网格，按数字键 1-9 快速归类。
- **自动分类**：域名规则库 + 关键词权重打分；手动分类过的书签默认受保护不被覆盖。
- **快照保存与恢复**：自动分类前自动保存全量快照；也可手动存档，随时一键恢复所有书签的分类状态。
- **导入 / 导出**：导入浏览器书签 HTML / JSON / CSV / Chrome 原生书签；导出 Chrome 可导入的 Netscape HTML、JSON、Markdown、带样式网页。
- **双击打开**：双击书签在浏览器打开，可在设置中配置默认浏览器（系统默认 / Chrome / Edge / Firefox / 自定义路径）。
- **账号密码存储**：Windows 下使用 DPAPI 加密（其它平台 AES-256-GCM），**密钥绑定当前账户**，文件被拷走无法解密。
- **Cookie 管理**：查看 / 显示 / 删除 / 清空，加密存储。
- **万级检索**：SQLite FTS5（trigram）支持中文子串与拼音首字母，万级书签毫秒级返回。
- **优美界面**：浅色/深色/跟随系统主题，玻璃拟态卡片，首屏骨架屏。

> 说明：网页预览渲染、网页截图、JS 插件沙箱、独立更新窗口依赖内置浏览器实例，
> 在纯 Tauri 架构下已降级（缓存读取与清理保留，生成动作返回明确提示）。

## 技术栈

| 层级 | 技术 |
|------|------|
| 渲染层框架 | Vue 3 + Vue Router + Pinia |
| 构建工具 | Vite 5 + @vitejs/plugin-vue |
| 桌面框架 | Tauri 2（Rust） |
| 数据持久化 | SQLite 3（rusqlite bundled，WAL + FTS5） |
| UI 样式 | Tailwind CSS 3 + 玻璃拟态 |
| 加密方案 | Windows DPAPI / 其它平台 AES-256-GCM |
| 网络能力 | reqwest（校验、favicon、Geo、WHOIS、更新检查） |

## 项目架构

### Rust 后端 (`src-tauri/src/`)

| 模块 | 职责 |
|------|------|
| `lib.rs` | Tauri Builder、命令注册、启动 |
| `state.rs` | 全局状态：数据库句柄、数据目录、HTTP 客户端、备份任务 |
| `paths.rs` | 数据目录解析（`datadir.txt` 指针 + 旧配置兼容） |
| `pinyin.rs` | GB2312 区间推导拼音首字母 |
| `db/` | SQLite DAL：书签、分类、标签、KV、快照、旧数据迁移 |
| `service/data.rs` | 书签/分类/设置/数据目录/快照通道 |
| `service/net.rs` | 链接校验、favicon、Geo、WHOIS、版本检查 |
| `service/classify.rs` | 自动分类引擎 |
| `service/io.rs` | 导入导出（对话框 + 解析） |
| `service/security.rs` | 凭证与 Cookie 加密存储 |
| `service/envs.rs` | 分类环境（跨表事务） |
| `service/backup.rs` | 备份与定时任务 |
| `service/system.rs` | 浏览器打开/探测、系统代理 |
| `service/media.rs` | 预览缓存管理（生成能力降级） |

接口契约、Schema 与 DAL 规范见 [docs/ARCHITECTURE-MIGRATION.md](docs/ARCHITECTURE-MIGRATION.md)。

### Vue 渲染层 (`src/`)

| 文件 | 职责 |
|------|------|
| `App.vue` | 根组件、全局通知、进度条 |
| `main.js` / `router.js` | 入口、路由、启动指标上报 |
| `utils/tauriApi.js` | `window.api.invoke / invokeTyped / on` 桥接 |
| `stores/bookmarks.js` | 书签 store（筛选、统计、批量操作、分层加载） |
| `stores/categories.js` | 分类 store（排序、增删改） |
| `stores/settings.js` | 设置 store（主题切换） |
| `stores/ui.js` | UI 缓存 store（favicon/preview dataUrl 缓存） |
| `components/` | 卡片、侧边栏、预览、编辑、分类/快照/凭证等组件 |
| `views/HomeView.vue` | 主视图（左右分栏、骨架屏） |
| `views/SettingsView.vue` | 设置页（主题、浏览器、缓存、GeoIP、自动校验） |

## 开发

```bash
npm install
npm run tauri:dev     # 启动 Tauri 开发模式（前端热更新 + Rust 增量编译）
```

## 打包为 Windows 可执行文件

```bash
npm run tauri:build   # 产物在 src-tauri/target/release/bundle/
```

## GeoLite2 离线库（可选）

1. 到 [MaxMind 官网](https://www.maxmind.com/en/geolite2/signup) 免费注册。
2. 下载 `GeoLite2-City.mmdb` / `GeoLite2-ASN.mmdb`。
3. 在「设置 → 服务器定位」中导入。

当前版本对 MMDB 仅做文件管理（导入 / 删除 / 信息展示），定位查询走在线兜底；
离线解析列在迁移路线图的后续阶段。

## 数据存储

所有数据保存在本地用户数据目录 `%APPDATA%/bookmark-manager/`（可在设置中切换）。

| 文件 | 内容 |
|------|------|
| `bookmarks.db` / `-wal` / `-shm` | SQLite 主库（书签、分类、标签、FTS、设置、快照、凭证密文） |
| `favicons/` | 网站图标 |
| `previews/` | 预览缓存（历史数据可读，生成能力已降级） |
| `screenshots/` | 截图缓存（历史数据可读） |
| `backups/` | 自动/手动备份 |
| `boot-metrics.json` | 最近一次端到端启动耗时 |
| `*.migrated-<ts>` | 旧 JSON 数据迁移后的备份 |

首次启动若发现旧的 `bookmarks.json` / `categories.json` / `settings.json`，
会自动导入 SQLite 并把原文件改名备份，绝不重复导入。

## 数据与隐私

- 所有数据保存在本地用户数据目录（设置页可一键打开）。
- 账号密码与 Cookie 使用系统级加密，绑定当前账户。
- 无后端服务、无遥测。
