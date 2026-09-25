# T05-b 设计论证：`bm:add` / `bm:update` / `bm:updateBatch` 的后台富化副作用归谁编排

> 版本：v1.0 ｜ 状态：待评审（仅论证，**不改任何现有代码**）
> 前置：T01–T04 已完成、T05-a（8 个纯写通道）进行中。本文是 `docs/PHASE2_DESIGN.md` §12 待决问题 Q2（第 633 行）的展开论证。
> 方法：所有结论均来自对当前仓库的逐行核对（下文的每条判断都带 `文件:行号`），未做任何推测性假设。

---

## 0. 结论（一句话）

> **选方案 D（= 方案 C 的工程化改良）：Rust 接管这三个通道的「写 + 返回」，写盘返回后 `tauri::async_runtime::spawn` 一个 fire-and-forget 任务回调侧车的新通道 `bm:enrich(id, url)`；富化的**实现**继续留在 Node（`favicon.js` / `screenshot.js` / `ipc.js` 里那段逻辑原样抽成一个函数），但富化的**落盘**从「load 全量 → 改 → save 全量」改为「`__BM_HOST__('store.patch')` 单条字段级更新」。
> 方案 A 不是被否掉，而是**被推迟到批 3**（favicon 抓取 Rust 化时）——那时 `call_sidecar('bm:enrich')` 换成 Rust 本地实现即可，前端与其他模块零感知，正好落在 `PHASE2_DESIGN.md:620` 预留的「批 3 关键预留」上。

三条决定性理由（详见 §2）：

1. **正确性**：Rust 侧目前**没有任何跨「读-改-写」的锁**（`store.rs:187-226` 的 `patch` 是 read_raw → 改 → set，三步之间锁是放开的），而 Node 侧的 `withDomainTx` 只在 Node 进程内生效（`store.js:165-182`）。T05-a 之后，Rust 原生写（`bm:delete` 等 8 条）与 Node 全量写（未迁移通道 + 富化回调）**已经在跨进程竞态**——这跟选 A/B/C 无关，是必须先补的地基（Step 1）。
2. **不能两边都做全量覆盖写**：任何让 Node 继续对已交接域做「load 全量 → save 全量」的方案（方案 B、朴素 C）都会保留这个跨进程丢失更新窗口。因此富化落盘**必须**走字段级 `store.patch`，而这恰好就是方案 D 的形态。
3. **方案 A 现在做要一次性引入 4 个新机制**（tokio `time`、`Bridge` 可克隆句柄、Rust 侧 `app.emit`、事件契约第二份实现），而 A 相对 D 的唯一收益是「批 5 少搬一次」——但那次搬迁在批 3 无论如何都要做。用今天的 4 个新机制换明天的 100 行搬迁，不划算。

---

## 1. 三个（实际四个）候选方案对比

| 维度 | **A** Rust 全编排（现设计默认，§12 Q2） | **B** 三通道永不搬（保守） | **C** 朴素拆分（Rust 写 → 回调 Node，Node 仍全量写） | **D（推荐）** Rust 写 → 回调 Node，Node 富化落盘走 `store.patch` |
|---|---|---|---|---|
| 落谁头上（Rust 新增） | `cmds.rs` 三个处理器 + spawn + `tokio::time::sleep` + `store.patch` 编排 + `app.emit` + `Bridge` 克隆句柄；`Cargo.toml` 加 tokio `time` | 0（三通道留在分发表外） | 三个写处理器 + spawn + `Bridge` 克隆句柄 | 三个写处理器 + spawn + `Bridge` 克隆句柄 |
| 落谁头上（Node 新增） | 0（但 `ipc.js:184-205/233-253/294-327` 三段逻辑在 Electron 路径仍存活 → **两份实现长期并存**） | 0 | 新增 `bm:enrich` 通道，抽出三段富化 | 新增 `bm:enrich` 通道，抽出三段富化，落盘改 `store.patch`（约 40 行） |
| 改动量（粗估） | Rust ~250 行 + 1 个 Cargo feature | ~0 | Rust ~150 + Node ~60 | Rust ~150 + Node ~90 |
| **正确性（跨进程丢更新）** | ✅ 写全在 Rust 一把域锁内 | ❌ Node 侧仍是全量覆盖写，与 Rust 原生 8 条写通道并发会丢 | ❌ 同 B，且更糟（写路径分裂到两侧） | ✅ 富化走 `store.patch`，落入 Rust 域锁 |
| **2 秒延迟** | 需 tokio `time`（当前未开，`cargo tree` 已验证）或 `spawn_blocking` + `thread::sleep` | 无需（Node `setTimeout`） | 无需 | 无需 |
| **事件契约** | Rust 侧第二份 `emit`，需与 `node-host.mjs:71` 帧形状对齐 | 零变化 | 零变化（Node `send()`） | 零变化（Node `send()`） |
| **对批 5 的影响** | ⬆️ 最好：批 3 只换 `call_sidecar` 一行（`PHASE2_DESIGN.md:620`） | ⬇️ 最差：批 5 时才第一次搬这三个通道 + 富化 | ➡️ 中 | ⬆️ 接近 A：批 3 把 `bm:enrich` 换成 Rust 本地实现 + Rust `emit` |
| **可测性（`cargo test`）** | ❌ 最差：`call_sidecar` 依赖 `Bridge`（含 `AppHandle`，`bridge.rs:49`），测试里无法构造；`emit` 无法断言 | ✅ 最好：现有 `qa_e2e::Host` 直接可问 | ➡️ 中 | ✅ 好：`bm:enrich` 是普通侧车通道，`host.ask('bm:enrich', …)` 可直接打；配合「预置 favicon 缓存文件」做到零网络确定性 |
| 回滚 | `BM_RUST_DOMAINS=none` | 天然 | 同 A | `BM_RUST_DOMAINS=none` |
| **结论** | 推迟到批 3（终态） | 否（不能修掉跨进程竞态） | 否 | **本期落地** |

