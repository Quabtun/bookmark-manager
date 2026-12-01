//! 与业务无关的小工具：ID 生成、时间换算、JS 真值语义等。
//! 放在 crate 根层，供 jobs/service/db 单向复用，避免各处重复实现。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

const BASE36: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// 复刻旧版 `genId(prefix)`：纳秒时钟 + 进程内自增，无随机数依赖。
pub fn gen_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut mixed = nanos
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(seq);
    mixed ^= mixed >> 33;
    mixed = mixed.wrapping_mul(0xff51afd7ed558ccd);
    mixed ^= mixed >> 33;
    let mut tail = String::with_capacity(5);
    for _ in 0..5 {
        tail.push(BASE36[(mixed % 36) as usize] as char);
        mixed /= 36;
    }
    format!("{prefix}-{}-{tail}", crate::db::kv::now_millis())
}

/// Unix 纪元天数 → 民用历 (年, 月, 日)。Howard Hinnant 算法。
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// JS 真值语义：null / 0 / "" / false 为假，其余（含数组与对象）为真。
pub fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}
