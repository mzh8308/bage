//! 历史记录的展示层模型：把 `history` 行的 `item` JSON 尽力解析成「原文 / 译文」。
//!
//! 原版 `item` 是前端自定义 JSON，字段并无稳定契约。本模块的策略是：
//! 1. 先按模式优先级查找已知键名（`sourceText`、`transcript`、`translation` 等）；
//! 2. 找不到时退化为「最长的、看起来像自然语言的字符串」；
//! 3. 任何异常结构都只返回空文本，绝不 panic（UI 会展示占位文案）。

use serde_json::Value;

use crate::store::HistoryRow;

/// 用户可见的模式标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    Dictate,
    Translate,
    Ask,
    Other,
}

impl DisplayMode {
    pub fn from_mode(mode: &str) -> Self {
        match mode.trim().to_ascii_lowercase().as_str() {
            "dictate" | "dictation" | "polish" | "口述" => DisplayMode::Dictate,
            "translate" | "translation" | "翻译" => DisplayMode::Translate,
            "ask" | "qa" | "问答" => DisplayMode::Ask,
            _ => DisplayMode::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DisplayMode::Dictate => "口述",
            DisplayMode::Translate => "翻译",
            DisplayMode::Ask => "问答",
            DisplayMode::Other => "记录",
        }
    }

    /// 筛选分类键（与设置里的 `选择题`/筛选器一致）。
    pub fn key(self) -> &'static str {
        match self {
            DisplayMode::Dictate => "dictate",
            DisplayMode::Translate => "translate",
            DisplayMode::Ask => "ask",
            DisplayMode::Other => "other",
        }
    }
}

/// `item` 的解析结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemText {
    /// 主文本（口述原文 / 翻译原文）。
    pub primary: String,
    /// 次文本（译文）。
    pub secondary: Option<String>,
    /// 是否标记为失败（原版会展示「暂时无法完成」一类提示）。
    pub failed: bool,
    /// 是否标记为内容不完整。
    pub partial: bool,
}

const SOURCE_KEYS: &[&str] = &[
    "sourceText",
    "transcript",
    "asrText",
    "rawAsrText",
    "recognizedText",
    "finalText",
    "polishedText",
    "plainText",
    "text",
    "content",
];

const TARGET_KEYS: &[&str] = &[
    "translation",
    "translatedText",
    "targetText",
    "translationText",
    "resultText",
    "outputText",
    "result",
];

