//! T05-c 端到端验收的 **Rust 一侧**：真实 `Store` + 真实分发表 + 真实侧车。
//!
//! **状态：已挂载。** `lib.rs` 里有 `#[cfg(test)] mod qa_t05c;`，两个用例都是
//! `#[ignore]`，日常 `cargo test` 不会跑到；只有显式 `cargo test -- --ignored`
//! 或经 `node scripts/verify-t05c.mjs` 驱动才执行。
//!
//! 单独裸跑会 panic（`BM_T05C_*` 未设置）—— 这是**故意**的：这些变量由脚本提供，
//! 缺任意一个都意味着没走「先复制真实数据到临时目录」的安全前置，
//! 宁可响亮失败也不要静默在真实数据上跑。
//!
//! ## 为什么必须有一个 Rust 侧用例
//! `scripts/verify-phase2.mjs` 的宿主是 Node 模拟的；T05-c 要验的是「Rust 真的
//! 接管了 11 个写通道」，用模拟宿主去验会出现**假绿**（Rust 处理器全写错也全绿）。
//! 所以 `all` 这一轮必须走真实 `cmds::dispatch_store`。
//!
//! ## 驱动方式（由 scripts/verify-t05c.mjs 提供）
//! - `BM_T05C_FIXTURE_DIR`：真实数据的临时副本（**只读**；本用例会再复制一份到自己的临时目录）
//! - `BM_T05C_OPS_FILE`：操作序列 `ops.json` —— 与 Node（`none`）一轮共用同一份，
//!   避免操作序列在两份实现里各写一遍而慢慢分叉
//! - `BM_T05C_ALL_OUT`：最终三个 JSON 的输出目录（脚本拿它与 `none` 一轮深度比对）
//! - `BM_T05C_REPORT`：本报告文件（脚本逐条断言）

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::cmds;
use crate::models::Kind;
use crate::qa_e2e;

/// 三个域的磁盘文件名（与 `Kind::file_name()` 一致）。
const FILES: [(&str, &str); 3] = [
    ("bookmarks", "bookmarks.json"),
    ("categories", "categories.json"),
    ("settings", "settings.json"),
];

/// 一条操作。
struct Op {
    channel: String,
    args: Vec<Value>,
    /// 影响的域；空串表示不落盘（`dataDir:get`）。
    kind: String,
    #[allow(dead_code)]
    write: bool,
    /// ops.json 里标注的「预期应转发侧车」（`settings:save`）。
    expect_forwarded: bool,
}

fn env_or_die(name: &str) -> PathBuf {
    let raw = std::env::var(name)
        .unwrap_or_else(|_| panic!("缺少环境变量 {name} —— 本用例由 scripts/verify-t05c.mjs 驱动，请勿单独运行"));
    let trimmed = raw.trim();
    assert!(!trimmed.is_empty(), "环境变量 {name} 为空");
    PathBuf::from(trimmed)
}

fn read_json_file(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

fn parse_ops(path: &Path) -> Vec<Op> {
    let value = read_json_file(path);
    let items = value
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("ops.json 不是数组：{}", path.display()));
    items
        .iter()
        .map(|item| Op {
            channel: item
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            args: item
                .get("args")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default(),
            kind: item
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            write: item.get("write").and_then(|v| v.as_bool()).unwrap_or(false),
            expect_forwarded: item
                .get("forwarded")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        })
        .collect()
}

fn kind_of(name: &str) -> Option<Kind> {
    match name {
        "bookmarks" => Some(Kind::Bookmarks),
        "categories" => Some(Kind::Categories),
        "settings" => Some(Kind::Settings),
        _ => None,
    }
}