---

## 2. 七个问题的逐条回答（每条附证据）

### Q1 正确性：Rust 侧异步富化会不会丢更新？与 `withDomainTx` 比谁的锁粒度更强？

**结论：按现状（`store.rs` 一行不改）实现方案 A，一定会丢更新；补上「域写锁」后，Rust 侧严格强于 Node 侧 `withDomainTx`。**

证据链：

1. **`Store` 目前没有跨「读-改-写」的临界区。** `Store::patch`（`src-tauri/src/store.rs:187-226`）的实现是：
   - `:197` `let mut current = self.read_raw(kind)?;` —— 内部 `lock(&self.paths)` 取锁、**读完即释放**（`store.rs:280-288`）；
   - `:198-223` 在**锁外**改内存里的 `current`；
   - `:224` `self.set(kind, current)?` —— 重新取 paths 锁写盘（`store.rs:166-176`），再取 cache 锁。
   两个并发 `patch` 完全可以「各读同一份快照 → 各改一条 → 后写的覆盖先写的」。这正是 `PHASE2_DESIGN.md:417` 那句「富化用 `store.patch`…更不容易丢更新」**在代码层面尚未兑现**的地方——`patch` 提供了字段级语义，但没有提供互斥。
2. **Node 侧有锁，但只在 Node 进程内。** `store.js:113-133` 的 `AsyncMutex` + `:165-182` 的 `withDomainTx` 把「load → mutate → await save」整段串行化；`ipc.js:187`、`:236`、`:298`、`:314` 的富化回调都套在 `withDomainTx('bookmarks', …)` 里。注释（`store.js:104-112`）也写明这是为「saveXxx 变 async 后出现的 yield 点」打的补丁。
3. **两个进程的锁互不可见——而且这个窗口今天已经存在。** T05-a 已把 `bm:delete` / `bm:save` / `bm:reorder` / `bm:removeDuplicates` 等 8 条写通道搬到 Rust 原生（`PHASE2_DESIGN.md:314`），它们走 `dispatch_store → Store::set`，**完全不经过 `withDomainTx`**。而 `bm:add`/`bm:update`/`bm:updateBatch` 以及富化回调仍在 Node 侧做全量覆盖写（`ipc.js:180`、`:230`、`:292`；富化 `:190`、`:201`、`:250`、`:307`、`:322`）。
   复现序列：Node 富化 `loadBookmarks()` 读到 996 条 → Rust `bm:delete` 落盘 995 条 → Node 富化 `saveBookmarks()` 把 996 条写回 → **被删的书签复活**。
   > 所以「保守」的方案 B 并不保守：它保留了 Node 侧对已交接域的全量覆盖写，跨进程竞态原地不动。
4. **补救（即 Step 1）**：给 `Store` 增加**按 Kind 的域写锁**，并把 `get/set/patch` 的「读-改-写」收敛到一个同步闭包 API（如 `mutate(kind, |raw| …)`：取锁 → `read_raw` → 闭包改 → `write_json` → 回填归一化缓存 → 放锁）。
   - 之所以能用 `std::sync::Mutex`：`store.rs:12-13` 的既定锁策略是「临界区内不得 `.await`」，而 `mutate` 全程同步（磁盘写在锁内），网络调用（`call_sidecar`）必须放在取锁之前——这与 `PHASE2_DESIGN.md:577` 约定 #6 完全一致。
   - 粒度对比：与 Node 的 `withDomainTx` **同粒度（按域）**，但**更强**——因为它同时覆盖「Rust 原生通道写」与「侧车 host RPC 写（`store.write` / `store.patch`，`cmds.rs:123-158`，运行在 `bridge.rs:402` 的读线程上）」两侧，而 `withDomainTx` 只能管 Node 一侧。
   - 死锁核查：临界区内无 `.await`、不反向等待读线程 → 无环；`set_data_dir`（`store.rs:229-239`）清缓存时走同一把锁即可。
