//! 使用情况统计：全部由本地历史表推导，不联网。
//!
//! 与原版「使用情况」页对齐的指标：录入字符、使用时长、平均速度、使用次数、
//! 口述/翻译占比，以及最近 86 天的打卡热力图。

use chrono::{Datelike, Duration, Local, TimeZone};
use serde::Serialize;

use crate::history::{DisplayMode, HistoryEntry};

/// 汇总指标。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total_characters: i64,
    pub total_duration_ms: i64,
    pub count: i64,
    pub dictate_characters: i64,
    pub translate_characters: i64,
    pub ask_characters: i64,
    /// 平均速度（字/分钟），时长不足时回退 0。
    pub average_speed: i64,
}

impl UsageSummary {
    /// 口述占比（0–100）。
    pub fn dictate_percent(&self) -> i64 {
        percent(self.dictate_characters, self.total_characters)
    }

    pub fn translate_percent(&self) -> i64 {
        percent(self.translate_characters, self.total_characters)
    }

    /// 平均速度不足以计算时（无时长数据）用字符数/次数估算。
    pub fn speed_or_estimate(&self) -> i64 {
        if self.average_speed > 0 {
            return self.average_speed;
        }
        if self.count > 0 {
            // 假设单次平均 3 秒
            return self.total_characters * 60 / (self.count * 3).max(1);
        }
        0
    }
}

fn percent(part: i64, total: i64) -> i64 {
    if total <= 0 {
        0
    } else {
        ((part as f64 / total as f64) * 100.0).round() as i64
    }
}

/// 汇总一批历史条目。
pub fn summarize(entries: &[HistoryEntry]) -> UsageSummary {
    let mut s = UsageSummary::default();
    for entry in entries {
        s.total_characters += entry.characters.max(0);
        s.total_duration_ms += entry.duration_ms.unwrap_or(0).max(0);
        s.count += 1;
        match entry.display_mode {
            DisplayMode::Dictate => s.dictate_characters += entry.characters.max(0),
            DisplayMode::Translate => s.translate_characters += entry.characters.max(0),
            DisplayMode::Ask => s.ask_characters += entry.characters.max(0),
            DisplayMode::Other => {}
        }
    }
    if s.total_duration_ms > 0 {
        s.average_speed =
            (s.total_characters as f64 * 60_000.0 / s.total_duration_ms as f64).round() as i64;
    }
    s
}

/// 一天的打卡数据。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DayCount {
    /// 当天 0 点的时间戳（毫秒）。
    pub day_start_ms: i64,
    pub characters: i64,
    pub count: i64,
}

/// 最近 `days` 天的每日字符数（含今天，按时间升序）。
pub fn daily_counts(entries: &[HistoryEntry], days: i64) -> Vec<DayCount> {
    let days = days.clamp(1, 366);
    let today = Local::now().date_naive();
    let start = today - Duration::days(days - 1);
    let mut buckets: Vec<DayCount> = (0..days)
        .map(|i| {
            let date = start + Duration::days(i);
            let day_start_ms = Local
                .from_local_datetime(&date.and_hms_opt(0, 0, 0).expect("0 点合法"))
                .single()
                .map(|dt| dt.timestamp_millis())
                .unwrap_or(0);
            DayCount {
                day_start_ms,
                characters: 0,
                count: 0,
            }
        })
        .collect();

    for entry in entries {
        let Some(ts) = Local.timestamp_millis_opt(entry.sort_time).single() else {
            continue;
        };
        let date = ts.date_naive();
        let offset = (date - start).num_days();
        if offset >= 0 && offset < days {
            let slot = &mut buckets[offset as usize];
            slot.characters += entry.characters.max(0);
            slot.count += 1;
        }
    }
    buckets
}

