//! `.lrc` 歌词解析模块（自动识别 UTF-8 / GB18030 编码，兼容单行多时间戳与双语同时间戳）。

use encoding_rs::GB18030;
use serde::Serialize;

/// 单行带时间戳的歌词条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LrcLine {
    /// 相对音频开头的偏移毫秒数。
    pub time_ms: u64,
    /// 歌词正文。
    pub text: String,
}

fn decode_lrc_text(raw: &[u8]) -> String {
    let trimmed = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    if let Ok(utf8) = std::str::from_utf8(trimmed) {
        return utf8.to_owned();
    }
    let (decoded, _, _) = GB18030.decode(trimmed);
    decoded.into_owned()
}

fn parse_timestamp_ms(tag: &str) -> Option<u64> {
    let (min_part, rest) = tag.trim().split_once(':')?;
    if min_part.is_empty() || !min_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let minutes = min_part.parse::<u64>().ok()?;
    let (sec_part, frac_part) = match rest.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => rest
            .split_once(':')
            .map_or((rest, None), |(s, f)| (s, Some(f))),
    };
    if sec_part.is_empty() || !sec_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds = sec_part.parse::<u64>().ok()?;
    let millis = match frac_part {
        None => 0_u64,
        Some(f) if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) => return None,
        Some(f) => {
            let take = f.len().min(3);
            let mut val = f[..take].parse::<u64>().ok()?;
            if take == 1 {
                val *= 100;
            } else if take == 2 {
                val *= 10;
            }
            val
        }
    };
    Some(
        minutes
            .saturating_mul(60_000)
            .saturating_add(seconds.saturating_mul(1_000))
            .saturating_add(millis),
    )
}

/// 解析 `.lrc` 原始字节流为按时间升序排列的歌词行列表。
#[must_use]
pub fn parse_lrc_bytes(raw: &[u8]) -> Vec<LrcLine> {
    let content = decode_lrc_text(raw);
    let mut lines = Vec::new();

    for raw_line in content.lines() {
        let mut rest = raw_line.trim();
        let mut timestamps = Vec::new();

        while let Some(after_open) = rest.strip_prefix('[') {
            let Some(close_idx) = after_open.find(']') else {
                break;
            };
            let tag = &after_open[..close_idx];
            if let Some(ms) = parse_timestamp_ms(tag) {
                timestamps.push(ms);
                rest = after_open[close_idx + 1..].trim_start();
            } else {
                // 跳过 [ar:...] / [ti:...] 等元数据标签。
                rest = "";
                break;
            }
        }

        let lyric = rest.trim();
        if timestamps.is_empty() || lyric.is_empty() {
            continue;
        }
        for time_ms in timestamps {
            lines.push(LrcLine {
                time_ms,
                text: lyric.to_owned(),
            });
        }
    }

    lines.sort_by_key(|line| line.time_ms);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_utf8_multi_timestamp_and_metadata() {
        let raw = "\u{feff}[ti:测试曲]\n[00:12.30][01:02.5]副歌\n[00:05.125]前奏\n".as_bytes();
        let parsed = parse_lrc_bytes(raw);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].time_ms, 5_125);
        assert_eq!(parsed[0].text, "前奏");
        assert_eq!(parsed[1].time_ms, 12_300);
        assert_eq!(parsed[1].text, "副歌");
        assert_eq!(parsed[2].time_ms, 62_500);
        assert_eq!(parsed[2].text, "副歌");
    }

    #[test]
    fn decodes_gbk_lyrics_cleanly() {
        let (encoded, _, _) = GB18030.encode("[00:01.00]中文歌词测试\n");
        let parsed = parse_lrc_bytes(encoded.as_ref());
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].text, "中文歌词测试");
    }
}