5. **方案 A/D 的异步富化安全性**（补锁之后）：`call_sidecar`（`bridge.rs:57-77`）是 `async`，必须**在取域锁之前** await；拿到结果后再同步 `patch` → 单条字段级、锁内完成。两个富化任务各自改**不同 id 的不同字段**，即使交错也只可能互相覆盖对方尚未写入的字段（`favicon` / `screenshot` 互不重叠），且都在锁内串行 → **不丢更新**。
6. **注意 `patch` 的既有语义不要破坏**：`store.rs:183-186` 明确 `patch` 基于 `read_raw`（原样数据）而非归一化数据回写，并有专门测试守护（`store.rs:567-605` `patch_writes_raw_not_normalized`）。新增域锁时不能改成「读缓存 → 回写」，否则会把默认 `tags` / `autoCheckUpdate` 注入用户文件。

---

### Q2 事件时序：`tauriApi.js` 怎么收事件？Rust `app.emit` 与侧车事件帧格式是否一致？前端依赖「先返回值后事件」吗？

**结论：格式在「前端实际读取的字段」上一致（`{channel, payload}`）；前端不依赖严格顺序，但依赖「事件在落盘之后」；另外存在一个与方案无关的既有差异——Tauri 下事件会广播到所有窗口，而 Electron 只发主窗口。**

1. 前端唯一入口：`src/utils/tauriApi.js:101-112`，`listen('bm:event', e => { const { channel, payload } = e.payload || {} … })`。**只解构 `channel` 与 `payload`，不读 `type`。**
2. 侧车事件帧形状：`sidecar/node-host.mjs:71` `globalThis.__BM_EMIT__ = (channel, payload) => out({ type: 'event', channel, payload })` → Rust 读线程原样转发：`bridge.rs:391-393` `app.emit("bm:event", msg.clone())`。
3. Node 侧发送点：`ipc.js:1261-1268` 的 `send()` 走 `getMainWindow().webContents.send(...)`；在 Tauri 下被垫片映射成 `emit`（`sidecar/electron-shim.mjs:149` `send: (channel, payload) => emit(channel, payload)`）→ 同上第 2 条。
4. **因此 Rust 侧 emit 必须是 `app.emit("bm:event", {"channel": ch, "payload": p})`**（`PHASE2_DESIGN.md:582` 约定 #11）。要不要带 `type:'event'`？带了前端也不读；建议**不带**（与约定 #11 逐字一致），否则两份帧形状不一致，将来有人按 `type` 分流就会踩坑。
5. **顺序依赖**：唯一订阅方是 `src/App.vue:106-110`，它把事件转成 DOM `CustomEvent`；消费方 `src/components/BookmarkCard.vue:385-390` 按 `id` 匹配后 `bmStore.update(id,{favicon})` + `ui.clearFavicon()` + `loadFavicon()`。
   - 不要求「先收到返回值再收到事件」：卡片未挂载时事件自然被丢弃，图标本来就是按需从磁盘加载的。
   - **但要求「先落盘再发事件」**：`BookmarkCard.vue:388` 的 `loadFavicon()` 会去读磁盘文件，若事件早于 `patch` 落盘，会读到旧文件（表现为图标不刷新）。所以实现顺序必须是 `patch` 成功 → `emit`。
6. **既有偏差（非本批次引入，但 A 会加重）**：`send()` 只发主窗口（`ipc.js:1262` 注释明确说是为了「避免广播到锁屏/闪屏/预览窗口引发意外行为或数据泄露」），而 `app.emit` 广播到**所有** webview 窗口。`bridge.rs:392` 已经把所有侧车事件广播了 —— 这个差异在阶段一就已存在。方案 A 会新增两条（`bm:favicon-updated` / `bm:screenshot-updated`）也走广播；方案 D 不新增（仍由 Node `send()` 发出，只是经 Rust 转发）。若将来锁屏窗口需要隔离，应统一改 `app.emit_to(...)`，单独立项。

---

### Q3 2 秒延迟截图：Rust 侧怎么表达 `setTimeout(..., 2000)`？

**结论：当前 tokio 没有 `time` feature，但补它是「一行 Cargo、零新增 crate」；另外还有一条零依赖退路。而在推荐方案 D 里，Rust 根本不需要 sleep。**

1. 现状：`src-tauri/Cargo.toml:29` `tokio = { version = "1", features = ["sync"] }`；tauri 自己开的是 `rt / rt-multi-thread / sync / fs / io-util`（`tauri-2.11.6/Cargo.toml:240-247`）。我用 `cargo tree -e features -i tokio` 全图核对过：**没有任何 crate 打开 `time`**（只有 `rt` 命中），因此今天写 `tokio::time::sleep` 会编译失败。
2. 计时器可用性：tauri 的全局 runtime 由 `TokioRuntime::new()` 创建（`tauri-2.11.6/src/async_runtime.rs:223`），即 `Builder::new_multi_thread().enable_all().build()`；`enable_all()` 里的 `enable_time()` 是 `#[cfg(feature = "time")]` 门控的 —— 只要**统一后的 tokio 打开了 `time`**，这条路径就会启用计时器。而 `tokio-1.53.1/Cargo.toml:138` 显示 `time = []`，**不引入任何新依赖**。
   → 推荐写法（若走 A）：`Cargo.toml` 改成 `features = ["sync", "time"]`（一行），富化任务里 `tokio::time::sleep(Duration::from_secs(2)).await`。**落地前用一个 5 行 smoke 用例证明计时器不 panic。**
