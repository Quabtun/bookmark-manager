//! 批 2（T06）：导入 / 快照恢复复合写通道的验收。
//!
//! 三层验证：
//! 1. **语义层**（前 6 个用例）：直接 `cmds::handle_host` 打真实复合通道，不起侧车 ——
//!    快、准、可断言内部行为。覆盖 `io.importBatch`（去重 / 层级分类 / '@key' 三键
//!    解析 / 非法拒绝）、`io.importReplace`（双域整表替换 / 非法拒绝不写）、
//!    `snap.restoreCategories`（命中计数 / miss 不动）、`store.write` 门控。
//! 2. **分叉根治层**（`t06_composite_writers_share_one_domain_lock` + tripwire 转正）：
//!    T05-b 的 `t05b_host_path_fork_is_real`（#[ignore]）判据在此**反转**——
//!    当年证明「侧车复合写绕过 Rust 域锁」（分叉为真）；改造后侧车 `snap:restore`
//!    经 `snap.restoreCategories` RPC 进入同一把域锁，两个写者串行化、互不丢更新。
//! 3. **回退层**（`t06_none_mode_snap_restore_still_node_path`）：`none` 模式下
//!    `snap:restore` 仍走 Node 旧路径（fs 自洽），不产生 `snap.restoreCategories`
//!    host 帧 —— 阶段一行为逐字不变。
//!
//! 本模块仅 `cargo test` 时编译。
//!
//! ## 可达性
//! 语义层用例需要 `bookmarks,categories`（至少 bookmarks）已接管。

use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::cmds;
use crate::models::{test_env_lock, DomainFlags, Kind};
use crate::qa_e2e::{self, temp_dir};
use crate::store::Store;

/// 播种一份最小书签列表（id: bm-{i}，url 互异）。
fn seed_bookmarks(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|i| {
                json!({
                    "id": format!("bm-{i}"),
                    "url": format!("https://example.com/page/{i}"),
                    "title": format!("页面{i}"),
                    "categoryId": "cat-0"
                })
            })
            .collect(),
    )
}

fn owned_store(domains: &str) -> Arc<Store> {
    Arc::new(Store::new(DomainFlags::from_spec(domains)).expect("构造 Store 失败"))
}