/// 把数据目录副本里的 `settings.dataDir` 改写成指向目录自身。
///
/// 见 `t05c_all_channels_end_to_end` 里的说明：这是防止侧车在启动期把数据目录
/// 重新指回真实目录的唯一手段，缺了它 `BM_USER_DATA` 形同虚设。
fn neutralize_data_dir(work: &Path) {
    let file = work.join("settings.json");
    if !file.is_file() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let Ok(mut value) = serde_json::from_str::<Value>(&text) else { return };
    let Some(obj) = value.as_object_mut() else { return };
    let Some(original) = obj.get("dataDir").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return;
    };
    let target = work.display().to_string();
    obj.insert("dataDir".to_string(), Value::String(target.clone()));
    std::fs::write(&file, serde_json::to_string_pretty(&value).expect("序列化 settings 失败"))
        .expect("写回 settings.json 失败");
    // 回读校验：改不成就立刻停下来，不要带着逃逸继续跑
    let after = read_json_file(&file);
    assert_eq!(
        after.get("dataDir").and_then(|v| v.as_str()),
        Some(target.as_str()),
        "无法把 {}/settings.json 的 dataDir 改写为 {target}（原值 {original}）—— \
         继续运行会把写盘导向真实数据目录",
        work.display()
    );
    eprintln!("  ⚠ 已掐断继承的 dataDir 逃逸：{original} → {target}");
}

/// T05-c `all` 一轮：真实 Store + 真实分发表 + 真实侧车。
///
/// `#[ignore]`：只在脚本显式 `--ignored --exact` 时跑，不进 QA 的日常 `cargo test`。
#[test]
#[ignore]
fn t05c_all_channels_end_to_end() {
    let fixture_dir = env_or_die("BM_T05C_FIXTURE_DIR");
    let ops_file = env_or_die("BM_T05C_OPS_FILE");
    let out_dir = env_or_die("BM_T05C_ALL_OUT");
    let report_file = env_or_die("BM_T05C_REPORT");

    // ---- 双保险：即使脚本传错目录，也绝不在夹具/真实数据上写 ----
    let work = qa_e2e::temp_dir("t05c-all");
    let fixture_real = std::fs::canonicalize(&fixture_dir).unwrap_or_else(|_| fixture_dir.clone());
    let work_real = std::fs::canonicalize(&work).unwrap_or_else(|_| work.clone());
    assert_ne!(
        work_real, fixture_real,
        "工作目录不得与夹具目录相同（夹具是真实数据的副本，只读）"
    );
    std::fs::create_dir_all(&out_dir).expect("创建输出目录失败");

    for (_, name) in FILES {
        let from = fixture_dir.join(name);
        if from.is_file() {
            std::fs::copy(&from, work.join(name)).expect("复制夹具失败");
        }
    }
    // ★ 掐断 dataDir 逃逸（与 scripts/verify-t05c.mjs 的 neutralizeDataDir 同一件事）
    //
    // 夹具是真实数据的副本，`settings.json` 里可能带着指向**真实数据目录**的绝对路径。
    // 侧车启动时 store.js:36-37 见到 `settings.dataDir` 存在且路径存在，会 reloadPaths()
    // 把数据目录指回那里 —— 于是 `BM_USER_DATA=<临时目录>` 被抵消，写盘直落真实数据。
    // （本文件初次运行就真实发生过：可以把 README 之外的真实 dataDir 理解为必须显式处理。）
    // 这里把副本里的指针改成指向自己的工作目录。
    neutralize_data_dir(&work);

    let ops = parse_ops(&ops_file);
    assert!(!ops.is_empty(), "ops.json 为空");

    // `all` = 三域全接管；与 `bookmarks,categories,settings` 等价，
    // 这里显式用 `all` 以对齐 T05-c 的真实开关取值。
    let host = qa_e2e::start("all", &work);
    // 关键：用**宿主这一侧真实的 Store**，这样 `dispatch_store` 与侧车反向
    // RPC 走的是同一个对象、同一把域事务锁 —— 与生产形态一致。
    let store = host.store();

    let mut steps: Vec<Value> = Vec::with_capacity(ops.len());
    for op in &ops {
        // 生产语义：`dispatch_store` 返回 None → 转发侧车（`dispatch()` 的做法），
        // 只是这里走 `host.ask` 而不是 `bridge.call_sidecar`。
        let (result, forwarded) = match cmds::dispatch_store(store, &op.channel, &op.args) {
            Some(Ok(value)) => (value, false),
            Some(Err(error)) => (json!({ "error": error }), false),
            None => (
                host.ask(&op.channel, op.args.clone())["result"].clone(),
                true,
            ),
        };

        let error_value = result
            .get("error")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        // INV-2：磁盘 == Rust 缓存。只对 bookmarks 断言 ——
        // categories / settings 的 normalize 会补默认值，磁盘存的是原样数据，天然不等。
        let cache_equals_disk = match kind_of(&op.kind) {
            Some(kind) if kind == Kind::Bookmarks => {
                let disk = read_json_file(&work.join("bookmarks.json"));
                let cache = store.get(Kind::Bookmarks).ok();
                Some(cache.as_ref() == Some(&disk))
            }
            _ => None,
        };

        eprintln!(
            "  {} {:<16} {}{}",
            if error_value.is_none() { "✓" } else { "✗" },
            op.channel,
            if forwarded { "转发侧车" } else { "Rust 就地" },
            match cache_equals_disk {
                Some(true) => " | 磁盘==缓存",
                Some(false) => " | 磁盘!=缓存",
                None => "",
            }
        );

        // `op` 是 `&Op`：这里必须 clone，否则 `json!` 会尝试把 String 移出借用的内容（E0507）
        steps.push(json!({
            "channel": op.channel.clone(),
            "kind": if op.kind.is_empty() { Value::Null } else { Value::String(op.kind.clone()) },
            "forwarded": forwarded,
            "expectedForwarded": op.expect_forwarded,
            "errorValue": error_value,
            "cacheEqualsDisk": cache_equals_disk,
            "resultIsNull": result.is_null(),
        }));

        // 「预期转发」的通道若被 Rust 就地处理了，说明分发表多接管了一个通道 ——
        // 那会绕过 Node 侧的副作用（如 settings:save 的 clearProxyCache）。
        if op.expect_forwarded {
            assert!(
                forwarded,
                "{} 标注了 forwarded，却被 Rust 就地处理了 —— 分发表接管范围超出预期",
                op.channel
            );
        }
    }

    // ---- 输出最终状态，供脚本与 none 一轮做深度比对 ----
    for (_, name) in FILES {
        let from = work.join(name);
        if from.is_file() {
            std::fs::copy(&from, out_dir.join(name)).expect("导出最终文件失败");
        }
    }

    let report = json!({
        "domains": "all",
        "workDir": work.display().to_string(),
        "outDir": out_dir.display().to_string(),
        "steps": steps,
        "channels": host.channels().to_vec(),
    });
    std::fs::write(
        &report_file,
        serde_json::to_string_pretty(&report).expect("序列化报告失败"),
    )
    .expect("写报告失败");

    eprintln!("  Rust 一轮完成，报告：{}", report_file.display());
    drop(host);
    let _ = std::fs::remove_dir_all(&work);
}