3. 零依赖退路：`tauri::async_runtime::spawn_blocking` 确实存在（`async_runtime.rs:290`），可在里面 `std::thread::sleep`。代价是每个富化占一个阻塞池线程 2 秒（批量导入 100 条 = 100 线程），不推荐，只作为 A 的兜底。
4. **方案 D 不需要 sleep**：`setTimeout(..., 2000)` 继续留在 Node 的 `bm:enrich` 里（`ipc.js:195`），Rust 只负责「spawn 一次 `call_sidecar('bm:enrich', [id, url])`」。
5. 附带收益：Node 侧可以用 `hostAvailable()`（`store.js:76-78`，即 `__BM_HOST__` 是否存在）判断自己跑在侧车里 —— 侧车里 `captureScreenshot` 必然失败（见 Q6），因此 **`bm:enrich` 应在非 Electron 环境直接跳过截图分支**，省掉每次新增书签白等的 3 秒（`screenshot.js:75` 的 `waitMs = 3000`）。

---

### Q4 `clearProxyCache()`：可接受吗？要不要补救？

**结论：影响远小于「不生效直到重启」——最坏是 30 秒过期；但仍建议用一个与 `bm:enrich` 同构的回调补掉，成本一行。**

1. 证据：`electron/main/http.js:11-13` 定义 `_proxyCache` 与 `PROXY_CACHE_TTL = 30000`；`:95-99` 的 `getProxyConfig()` 命中条件是「缓存非 null **且** `now - _proxyCacheTime < 30s`」；`:136-139` 的 `clearProxyCache()` 只是把 `_proxyCache = null; _proxyCacheTime = 0`。
   → 即使**不**调用它，陈旧代理配置最多存活 **30 秒**（不是「直到重启」）。这是可接受的行为变化，但会在「用户刚关掉代理就点校验/抓图标」时造成最多 30 秒的困惑。
2. 补救（推荐）：新增侧车通道 `settings:afterSave()`（实现就是 `clearProxyCache(); return true`），Rust 的 `settings:save` 落盘后 fire-and-forget 调它。
   - 与 `bm:enrich` 完全同构 → 一套机制（spawn + `call_sidecar`）解决两类副作用，不引入第二种模式。
   - 失败可忽略：`.catch` 掉即可（代理缓存只是加速，不影响正确性）。
   - 批 5 移除侧车后：Node 进程不存在 → 代理缓存也不存在 → 该调用自然消亡，无需清理代码。
3. 备选（不推荐）：`settings:save` 也不搬。理由不成立——`settings:save` 的写本身没有其它副作用（`ipc.js:1050-1056`），且 `settings` 域的接管对批 5 是必要的；为了一行 `clearProxyCache` 放弃一个域不划算。

---

### Q5 可测性：`qa_e2e.rs` 能覆盖「写盘 + 异步富化 + 事件」吗？富化依赖网络，怎么造确定性？

**结论：现有框架能覆盖 D 的绝大部分，覆盖不了 A 的核心（Rust→Node→Rust 这一段）；网络可以用「预置缓存文件」做到零请求确定性。**

1. 现有能力：`qa_e2e::Host`（`qa_e2e.rs:32-41`）拉起**真实侧车**，用 `req` 帧问通道（`qa_e2e.rs:83-119`，还有并发版 `ask_many` `:99-119`），并用**真实 Rust** `cmds::handle_host` 应答 `store.*`（`:280-292`）。这就是「Node 写 → Rust 落盘 → Node fs 读回」的可执行证据（`:414-539`）。
2. **A 覆盖不了的原因**：`call_sidecar` 是 `Bridge` 的方法（`bridge.rs:57-77`），而 `Bridge` 持有 `AppHandle`（`bridge.rs:49`）且**只在 `start_bridge` 里被 `app.manage()`**（`bridge.rs:322`）；`qa_e2e` 里没有任何路径能构造它，`bm_call`（`lib.rs:54-65`）也依赖 `State<Bridge>`。→ 方案 A 的「spawn → call_sidecar → patch → emit」在 `cargo test` 里**无法被执行、更无法断言 emit**。
3. **D 可以覆盖**：`bm:enrich` 是普通侧车通道，`host.ask('bm:enrich', [id, url])` 直接打；断言三件事即可：
   - 落盘：`dir/bookmarks.json` 里该 id 的 `favicon` 字段已更新；
   - **没有全量覆盖写**：`host.frames_named("store.write")` 为空、`store.patch` 有帧（`qa_e2e.rs:121-129` 已有 `frames_named` 工具，`:425-431` 已有同类断言）；
   - 事件：需给读线程补一个 `"event"` 分支 —— 当前 `qa_e2e.rs:255-305` 的 `_` 分支只按 `id` 分发，而事件帧**没有 `id`**（`node-host.mjs:71`），会被静默丢弃。加 3 行把它记进 `frames` 即可断言 `bm:favicon-updated`。
