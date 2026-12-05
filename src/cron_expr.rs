//! cron 表达式的解析与下次触发，交给 cron crate（Quartz 风格）。
//!
//! 段格式：秒 分 时 日 月 周（可选第 7 段年），秒必填。
//! 周字段 1 = 周日 … 7 = 周六；日与周同时受限时取交集；夏令时缺口内的墙钟时刻跳过。
//! 这里只负责中文化错误信息，并把墙钟字段按本机时区解释。

use chrono::{DateTime, Local, TimeZone, Utc};
use cron::Schedule;
use std::str::FromStr;

pub fn parse(expression: &str) -> Result<Schedule, String> {
    let trimmed = expression.trim();

    Schedule::from_str(trimmed).map_err(|error| {
        // cron 的错误是"表达式 + 指示符 + 原因"的多行文本，剥掉回显与指示符只留原因
        let text = error.to_string();
        let reason = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .filter(|line| *line != trimmed)
            .filter(|line| !line.bytes().all(|byte| byte == b'^' || byte == b' '))
            .collect::<Vec<_>>()
            .join(" ");

        let reason = if reason.is_empty() {
            "字段数量或取值非法".to_string()
        } else {
            reason
        };

        format!("cron 表达式无法解析: {trimmed}（{reason}）")
    })
}

/// 严格晚于 from 的下一次触发（UTC），墙钟字段按本机时区解释。
pub fn next_after(schedule: &Schedule, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    next_after_in(schedule, from, &Local)
}

/// 同上，时区由调用方指定：测试用它把结果钉在固定偏移上，不依赖机器时区。
pub fn next_after_in<Tz: TimeZone>(
    schedule: &Schedule,
    from: DateTime<Utc>,
    timezone: &Tz,
) -> Option<DateTime<Utc>> {
    schedule
        .after(&from.with_timezone(timezone))
        .next()
        .map(|when| when.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    /// 固定按 UTC+8 计算，避免测试结果随机器/CI 的时区变化。
    fn fixed_offset() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    fn next(expr: &str, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let schedule = parse(expr).unwrap();
        next_after_in(&schedule, from, &fixed_offset())
    }

    #[test]
    fn accepts_six_fields_and_rejects_five() {
        assert!(parse("0 */5 * * * *").is_ok());

        let error = parse("*/5 * * * *").unwrap_err();
        assert!(error.contains("字段数量或取值非法"), "{error}");

        assert!(parse("not a cron").is_err());
    }

    #[test]
    fn next_is_strictly_after_the_given_instant() {
        // from 正好落在触发点上时取下一次
        assert_eq!(
            next("0 */5 * * * *", utc(2026, 12, 5, 0, 5)),
            Some(utc(2026, 12, 5, 0, 10))
        );
    }

    #[test]
    fn seconds_field_is_honored() {
        assert_eq!(
            next("*/5 * * * * *", utc(2026, 12, 5, 0, 0)),
            Some(utc(2026, 12, 5, 0, 0) + chrono::Duration::seconds(5))
        );
    }

    #[test]
    fn wall_clock_fields_follow_the_given_timezone() {
        // 本地 08:00 触发，UTC+8 下就是 00:00Z
        assert_eq!(
            next("0 0 8 * * *", utc(2026, 12, 5, 0, 0)),
            Some(utc(2026, 12, 6, 0, 0))
        );

        // 换成 UTC 解释，同一个表达式落在 08:00Z
        let schedule = parse("0 0 8 * * *").unwrap();
        assert_eq!(
            next_after_in(&schedule, utc(2026, 12, 5, 0, 0), &Utc),
            Some(utc(2026, 12, 5, 8, 0))
        );
    }

    #[test]
    fn dom_and_dow_are_intersected() {
        // 2027-02-01 既是 1 号又是周一；UTC+8 的 00:00 是前一天 16:00Z
        assert_eq!(
            next("0 0 0 1 * MON", utc(2026, 12, 5, 0, 0)),
            Some(utc(2027, 1, 31, 16, 0))
        );
    }

    #[test]
    fn weekday_one_is_sunday() {
        // cron crate 的周字段是 Quartz 编号：1 = 周日（UTC+8 的 00:00 是前一天 16:00Z）
        assert_eq!(
            next("0 0 0 * * 1", utc(2026, 12, 5, 0, 0)),
            Some(utc(2026, 12, 5, 16, 0))
        );
    }

    #[test]
    fn impossible_date_never_fires() {
        assert_eq!(next("0 0 0 31 2 *", utc(2026, 12, 5, 0, 0)), None);
    }
}
