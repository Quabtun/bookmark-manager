//! 中文拼音首字母。
//!
//! 目标：让 `query_fts("kyzg")` 能命中「开源中国」这类标题，满足万级书签的
//! 拼音首字母过滤，**不引入**几十万条的拼音词库。
//!
//! 实现依据：GB2312 一级汉字按拼音排序，其区位码区间与声母一一对应。
//! 因此只需把汉字编码成 GBK 双字节，再对照 23 个声母边界即可得到首字母。
//! 覆盖 GB2312 一级字库（3755 个常用汉字），二级字库与生僻字返回 `None`
//! （退化为只能用汉字本身检索，不影响正确性）。

use encoding_rs::GBK;

/// GB2312 一级汉字声母边界（码位 → 声母）。
/// 注意没有 i / u / v 开头的拼音，这是汉语拼音的固有特性。
const BOUNDS: [(u16, char); 23] = [
    (0xB0A1, 'a'),
    (0xB0C5, 'b'),
    (0xB2C1, 'c'),
    (0xB4EE, 'd'),
    (0xB6EA, 'e'),
    (0xB7A2, 'f'),
    (0xB8C1, 'g'),
    (0xB9FE, 'h'),
    (0xBBF7, 'j'),
    (0xBFA6, 'k'),
    (0xC0AC, 'l'),
    (0xC2E8, 'm'),
    (0xC4C3, 'n'),
    (0xC5B6, 'o'),
    (0xC5BE, 'p'),
    (0xC6DA, 'q'),
    (0xC8BB, 'r'),
    (0xC8F6, 's'),
    (0xCBFA, 't'),
    (0xCDDA, 'w'),
    (0xCEF4, 'x'),
    (0xD1B9, 'y'),
    (0xD4D1, 'z'),
];

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// 单个汉字的拼音首字母。
pub fn initial_of(ch: char) -> Option<char> {
    if !is_cjk(ch) {
        return None;
    }
    let mut buf = [0u8; 4];
    let text = ch.encode_utf8(&mut buf);
    let (bytes, _, had_errors) = GBK.encode(text);
    if had_errors || bytes.len() != 2 {
        return None;
    }
    let code = ((bytes[0] as u16) << 8) | bytes[1] as u16;
    if !(0xB0A1..=0xD7F9).contains(&code) {
        return None;
    }
    let mut letter = 'a';
    for (bound, candidate) in BOUNDS {
        if code >= bound {
            letter = candidate;
        } else {
            break;
        }
    }
    Some(letter)
}

/// 把一段文本压成「检索用拼音串」：
/// ASCII 字母数字原样保留（小写），汉字取首字母，其它字符变成分隔空格。
pub fn initials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_space = false;
            continue;
        }
        if let Some(letter) = initial_of(ch) {
            out.push(letter);
            last_space = false;
            continue;
        }
        if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_words_become_initials() {
        assert_eq!(initials("开源中国"), "kyzg");
        assert_eq!(initials("知乎"), "zh");
        assert_eq!(initials("GitHub"), "github");
        assert_eq!(initials("稀土掘金"), "xtjj");
    }

    #[test]
    fn non_chinese_is_preserved() {
        assert_eq!(initials("https://example.com/a"), "https example com a");
        assert_eq!(initials(""), "");
    }
}