4. **零网络确定性（关键技巧）**：`fetchFavicon` 的第一件事是查缓存文件，`electron/main/favicon.js:43-46`：
   ```js
   const cachedPath = path.join(FAVICONS_DIR, hash + ext)   // hash = sha1(url).slice(0,16)
   if (fs.existsSync(cachedPath)) return hash + ext
   ```
   `FAVICONS_DIR = path.join(DATA_DIR, 'favicons')`（`store.js:13`），而 `DATA_DIR` 在测试里由 `BM_USER_DATA` 指向临时目录（`qa_e2e.rs:190`）。→ **测试里预先写一个 `<sha1(url)前16位>.png` 到临时 `favicons/` 目录，`fetchFavicon` 会零网络立即返回**，整条富化链完全确定。`captureScreenshot` 同理（`screenshot.js:37-40`，`IMAGES_DIR/previews/images`，`store.js:12`）。
5. 另两条退路（若不想用缓存技巧）：① 在测试内起一个本地 HTTP 服务（`qa_e2e.rs:193` 已在 bind `TcpListener`，`favicon.js` 走的是标准 `http.js`）；② 注入假 fetcher（要改 Node 代码，不推荐）。
6. 2 秒延迟：测试里直接等 2.5 秒即可（或让 `bm:enrich` 支持 `delayMs` 入参，测试传 0）。
7. 顺带：`qa_e2e.rs:788-796` 的 `concurrent_updates_all_persisted_owned_mode` 注释自称「目前是红的（只落盘 2/20）」。无论它当前是否已被 `withDomainTx` 修好，**Step 1 + Step 3 之后它应当稳定为 20/20**，正好作为本批次的验收哨兵；若仍是红的，说明域锁没生效，不得进入下一步。

---

### Q6 对批 5（移除侧车、84MB → ~10MB）的影响；`captureScreenshot` 现在在纯 Tauri 里是怎么跑的？

**结论：它现在根本跑不通——`BrowserWindow` 是空壳垫片，`capturePage()` 返回空 Buffer，`.toPNG()` 直接抛错。截图功能在 Tauri 下已经 100% 失败，与选 A/B/D 无关；它的真正实现属于批 3/5 的 WebviewWindow 工作。**

证据链：

1. `electron/main/screenshot.js:4` `import { BrowserWindow } from 'electron'`，`:44-57` `new BrowserWindow({...})`，`:78` `const image = await win.webContents.capturePage()`，`:82` `fs.writeFileSync(fullPath, image.toPNG())`。
2. Tauri 模式下这个 `electron` 是垫片：`sidecar/electron-shim.mjs:170-235`。其中
   - `:186` `loadURL() { return Promise.resolve() }` —— 什么都不加载；
   - `:156` `capturePage: () => Promise.resolve(Buffer.alloc(0))` —— 返回**空 Buffer**，不是 Electron 的 `NativeImage`。
3. → `image.toPNG()` 对 Buffer 不存在 → 抛 `TypeError` → 被 `screenshot.js:96-99` 的 catch 吞掉，返回 `{ok:false, error:'image.toPNG is not a function'}`。
   **所以在 Tauri 里每次 `bm:add` 都会在 2 秒后白等一个假窗口 3 秒（`screenshot.js:75` `waitMs=3000`）然后失败**，一次都不成功（除非命中 `:37-40` 的已有文件缓存）。
4. 对批 5 的含义：
   - 批 5 移除侧车后，**截图能力必须另起炉灶**：要么 Rust 侧用 `WebviewWindow` 承载隐藏窗口 + 前端 canvas 截图，要么引入第三方方案。`docs/TAURI_MIGRATION.md:129` 已把「`BrowserWindow` 垫片为空壳，阶段二用 `WebviewWindow` 实现」列为已知限制。
   - 方案 A 的优势（`PHASE2_DESIGN.md:620`）：批 3 只需把 `cmds.rs` 里对 `favicon:fetch` / `screenshot:capture` 的 `call_sidecar` 换成本地实现，前端与其它模块零感知。这一点成立，但**只省掉「编排」那约 100 行**；favicon 抓取本身（`favicon.js:36-85`，纯 Node `http.js` + `fs`）在批 3 无论如何要用 `reqwest` 重写一次。
   - 方案 D 的代价：批 3 时要把 `bm:enrich` 的实现从 Node 搬到 Rust，并额外把 `send()` 换成 `app.emit` —— 大约就是现在做 A 的工作量。**净差 ≈ 100 行，换来的是本批次少引入 4 个新机制、少一份事件契约实现、且富化链可测。**
   - 无论 A 还是 D，批 5 的**体积**收益（去掉 Node 运行时，`TAURI_MIGRATION.md:132` 记的是约 100MB 依赖树）不受影响——这三个通道是否 Rust 化不决定侧车能否移除，真正的门槛是 `env:*` / `plugin:*` / `updater:*` / `cred:*` / `cookie:*`（`PHASE2_DESIGN.md:622`）。
5. 附带建议（与方案选择正交）：`bm:enrich` 在侧车环境（非 Electron）里**直接跳过截图分支**，避免每次新增书签白等 3 秒；并在 `docs/TAURI_MIGRATION.md` 的已知限制里把「网页截图」单独列一条（目前只笼统写了多窗口/锁屏）。