fn read_file(dir: &Path, name: &str) -> Value {
    let text = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

fn write_seed(dir: &Path, name: &str, data: &Value) {
    std::fs::write(dir.join(name), serde_json::to_string_pretty(data).expect("序列化失败"))
        .expect("写种子文件失败");
}

/// `handle_host` 的便利封装：方法未注册时 panic（拼错方法名立刻失败），
/// 返回 Ok 值（Err 是基础设施故障，直接 panic）。
fn host(store: &Arc<Store>, method: &str, params: Value) -> Value {
    let outcome = cmds::handle_host(store, method, &params)
        .unwrap_or_else(|| panic!("host 方法 {method} 未注册"));
    match outcome {
        Ok(v) => v,
        Err(e) => panic!("host 方法 {method} 基础设施故障: {e}"),
    }
}

// ---------------------------------------------------------------------------
// 1. io.importBatch
// ---------------------------------------------------------------------------

#[test]
fn t06_import_batch_dedup_and_categories() {
    let _env = test_env_lock();
    let dir = temp_dir("t06-import-batch");
    std::env::set_var("BM_USER_DATA", &dir);
    // 种子：5 条书签（bm-0..bm-4）+ 2 个分类
    write_seed(&dir, "bookmarks.json", &seed_bookmarks(5));
    write_seed(
        &dir,
        "categories.json",
        &json!([
            { "id": "cat-0", "name": "QA批2根", "icon": "📁", "color": "#111", "order": 0, "parentId": null, "tags": [] },
            { "id": "cat-1", "name": "QA批2子", "icon": "📁", "color": "#222", "order": 1, "parentId": "cat-0", "tags": [] }
        ]),
    );
    let store = owned_store("bookmarks,categories");

    // 候选：bm-10 引用 folder 分类（@f0 三键）、bm-11 已存在（去重）、
    // bm-12 无 folder（suggestCategory 在 Node 已算好，这里直接给真实 id）
    let items = json!([
        {
            "id": "bm-10", "url": "https://example.org/new/10", "title": "新10",
            "description": "",
            "categoryId": "@f0", "manualCategoryId": "@f0", "autoCategorySuggested": "@f0",
            "manualSet": false, "tags": [], "notes": ""
        },
        {
            "id": "bm-11", "url": "https://example.com/page/1", "title": "重复",
            "categoryId": "cat-0", "manualCategoryId": "cat-0", "autoCategorySuggested": "cat-0",
            "manualSet": false, "tags": [], "notes": ""
        },
        {
            "id": "bm-12", "url": "https://example.org/new/12", "title": "新12",
            "categoryId": "cat-0", "manualCategoryId": "cat-0", "autoCategorySuggested": "cat-0",
            "manualSet": false, "tags": [], "notes": ""
        }
    ]);
    let folders = json!([{ "key": "f0", "parts": ["QA批2开发", "QA批2前端"] }]);

    let r = host(&store, "io.importBatch", json!({ "folders": folders, "items": items }));
    assert_eq!(r["imported"], json!(2), "去重后应导入 2 条：{r}");
    assert_eq!(r["skipped"], json!(1), "重复 URL 计入 skipped：{r}");
    assert_eq!(r["parsed"], json!(3));
    assert_eq!(r["categoriesCreated"], json!(2), "两个层级分类都应新建：{r}");
    assert!(r["error"].is_null(), "不应有错误：{r}");

    // 分类落盘：两个新分类、parentId 级联、字段对齐 ensureCategoryForFolder
    let cats = read_file(&dir, "categories.json");
    let cats_arr = cats.as_array().expect("categories 应为数组");
    let qa_dev = cats_arr
        .iter()
        .find(|c| c["name"] == "QA批2开发")
        .unwrap_or_else(|| panic!("QA批2开发 未创建: {cats_arr:#?}"));
    assert_eq!(qa_dev["parentId"], Value::Null);
    assert_eq!(qa_dev["origin"], "imported");
    assert_eq!(qa_dev["manual"], json!(false));
    let dev_id = qa_dev["id"].as_str().unwrap().to_string();
    assert!(dev_id.starts_with("cat-import-"), "导入分类 id 前缀: {dev_id}");
    let qa_fe = cats_arr
        .iter()
        .find(|c| c["name"] == "QA批2前端")
        .unwrap_or_else(|| panic!("QA批2前端 未创建: {cats_arr:#?}"));
    assert_eq!(qa_fe["parentId"], json!(dev_id), "第二级 parentId 应指向第一级");
    assert_eq!(qa_fe["origin"], "imported");

    // 书签落盘：'@key' 三键全部解析、无残留
    let list = read_file(&dir, "bookmarks.json").as_array().cloned().unwrap();
    assert_eq!(list.len(), 7, "5 + 2 = 7");
    let bm10 = list.iter().find(|b| b["id"] == "bm-10").unwrap();
    let fe_id = qa_fe["id"].as_str().unwrap();
    for field in ["categoryId", "manualCategoryId", "autoCategorySuggested"] {
        assert_eq!(
            bm10[field], json!(fe_id),
            "bm-10.{field} 应解析为 QA批2前端 的 id"
        );
    }
    let bm12 = list.iter().find(|b| b["id"] == "bm-12").unwrap();
    assert_eq!(bm12["categoryId"], json!("cat-0"), "无引用字段应原样保留");

    // 幂等：同一批再跑一次，全部 skipped（URL 去重），不新建分类
    let r2 = host(&store, "io.importBatch", json!({ "folders": folders, "items": items }));
    assert_eq!(r2["imported"], json!(0), "重放应全部去重：{r2}");
    assert_eq!(r2["skipped"], json!(3), "重复 URL 全部 skipped：{r2}");
    assert_eq!(r2["categoriesCreated"], json!(0), "分类已存在应复用：{r2}");
    // 复用路径：第二次没有新建任何分类
    let cats2 = read_file(&dir, "categories.json").as_array().cloned().unwrap();
    assert_eq!(cats2.len(), cats_arr.len(), "重放不应新建分类");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t06_import_batch_rejects_invalid_structure() {
    let _env = test_env_lock();
    let dir = temp_dir("t06-import-bad");
    std::env::set_var("BM_USER_DATA", &dir);
    write_seed(&dir, "bookmarks.json", &seed_bookmarks(2));
    let store = owned_store("bookmarks,categories");

    let base = json!({
        "id": "bm-90", "url": "https://example.org/ok", "title": "ok",
        "categoryId": "cat-0", "manualCategoryId": "cat-0", "autoCategorySuggested": "cat-0",
        "manualSet": false, "tags": [], "notes": ""
    });

    // 缺 id
    let mut bad = base.clone();
    bad.as_object_mut().unwrap().remove("id");
    let r = host(&store, "io.importBatch", json!({ "items": [bad] }));
    assert!(!r["error"].is_null(), "缺 id 应整批拒绝：{r}");
    // 空 url
    let mut bad = base.clone();
    bad["url"] = json!("   ");
    let r = host(&store, "io.importBatch", json!({ "items": [bad] }));
    assert!(!r["error"].is_null(), "空 url 应整批拒绝：{r}");
    // items 不是数组
    let r = host(&store, "io.importBatch", json!({ "items": "nope" }));
    assert!(!r["error"].is_null(), "items 非数组应拒绝：{r}");
    // folders 条目缺 parts
    let r = host(
        &store,
        "io.importBatch",
        json!({ "folders": [{ "key": "f0" }], "items": [base] }),
    );
    assert!(!r["error"].is_null(), "folders 缺 parts 应拒绝：{r}");

    // 拒绝后不得有任何写入
    assert_eq!(
        read_file(&dir, "bookmarks.json").as_array().map(|a| a.len()),
        Some(2),
        "全部拒绝后书签文件不应被改写"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t06_import_batch_skips_non_http_urls() {
    let _env = test_env_lock();
    let dir = temp_dir("t06-import-protocol");
    std::env::set_var("BM_USER_DATA", &dir);
    write_seed(&dir, "bookmarks.json", &json!([]));
    let store = owned_store("bookmarks,categories");

    // 有意收紧：非 http/https 的新条目计入 skipped（不照单导入）。
    // Node 旧路径会把 javascript: 一并写盘，而 bm:save 对新增条目校验协议，
    // 导入后下一次 persistAll 会整批失败 —— 在导入入口即拒并让计数可见。
    let items = json!([
        { "id": "bm-js", "url": "javascript:void(0)", "title": "书签小工具",
          "categoryId": "cat-0", "manualSet": false, "tags": [], "notes": "" },
        { "id": "bm-ok", "url": "https://example.org/ok", "title": "正常",
          "categoryId": "cat-0", "manualSet": false, "tags": [], "notes": "" }
    ]);
    let r = host(&store, "io.importBatch", json!({ "items": items }));
    assert_eq!(r["imported"], json!(1), "只导入合法 http 条目：{r}");
    assert_eq!(r["skipped"], json!(1), "javascript: 计入 skipped：{r}");
    let list = read_file(&dir, "bookmarks.json").as_array().cloned().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], json!("bm-ok"));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 2. io.importReplace（备份恢复）
// ---------------------------------------------------------------------------

#[test]
fn t06_import_replace_replaces_both_domains() {
    let _env = test_env_lock();
    let dir = temp_dir("t06-import-replace");
    std::env::set_var("BM_USER_DATA", &dir);
    write_seed(&dir, "bookmarks.json", &seed_bookmarks(5));
    write_seed(&dir, "categories.json", &json!([{ "id": "cat-old", "name": "旧" }]));
    let store = owned_store("bookmarks,categories");

    let backup_bms = json!([
        { "id": "bk-1", "url": "https://backup.example/1", "title": "备1",
          "categoryId": "cat-new", "manualSet": false, "tags": [], "notes": "" },
        { "id": "bk-2", "url": "https://backup.example/2", "title": "备2",
          "categoryId": "cat-new", "manualSet": false, "tags": [], "notes": "" }
    ]);
    let backup_cats = json!([{ "id": "cat-new", "name": "备份恢复" }]);

    let r = host(
        &store,
        "io.importReplace",
        json!({ "bookmarks": backup_bms, "categories": backup_cats, "skipped": 3 }),
    );
    assert_eq!(r["imported"], json!(2), "整表替换以备份为准：{r}");
    assert_eq!(r["categories"], json!(1));
    assert_eq!(r["skipped"], json!(3), "skipped 透传（Node 侧过滤掉的条数）：{r}");

    // 落盘 = 备份内容整表替换（旧 5 条不应残留）
    let list = read_file(&dir, "bookmarks.json").as_array().cloned().unwrap();
    assert_eq!(list.len(), 2, "整表替换，旧数据不应残留");
    assert_eq!(list[0]["id"], json!("bk-1"));
    let cats = read_file(&dir, "categories.json").as_array().cloned().unwrap();
    assert_eq!(cats.len(), 1, "categories 同步整表替换");
    assert_eq!(cats[0]["id"], json!("cat-new"));

    // 不带 categories：bookmarks 替换、categories 不动
    let r2 = host(
        &store,
        "io.importReplace",
        json!({ "bookmarks": json!([{ "id": "bk-3", "url": "https://backup.example/3",
            "title": "备3", "categoryId": "cat-new", "manualSet": false, "tags": [], "notes": "" }]) }),
    );
    assert_eq!(r2["imported"], json!(1));
    assert_eq!(r2["categories"], json!(0), "未传 categories 返回 0：{r2}");
    let cats2 = read_file(&dir, "categories.json").as_array().cloned().unwrap();
    assert_eq!(cats2[0]["id"], json!("cat-new"), "未传 categories 不应被改写");

    // 非法条目：整批拒绝且不写（防御 Node 过滤层失效）
    let bad = json!([
        { "id": "bk-ok", "url": "https://backup.example/ok", "title": "ok" },
        { "id": "bk-bad", "url": "javascript:void(0)", "title": "bad" }
    ]);
    let before = read_file(&dir, "bookmarks.json");
    let r3 = host(&store, "io.importReplace", json!({ "bookmarks": bad }));
    assert!(!r3["error"].is_null(), "非法 URL 条目应整批拒绝：{r3}");
    assert_eq!(
        read_file(&dir, "bookmarks.json"),
        before,
        "拒绝后文件不应被改写"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 3. snap.restoreCategories（快照恢复）
// ---------------------------------------------------------------------------

#[test]
fn t06_restore_categories_updates_matching_ids() {
    let _env = test_env_lock();
    let dir = temp_dir("t06-restore");
    std::env::set_var("BM_USER_DATA", &dir);
    write_seed(&dir, "bookmarks.json", &seed_bookmarks(5));
    let store = owned_store("bookmarks,categories");

    // mapping：bm-0/bm-2 命中，bm-99 不存在（miss 不动、不计 restored），
    // bm-4 → cat-other（对齐 restoreSnapshot 的 falsy 兜底）
    let mapping = json!({
        "bm-0": "cat-9",
        "bm-2": "cat-8",
        "bm-99": "cat-7",
        "bm-4": "cat-other"
    });
    let r = host(&store, "snap.restoreCategories", json!({ "mapping": mapping }));
    assert_eq!(r["restored"], json!(3), "只有存在于列表中的 id 计数：{r}");

    let list = read_file(&dir, "bookmarks.json").as_array().cloned().unwrap();
    let cat_of = |i: usize| {
        list.iter()
            .find(|b| b["id"] == json!(format!("bm-{i}")))
            .map(|b| b["categoryId"].clone())
            .unwrap()
    };
    assert_eq!(cat_of(0), json!("cat-9"));
    assert_eq!(cat_of(1), json!("cat-0"), "mapping 未命中的不动");
    assert_eq!(cat_of(2), json!("cat-8"));
    assert_eq!(cat_of(4), json!("cat-other"));

    // 空 mapping：restored=0 且不写盘
    let r2 = host(&store, "snap.restoreCategories", json!({ "mapping": {} }));
    assert_eq!(r2["restored"], json!(0), "空 mapping 零恢复：{r2}");

    // mapping 结构非法：error
    let r3 = host(&store, "snap.restoreCategories", json!({ "mapping": [] }));
    assert!(!r3["error"].is_null(), "mapping 非对象应拒绝：{r3}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 4. store.write 门控
// ---------------------------------------------------------------------------

#[test]
fn t06_store_write_gated_when_not_owned() {
    let _env = test_env_lock();
    let dir = temp_dir("t06-store-write-gate");
    std::env::set_var("BM_USER_DATA", &dir);
    let store = owned_store("none");

    let r = cmds::handle_host(
        &store,
        "store.write",
        &json!({ "kind": "bookmarks", "data": [] }),
    )
    .expect("store.write 必须注册");
    let v = r.expect("store.write 不应 Err");
    assert_eq!(v["owned"], json!(false), "未接管必须 owned:false 回退：{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 5. 分叉根治层：两个复合写者一把锁
// ---------------------------------------------------------------------------

/// T05-b tripwire `t05b_host_path_fork_is_real` 的转正判据（语义反转）。
///
/// 当年（T05-b）：侧车 snap:restore 持 Node AsyncMutex 直接 hostWrite 落盘，
/// 持 Rust 域锁期间它「仍能完成」—— 证明两把锁不相交（分叉为真）。
/// 现在（T06）：侧车复合写经 `snap.restoreCategories` RPC 进入 Rust 域锁。
/// 本用例让两个复合写者（restoreCategories 与 dispatch bm:update）并发各改
/// 半场各 30 轮 —— 一把锁串行化，最终两半的改动都生效、零丢失。
/// 若去掉任一侧的锁，整域写回会基于旧快照覆盖对方 → 半场清零 → 本用例红。
#[test]
fn t06_composite_writers_share_one_domain_lock() {
    let _env = test_env_lock();
    let dir = temp_dir("t06-fork-fixed");
    std::env::set_var("BM_USER_DATA", &dir);
    // 100 条，分两半：恢复者改前半、更新者改后半
    write_seed(&dir, "bookmarks.json", &seed_bookmarks(100));
    let store = owned_store("bookmarks,categories");

    let restore_mapping: Value = (0..50)
        .map(|i| (format!("bm-{i}"), json!("cat-restore")))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    let update_args: Vec<Value> = (50..100)
        .map(|i| json!(format!("bm-{i}")))
        .collect();

    let mut handles = Vec::new();

    // 写者 A：restoreCategories —— 前半 50 条 categoryId → cat-restore，跑 30 轮
    {
        let st = Arc::clone(&store);
        let mapping = restore_mapping.clone();
        handles.push(std::thread::spawn(move || {
            for _ in 0..30 {
                let r = cmds::handle_host(&st, "snap.restoreCategories", &json!({ "mapping": mapping }))
                    .expect("restoreCategories 已注册")
                    .expect("restoreCategories 不应 Err");
                assert!(r["error"].is_null(), "restoreCategories 失败: {r}");
            }
        }));
    }
    // 写者 B：dispatch bm:update —— 后半 50 条 categoryId → cat-update，跑 30 轮
    {
        let st = Arc::clone(&store);
        handles.push(std::thread::spawn(move || {
            for id in update_args.iter() {
                for _ in 0..30 {
                    let r = cmds::dispatch_store(&st, "bm:update", &[id.clone(), json!({ "categoryId": "cat-update" })])
                        .expect("owned=bookmarks 时 bm:update 必须由 Rust 处理");
                    assert!(r.as_ref().map(|v| v["error"].is_null()).unwrap_or(false), "bm:update 失败: {r:?}");
                }
            }
        }));
    }
    for h in handles {
        h.join().expect("并发写者线程不应 panic");
    }

    let list = read_file(&dir, "bookmarks.json").as_array().cloned().unwrap();
    assert_eq!(list.len(), 100, "并发写不应丢条目");
    let restored = list
        .iter()
        .filter(|b| b["categoryId"] == json!("cat-restore"))
        .count();
    let updated = list
        .iter()
        .filter(|b| b["categoryId"] == json!("cat-update"))
        .count();
    assert_eq!(restored, 50, "前半 50 条应全部保留恢复者的改动（零丢失）");
    assert_eq!(updated, 50, "后半 50 条应全部保留更新者的改动（零丢失）");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 6. 端到端：真实侧车路径验证（起真实 Node 侧车）
// ---------------------------------------------------------------------------

/// 接管模式下 `snap:restore` 必须经 `snap.restoreCategories` RPC 进入 Rust 域锁
/// （帧日志为证），且恢复语义正确落盘。这是「侧车真的走了新链路」的路径证据 ——
/// 并发串行化本身由 `t06_composite_writers_share_one_domain_lock` 证明。
#[test]
fn t06_snap_restore_routes_through_rust_rpc() {
    let dir = temp_dir("t06-route");
    let host = qa_e2e::start("bookmarks,categories", &dir);
    let store = Arc::clone(host.store());

    let seed = seed_bookmarks(3);
    let saved = host.ask("bm:save", vec![seed.clone()]);
    assert_eq!(saved["result"], json!(true), "播种失败：{saved}");

    let snap = host.ask(
        "snap:create",
        vec![seed, json!({ "name": "qa-t06", "kind": "manual" })],
    );
    let snap_id = snap
        .get("result")
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("snap:create 未返回 id：{snap}"))
        .to_string();

    // 先把 bm-0 的分类改走（制造「恢复」的目标差异）
    let moved = cmds::dispatch_store(&store, "bm:update", &[json!("bm-0"), json!({ "categoryId": "cat-9" })]);
    let moved = moved.expect("owned=bookmarks 时 bm:update 必须由 Rust 处理");
    assert!(moved.as_ref().map(|v| v["error"].is_null()).unwrap_or(false), "bm:update 失败：{moved:?}");

    let restored = host.ask("snap:restore", vec![json!(snap_id)]);
    assert_eq!(
        restored["result"]["restored"], json!(3),
        "3 条全部恢复（快照创建时的 3 条都在）：{restored}"
    );

    // 路径证据：侧车发出了 snap.restoreCategories host 帧（复合写进了 Rust 锁）
    let frames = host.frames_named("snap.restoreCategories");
    assert!(
        !frames.is_empty(),
        "接管模式下 snap:restore 必须走 snap.restoreCategories RPC；\
         帧日志为空说明侧车还在走 Node 旧路径 —— 分叉回来了"
    );

    let list = store.get(Kind::Bookmarks).unwrap();
    let cat0 = list
        .as_array()
        .and_then(|a| a.iter().find(|b| b["id"] == json!("bm-0")))
        .map(|b| b["categoryId"].clone())
        .unwrap();
    assert_eq!(cat0, json!("cat-0"), "恢复应把 bm-0 的分类还原为快照值");
}

/// `none` 模式回退：`snap:restore` 仍走 Node 旧路径（fs 自洽），不产生
/// `snap.restoreCategories` host 帧 —— 阶段一行为逐字不变。
#[test]
fn t06_none_mode_snap_restore_still_node_path() {
    let dir = temp_dir("t06-none");
    let host = qa_e2e::start("none", &dir);

    let seed = seed_bookmarks(3);
    let saved = host.ask("bm:save", vec![seed.clone()]);
    assert_eq!(saved["result"], json!(true), "播种失败：{saved}");
    let snap = host.ask(
        "snap:create",
        vec![seed, json!({ "name": "qa-t06-none", "kind": "manual" })],
    );
    let snap_id = snap
        .get("result")
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("snap:create 未返回 id：{snap}"))
        .to_string();

    let restored = host.ask("snap:restore", vec![json!(snap_id)]);
    assert_eq!(restored["result"]["restored"], json!(3), "none 模式旧路径应照常恢复：{restored}");
    assert!(
        host.frames_named("snap.restoreCategories").is_empty(),
        "none 模式不应发出 snap.restoreCategories host 帧"
    );
}