/// 夹具复制的纯函数护栏：证明「复制」这一步不会漏文件、也不会改写内容。
///
/// 与上面的端到端用例互补 —— 那条要起进程（慢），这条可以随手跑。
#[test]
#[ignore]
fn t05c_fixture_copy_is_byte_identical() {
    let fixture_dir = env_or_die("BM_T05C_FIXTURE_DIR");
    let work = qa_e2e::temp_dir("t05c-copy");
    assert_ne!(
        std::fs::canonicalize(&work).unwrap_or_else(|_| work.clone()),
        std::fs::canonicalize(&fixture_dir).unwrap_or_else(|_| fixture_dir.clone()),
        "工作目录不得与夹具目录相同"
    );
    for (_, name) in FILES {
        let from = fixture_dir.join(name);
        if !from.is_file() {
            continue;
        }
        let before = std::fs::read(&from).expect("读夹具失败");
        let to = work.join(name);
        std::fs::copy(&from, &to).expect("复制夹具失败");
        let after = std::fs::read(&to).expect("读副本失败");
        assert_eq!(before, after, "{name} 副本与源不是逐字节相同");
        // 副本必须能被解析成 JSON（真实数据里偶发 BOM / 空文件，早失败早发现）
        let parsed = read_json_file(&to);
        assert!(
            !parsed.is_null(),
            "{name} 副本无法解析为 JSON —— 夹具本身有问题，后面的比对都会失去意义"
        );
        eprintln!("  ✓ {name} 副本逐字节一致（{} 字节）", before.len());
    }
    let _ = std::fs::remove_dir_all(&work);
}