---

### Q7 收敛性：推荐方案 + 理由 + 风险清单 + 每步验收

**推荐：方案 D（本期） + 方案 A（批 3 终态）。** 理由已在 §0/§1 给出，核心三条：① 先补 Rust 域写锁（这是 A/B/C/D 共同的地基，也是 T05-a 遗留的真实竞态）；② 富化实现留在 Node 只有一份，避免「Electron 路径 + Rust 路径」双实现漂移；③ 可测性与改动量显著优于 A。

风险清单（按严重度）：

| # | 风险 | 触发条件 | 缓解 |
|---|---|---|---|
| R1 | **其它 Node 侧全量写仍在跨进程竞态**（`io:import*`、`env:switch/mirror/delete`、`snap:restore`、`classify:apply`、`screenshot:capture` 处理器 `ipc.js:507-515` 等；清单见 `PHASE2_DESIGN.md:54-58`） | 这些通道与 Rust 原生写并发 | 本批次**不在范围内**，但应立 follow-up：让 Node 侧在 owned 域改用「域原语」host RPC（`store.itemUpsert` / `store.itemPatch` / `store.itemRemove` / `store.bulkPatch`），而不是 `store.write` 全量覆盖 |
| R2 | Rust 复刻 `bm:add` / `bm:update` 语义时出现**字段级分叉**（尤其 `readStatus: bookmark.readStatus \|\| undefined`（`ipc.js:173`）在 JSON 序列化后是「键缺失」而非 `null`；`bm:update` 的 22 项白名单 `ipc.js:112-118`；`_isManual` 触发 `manualCategoryId/manualSet`（`:226-229`）；`bm:updateBatch` 的 5000 上限 `:267`） | Step 3 | 用差分测试：同一输入分别喂 Rust `dispatch_store` 与真实侧车，逐字段深度比对（`qa_e2e.rs:365-395` 的 `first_diff` 已可用） |
| R3 | `Bridge` 需要可跨线程/可克隆的句柄才能 spawn（`bridge.rs:31-51` 的 `Bridge` 不可 Clone，字段里 `AppHandle` 可 Clone、`conn/req/seq/store` 都是 `Arc`） | Step 3 | 新增一个轻量 `EnrichCtx { conn: Arc<Mutex<TcpStream>>, req: Arc<…>, seq: Arc<AtomicU64>, app: AppHandle }`（全字段可 Clone），由 `Bridge` 提供 `enrich_ctx()`；**不要**改成 `Arc<Bridge>` 托管，避免动 `app.manage` 的既有取用方式 |
| R4 | 富化回调把侧车压垮（批量导入 100 条 → 100 个 `bm:enrich`） | `bm:updateBatch` | Rust 侧对同一个 URL 去重后再发；`call_sidecar` 失败只记日志（`bridge.rs:73-76` 已有超时/断连语义） |
| R5 | `store.patch` 返回 `owned:false`（域未接管）时富化落空 | 开关被改成部分接管 | `bm:enrich` 检测到 `owned:false` 时回退到现状的 `withDomainTx` 全量写（`store.js` 铁律 #2，`PHASE2_DESIGN.md:581`），语义与阶段一一致 |
| R6 | 事件广播面变大（Tauri `app.emit` 广播所有窗口 vs Electron 只发主窗口，`ipc.js:1262`） | 既有（阶段一已存在） | 方案 D 不新增广播事件；若将来锁屏窗口需要隔离，统一改 `emit_to`，单独立项 |
| R7 | 截图能力在 Tauri 下长期缺失（Q6） | 既有 | 列入批 3/5；本期先把「白等 3 秒」去掉 |

---

## 3. 分步实施清单（5 步，每步可独立验证、可回滚）

> 通用回滚：`BM_RUST_DOMAINS=none` 重启即回到阶段一行为（`PHASE2_DESIGN.md:18`、`:580`）。
> 通用门禁：每步结束 `cargo test` 全绿 + `npm run dev`（Electron）行为不变 + `node scripts/verify-phase2.mjs` 全绿。

### Step 1 — 给 `Store` 加域写锁（纯地基，行为不变）【P0】

- 文件：`src-tauri/src/store.rs`（改）
  - 新增按 `Kind` 的写锁；新增 `mutate(kind, f)`：取锁 → `read_raw` → `f(&mut raw)` → `write_json` → 缓存写 `normalize(raw)` → 放锁。
  - `set()` / `patch()` 改为走同一把锁（内部 `set_locked()`，避免 `patch` 调用 `set` 造成重入死锁）。
  - `set_data_dir` / `reset_data_dir` 清缓存时同样取锁。
- 验收：
  - 新增单测「20 个线程并发 `patch` 不同 id → 20 条全部落盘」；
  - 既有 `disk_roundtrip_is_lossless`（`store.rs:433`）、`patch_writes_raw_not_normalized`（`:567`）仍绿（**不得**改成读缓存回写）；
  - `BM_RUST_DOMAINS=none` 下行为不变。