/// 最长连续打卡天数（以「当天有记录」为准）。
pub fn longest_streak(entries: &[HistoryEntry]) -> i64 {
    use std::collections::BTreeSet;
    let mut days: BTreeSet<i64> = BTreeSet::new();
    for entry in entries {
        if let Some(ts) = Local.timestamp_millis_opt(entry.sort_time).single() {
            days.insert(ts.date_naive().num_days_from_ce() as i64);
        }
    }
    let mut best = 0;
    let mut current = 0;
    let mut previous: Option<i64> = None;
    for day in days {
        current = match previous {
            Some(prev) if day == prev + 1 => current + 1,
            _ => 1,
        };
        best = best.max(current);
        previous = Some(day);
    }
    best
}

/// 把毫秒时长格式化成 `7h33min` / `33min` / `42s`。
pub fn format_duration(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 60_000 {
        let seconds = ((ms + 999) / 1000).max(1);
        return format!("{}s", seconds);
    }
    let minutes = ms / 60_000;
    let hours = minutes / 60;
    let rest = minutes % 60;
    if hours > 0 {
        format!("{}h{}min", hours, rest)
    } else {
        format!("{}min", rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{DisplayMode, HistoryEntry};

    fn entry(
        mode: DisplayMode,
        chars: i64,
        duration_ms: Option<i64>,
        sort_time: i64,
    ) -> HistoryEntry {
        HistoryEntry {
            account: "a".into(),
            id: format!("id-{}-{}", chars, sort_time),
            sort_time,
            mode: mode.key().into(),
            display_mode: mode,
            characters: chars,
            duration_ms,
            primary: "文本".into(),
            secondary: None,
            failed: false,
            partial: false,
            audio_file: None,
        }
    }

    #[test]
    fn summarize_counts_and_speed() {
        let now = Local::now().timestamp_millis();
        let entries = vec![
            entry(DisplayMode::Dictate, 100, Some(60_000), now),
            entry(DisplayMode::Translate, 50, Some(30_000), now),
            entry(DisplayMode::Ask, 10, None, now),
        ];
        let s = summarize(&entries);
        assert_eq!(s.total_characters, 160);
        assert_eq!(s.count, 3);
        assert_eq!(s.total_duration_ms, 90_000);
        assert_eq!(s.dictate_percent(), 63); // 100/160
        assert_eq!(s.translate_percent(), 31); // 50/160
        assert_eq!(s.average_speed, 107); // 160 字 / 1.5 分钟
    }

    #[test]
    fn empty_summary_is_zero() {
        let s = summarize(&[]);
        assert_eq!(s.total_characters, 0);
        assert_eq!(s.dictate_percent(), 0);
        assert_eq!(s.speed_or_estimate(), 0);
    }

    #[test]
    fn daily_counts_buckets_today() {
        let now = Local::now().timestamp_millis();
        let entries = vec![
            entry(DisplayMode::Dictate, 30, Some(1000), now),
            entry(DisplayMode::Dictate, 20, Some(1000), now),
        ];
        let days = daily_counts(&entries, 7);
        assert_eq!(days.len(), 7);
        assert_eq!(days[6].characters, 50);
        assert_eq!(days[6].count, 2);
    }

    #[test]
    fn streak_counts_consecutive_days() {
        let now = Local::now();
        let day_ms = 86_400_000;
        let entries = vec![
            entry(DisplayMode::Dictate, 1, None, now.timestamp_millis()),
            entry(
                DisplayMode::Dictate,
                1,
                None,
                now.timestamp_millis() - day_ms,
            ),
            entry(
                DisplayMode::Dictate,
                1,
                None,
                now.timestamp_millis() - 2 * day_ms,
            ),
            entry(
                DisplayMode::Dictate,
                1,
                None,
                now.timestamp_millis() - 5 * day_ms,
            ),
        ];
        assert_eq!(longest_streak(&entries), 3);
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(format_duration(0), "1s");
        assert_eq!(format_duration(999), "1s");
        assert_eq!(format_duration(42_000), "42s");
        assert_eq!(format_duration(33 * 60_000), "33min");
        assert_eq!(format_duration((7 * 60 + 33) * 60_000), "7h33min");
    }
}