/// 按已知键名在 JSON 中查找第一个非空字符串（深度优先，限 4 层）。
fn find_string(value: &Value, keys: &[&str], depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::Object(map) => {
            for key in keys {
                if let Some(Value::String(s)) = map.get(*key) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            // 已知键可能嵌套在 result / data / payload 里
            for key in ["result", "data", "payload", "content", "output"] {
                if let Some(inner) = map.get(key) {
                    if let Some(found) = find_string(inner, keys, depth + 1) {
                        return Some(found);
                    }
                }
            }
            for inner in map.values() {
                if inner.is_object() {
                    if let Some(found) = find_string(inner, keys, depth + 1) {
                        return Some(found);
                    }
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(|v| find_string(v, keys, depth + 1)),
        _ => None,
    }
}

/// 检查某个布尔/状态字段。
fn find_flag(value: &Value, keys: &[&str], depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    match value {
        Value::Object(map) => {
            for key in keys {
                match map.get(*key) {
                    Some(Value::Bool(true)) => return true,
                    Some(Value::String(s)) if s.eq_ignore_ascii_case("failed") => return true,
                    _ => {}
                }
            }
            map.values()
                .filter(|v| v.is_object() || v.is_array())
                .any(|v| find_flag(v, keys, depth + 1))
        }
        Value::Array(items) => items.iter().any(|v| find_flag(v, keys, depth + 1)),
        _ => false,
    }
}

/// 兜底：在 JSON 里找最长的、像自然语言的字符串（排除 id/url/uuid）。
fn longest_natural_string(value: &Value, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    let mut best: Option<String> = None;
    let mut consider = |s: &str| {
        let t = s.trim();
        if t.len() < 2 || t.starts_with("http") || t.contains("://") {
            return;
        }
        // uuid / 路径 / 纯十六进制 / 纯 ASCII 标识符跳过
        if t.contains('/') || t.contains('\\') || t.starts_with("account-") {
            return;
        }
        if t.len() >= 32 && t.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            return;
        }
        if t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            && t.len() > 12
        {
            return;
        }
        if best.as_ref().map(|b| b.len()).unwrap_or(0) < t.len() {
            best = Some(t.to_string());
        }
    };
    match value {
        Value::String(s) => consider(s),
        Value::Object(map) => {
            for (key, inner) in map {
                let lower = key.to_ascii_lowercase();
                if lower == "id"
                    || lower.ends_with("id")
                    || lower == "traceid"
                    || lower.contains("file")
                    || lower.contains("path")
                    || lower.contains("audio")
                    || lower == "account"
                {
                    continue;
                }
                if let Some(found) = longest_natural_string(inner, depth + 1) {
                    consider(&found);
                }
            }
        }
        Value::Array(items) => {
            for inner in items {
                if let Some(found) = longest_natural_string(inner, depth + 1) {
                    consider(&found);
                }
            }
        }
        _ => {}
    }
    best
}

/// 解析 `item` JSON；解析失败时返回默认值。
pub fn parse_item(item: &str) -> ItemText {
    let Ok(value) = serde_json::from_str::<Value>(item) else {
        // 极少数旧记录可能直接存纯文本
        let trimmed = item.trim();
        return ItemText {
            primary: if trimmed.is_empty() {
                String::new()
            } else {
                trimmed.to_string()
            },
            ..Default::default()
        };
    };

    let failed = find_flag(&value, &["failed", "isFailed", "status", "error"], 0);
    let partial = find_flag(&value, &["partial", "incomplete", "truncated"], 0);

    let source = find_string(&value, SOURCE_KEYS, 0);
    let target = find_string(&value, TARGET_KEYS, 0);

    let (primary, secondary) = match (source, target) {
        (Some(s), Some(t)) if s != t => (s, Some(t)),
        (Some(s), _) => (s, None),
        (None, Some(t)) => (t, None),
        (None, None) => (longest_natural_string(&value, 0).unwrap_or_default(), None),
    };

    ItemText {
        primary,
        secondary,
        failed,
        partial,
    }
}

/// 历史记录（UI 直接消费的形态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub account: String,
    pub id: String,
    pub sort_time: i64,
    pub mode: String,
    pub display_mode: DisplayMode,
    pub characters: i64,
    pub duration_ms: Option<i64>,
    pub primary: String,
    pub secondary: Option<String>,
    pub failed: bool,
    pub partial: bool,
    pub audio_file: Option<String>,
}

/// 把 SQLite `history.sort_time` 归一化为毫秒时间戳。
/// 原版使用 16 位微秒时间戳（如 `1797581498699000`），旧版/单测可能用 13 位毫秒。
pub fn sort_time_to_millis(raw: i64) -> i64 {
    if raw.abs() >= 100_000_000_000_000 {
        raw / 1_000
    } else {
        raw
    }
}

impl HistoryEntry {
    pub fn from_row(row: &HistoryRow) -> Self {
        let parsed = parse_item(&row.item);
        Self {
            account: row.account.clone(),
            id: row.id.clone(),
            sort_time: sort_time_to_millis(row.sort_time),
            display_mode: DisplayMode::from_mode(&row.mode),
            mode: row.mode.clone(),
            characters: row.characters,
            duration_ms: row.duration_ms,
            primary: parsed.primary,
            secondary: parsed.secondary,
            failed: parsed.failed,
            partial: parsed.partial,
            audio_file: row.audio_file.clone(),
        }
    }

    /// 用于列表搜索的小写文本。
    pub fn search_text(&self) -> String {
        let mut s = self.primary.clone();
        if let Some(second) = &self.secondary {
            s.push(' ');
            s.push_str(second);
        }
        s.to_lowercase()
    }
}

/// 把条目按「日期分组」：返回 (日期标签, 该组条目)。条目须已按时间倒序。
pub fn group_by_day(entries: &[HistoryEntry]) -> Vec<(String, Vec<HistoryEntry>)> {
    let mut out: Vec<(String, Vec<HistoryEntry>)> = Vec::new();
    for entry in entries {
        let label = day_label(entry.sort_time);
        match out.last_mut() {
            Some((last_label, items)) if *last_label == label => items.push(entry.clone()),
            _ => out.push((label, vec![entry.clone()])),
        }
    }
    out
}

/// 日期分组标签：今天 / 昨天 / `M月D日`（跨年补年份）。
pub fn day_label(sort_time_ms: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(ts) = Local
        .timestamp_millis_opt(sort_time_to_millis(sort_time_ms))
        .single()
    else {
        return "未知时间".to_string();
    };
    let today = Local::now().date_naive();
    let date = ts.date_naive();
    if date == today {
        "今天".to_string()
    } else if Some(date) == today.pred_opt() {
        "昨天".to_string()
    } else if date.year() != today.year() {
        format!("{}年{}月{}日", date.year(), date.month(), date.day())
    } else {
        format!("{}月{}日", date.month(), date.day())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(mode: &str, item: &str) -> HistoryRow {
        HistoryRow {
            account: "acct".into(),
            id: "id-1".into(),
            sort_time: 1_700_000_000_000,
            mode: mode.into(),
            characters: 6,
            duration_ms: Some(2000),
            utterance_id: None,
            audio_file: None,
            item: item.into(),
        }
    }

    #[test]
    fn parses_nested_source_and_translation() {
        let item = r#"{"id":"x","result":{"sourceText":"你好，很高兴认识你","translation":"Hi, nice to meet you."}}"#;
        let parsed = parse_item(item);
        assert_eq!(parsed.primary, "你好，很高兴认识你");
        assert_eq!(parsed.secondary.as_deref(), Some("Hi, nice to meet you."));
        assert!(!parsed.failed);
    }

    #[test]
    fn parses_flat_text() {
        let parsed = parse_item(r#"{"text":"嗨，你好。","mode":"dictate"}"#);
        assert_eq!(parsed.primary, "嗨，你好。");
        assert!(parsed.secondary.is_none());
    }

    #[test]
    fn detects_failed_and_partial() {
        let parsed =
            parse_item(r#"{"text":"客户问我们今天能不能交付","partial":true,"status":"failed"}"#);
        assert!(parsed.partial);
        assert!(parsed.failed);
    }

    #[test]
    fn falls_back_to_longest_string_ignoring_ids() {
        let item = r#"{"id":"9f8b1c2d3e4f5a6b7c8d9e0f1a2b3c4d","traceId":"abcdefabcdefabcdefabcdef","payload":"这是兜底识别的正文内容"}"#;
        let parsed = parse_item(item);
        assert_eq!(parsed.primary, "这是兜底识别的正文内容");
    }

    #[test]
    fn invalid_json_falls_back_to_raw_text() {
        let parsed = parse_item("不是 JSON 的纯文本");
        assert_eq!(parsed.primary, "不是 JSON 的纯文本");
    }

    #[test]
    fn entry_maps_mode_and_labels() {
        let entry = HistoryEntry::from_row(&row(
            "translate",
            r#"{"sourceText":"你好","translation":"Hello"}"#,
        ));
        assert_eq!(entry.display_mode, DisplayMode::Translate);
        assert_eq!(entry.display_mode.label(), "翻译");
        assert_eq!(entry.primary, "你好");
        assert!(entry.search_text().contains("hello"));
    }

    #[test]
    fn parses_pipeline_translation_item_with_raw_and_result() {
        let item = r#"{"id":"x","mode":"translate","text":"Hello","rawAsrText":"你好","resultText":"Hello"}"#;
        let parsed = parse_item(item);
        assert_eq!(parsed.primary, "你好", "原文应取 rawAsrText");
        assert_eq!(
            parsed.secondary.as_deref(),
            Some("Hello"),
            "译文应取 resultText"
        );
    }

    #[test]
    fn groups_by_day_labels() {
        let mut a = HistoryEntry::from_row(&row("dictate", r#"{"text":"A"}"#));
        a.sort_time = chrono::Local::now().timestamp_millis();
        let mut b = a.clone();
        b.id = "id-2".into();
        b.sort_time = a.sort_time - 86_400_000;
        let groups = group_by_day(&[a, b]);
        assert_eq!(groups[0].0, "今天");
        assert_eq!(groups[1].0, "昨天");
    }
}