- 回滚：只改 `store.rs` 内部实现，删掉即回退。

### Step 2 — 侧车新增 `bm:enrich` / `settings:afterSave`，富化落盘改 `store.patch`【P0】

- 文件：`electron/main/ipc.js`（改）、`electron/main/store.js`（如需暴露 patch 辅助）、`sidecar/`（无需改）
  - 把 `ipc.js:184-205`（add）、`:233-253`（update）、`:294-327`（updateBatch）三段富化**原样抽成一个函数** `enrichBookmark(id|null, url, { withScreenshot })`
    —— id 为空时按 url 匹配（对齐 `:300-307` / `:316-323` 的既有行为）；
  - 落盘：owned 时改走 `__BM_HOST__('store.patch', { kind:'bookmarks', id, patch })`（`cmds.rs:139-158` 已实现），`owned:false` 回退现状 `withDomainTx` 全量写；
  - 事件仍由 Node `send()` 发出，payload 形状一字不改（`ipc.js:192/203/241/252/309/325`）；
  - 非 Electron（侧车）环境跳过截图分支（Q5/Q6 结论）；
  - 新通道：`bm:enrich(id, url)`、`settings:afterSave()`（= `clearProxyCache(); return true`）。
- 验收：
  - `BM_RUST_DOMAINS=none`：bm:add 行为逐字不变（Electron 路径）。
  - owned：`node scripts/verify-phase2.mjs` 新增场景 —— 预置 favicon 缓存文件后 `host.ask('bm:enrich', …)`：① 该 id 的 `favicon` 落盘；② `store.write` 帧数为 0、`store.patch` 有帧；③ 收到 `bm:favicon-updated` 事件帧。
  - `settings:save` 后改代理 → 立即生效（不再等 30 秒）。
- 回滚：两个新通道 + 一处分支，删掉即回退；`ipc.js` 在 `BM_RUST_DOMAINS=none` 下走原分支。

### Step 3 — Rust 接管 `bm:add` / `bm:update` / `bm:updateBatch` 的写 + spawn 回调【P0 · 本批核心】

- 文件：`src-tauri/src/cmds.rs`（改）、`src-tauri/src/bridge.rs`（改：新增 `EnrichCtx`）、`src-tauri/src/lib.rs`（如需）
  - `dispatch_store`（`cmds.rs:50-75`）加三个分支，语义逐行复刻 `ipc.js:146-207` / `:209-256` / `:265-329`（**注意 R2**：`readStatus` 用「键缺失」而非 `null`）；
  - 「读-改-写」全部走 Step 1 的 `mutate`（单锁、无 await）；
  - 返回前 `tauri::async_runtime::spawn`（`dispatch` 已是同步但持有 `app: &AppHandle`，`cmds.rs:36`）→ `call_sidecar('bm:enrich', [id, url])`；失败只打日志。
- 验收：
  - 差分用例：Rust `dispatch_store('bm:add', …)` 的返回值与真实侧车 `bm:add` 逐字段深度相等（`qa_e2e.rs:365-395` 的 `first_diff`）；
  - **并发哨兵**：`qa_e2e.rs:792` `concurrent_updates_all_persisted_owned_mode` 必须 20/20（若仍 2/20，说明域锁没生效，不得继续）；
  - 门控矩阵：`none`/`bookmarks`/全部/`all` 四种开关下三通道的 `Routed` 结果符合预期（参照 `qa_e2e.rs:1065-1127` 的写法）；
  - 真实应用：`bm:add` 后图标在数秒内出现（不刷新页面）。
- 回滚：`BM_RUST_DOMAINS` 去掉 `bookmarks` 即回到侧车处理。

### Step 4 — Rust 接管 `settings:save` + 代理缓存回调【P1】

- 文件：`src-tauri/src/cmds.rs`（改）
  - 复刻 `ipc.js:1050-1056`；写入前强制 `settings.dataDir = 当前数据目录`（`PHASE2_DESIGN.md:334`）；
  - 落盘后 fire-and-forget `call_sidecar('settings:afterSave', [])`。
- 验收：`settings:save` → 磁盘 7 个未知键保留（`qa_e2e.rs:477-491` 已有同类断言）；改代理后 ≤1 秒生效（对照 Q4 的 30 秒 TTL）。
- 回滚：域开关去掉 `settings`。

### Step 5 — 验收脚本、文档与开关收敛【P1】

- 文件：`scripts/verify-phase2.mjs`（改：新增富化链场景）、`src-tauri/src/qa_e2e.rs`（改：读线程补 `"event"` 帧记录 + 2 条用例）、`docs/PHASE2_DESIGN.md`（改：§12 Q2 结论更新为「本期 D、批 3 收敛到 A」）、`docs/TAURI_MIGRATION.md`（改：已知限制补「网页截图」）
- 验收：`cargo test` 全绿、`node scripts/verify-phase2.mjs` 全绿、`npm run tauri:build` 产出安装包且真实数据读写正常、`npm run build`（Electron）仍可用。
- **开关收敛放到最后**：默认 `BM_RUST_DOMAINS` 由 `none` 切 `all` 只在本步做（`PHASE2_DESIGN.md:637`）。

---

## 4. 已知偏差与遗留风险（验收时必须一并签字）

1. **跨进程竞态只在「本批涉及的域写路径」上被修掉**（R1）。`io:import*`、`env:*`、`snap:restore`、`classify:apply`、`screenshot:capture`(`ipc.js:507-515`) 等仍在 Node 侧做全量覆盖写，与 Rust 原生写并发时仍可能丢更新。**建议列为批 2 的硬性前置**：为 Node 侧提供域原语（`store.itemUpsert/itemPatch/itemRemove/bulkPatch`），让 owned 域彻底告别全量写。
2. **网页截图在 Tauri 下不可用**（Q6）。`screenshot.js` 依赖 `BrowserWindow`，垫片里 `capturePage()` 返回空 Buffer（`electron-shim.mjs:156`）→ `image.toPNG()` 抛错（`screenshot.js:82`）。本期只去掉「白等 3 秒」，真正实现归入批 3/5（WebviewWindow）。
3. **事件广播面**：Tauri 下所有事件（含侧车事件）都会广播到全部 webview 窗口，而 Electron 只发主窗口（`ipc.js:1262`）。阶段一已存在，方案 D 不加重；如需隔离须统一改 `emit_to`。
4. **`settings:save` 若跳过 Step 4 的回调**，代理配置最多陈旧 30 秒（`http.js:13`），不是「直到重启」，但属于行为变化。
5. **Rust 复刻业务语义的分叉风险**（R2）是本期最大的功能风险，必须用差分测试（Rust vs 真实侧车）而非自洽单测来守；尤其 `readStatus: undefined` → JSON 里键缺失、`bm:update` 的 22 项白名单、`_isManual` 的副作用。
6. **`qa_e2e` 无法覆盖 Rust→Node 方向**（`call_sidecar` 依赖 `Bridge`/`AppHandle`）。本期靠「`bm:enrich` 是普通通道」绕开；若批 3 收敛到方案 A，需要为 `Bridge` 补一个可在测试中构造的形态（例如把 `conn/req/seq` 提取成可独立构造的 `RpcEndpoint`），否则 A 的富化链将长期无自动化覆盖。
7. **`store.patch` 的既有语义不得被域锁改造破坏**：必须继续基于 `read_raw` 回写（`store.rs:183-186` + 测试 `store.rs:567`），否则默认值/预设 `tags` 会被注入用户文件。

---

## 附：本文引用的关键证据索引

| 结论 | 证据 |
|---|---|
| `patch` 无跨操作锁 | `src-tauri/src/store.rs:187-226`（`:197` read_raw / `:224` set）、`:280-288` |
| 锁内不得 await | `store.rs:12-13`、`PHASE2_DESIGN.md:577` |
| Node 侧域事务锁 | `electron/main/store.js:113-133`、`:165-182`；调用点 `ipc.js:187/236/298/314` |
| 富化三段原文 | `ipc.js:184-205`（add，2 秒延迟在 `:195`）、`:233-253`（update）、`:294-327`（updateBatch） |
| `settings:save` + `clearProxyCache` | `ipc.js:1050-1056`；`http.js:11-13`（TTL 30s）、`:95-99`、`:136-139` |
| 事件帧形状 | `sidecar/node-host.mjs:71`；Rust 转发 `bridge.rs:391-393`；前端解构 `src/utils/tauriApi.js:101-112` |
| 事件消费方 | `src/App.vue:106-110`、`src/components/BookmarkCard.vue:385-390` |
| Electron 只发主窗口 | `ipc.js:1261-1268`（含注释）；垫片 `sidecar/electron-shim.mjs:149` |
| `call_sidecar` 是 async、`Bridge` 不可克隆 | `bridge.rs:31-51`、`:57-77`、`:322` |
| `dispatch` 同步且持有 AppHandle | `cmds.rs:35-43`；`lib.rs:54-65` |
| tokio 无 `time` feature | `src-tauri/Cargo.toml:29`；`cargo tree -e features -i tokio`；`tauri-2.11.6/Cargo.toml:240-247`；`tokio-1.53.1/Cargo.toml:138`（`time = []` 零新依赖） |
| tauri runtime 创建方式 | `tauri-2.11.6/src/async_runtime.rs:223`（`TokioRuntime::new()`）；`spawn_blocking` 在 `:290` |
| 截图在 Tauri 下必然失败 | `screenshot.js:4/44-57/78/82/96-99` + `sidecar/electron-shim.mjs:156/186` |
| favicon 可零网络确定性 | `favicon.js:43-46`（缓存命中即返回）、`store.js:13`（FAVICONS_DIR）、`qa_e2e.rs:190`（BM_USER_DATA 指临时目录） |
| qa_e2e 能力边界 | `qa_e2e.rs:32-41`、`:83-119`、`:121-129`（frames_named）、`:255-305`（event 帧被丢弃）、`:788-796`（并发哨兵） |
| 批 3/批 5 预留 | `PHASE2_DESIGN.md:620`、`:622`；`docs/TAURI_MIGRATION.md:129`、`:132` |
