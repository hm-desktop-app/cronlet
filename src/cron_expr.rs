//! cron 表达式的解析与下次触发，交给 cron crate（Quartz 风格）。
//!
//! 段格式：秒 分 时 日 月 周（可选第 7 段年），秒必填。
//! 周字段 1 = 周日 … 7 = 周六；日与周同时受限时取交集；夏令时缺口内的墙钟时刻跳过。
//! 这里只负责中文化错误信息，并把墙钟字段按本机时区解释。

use chrono::{DateTime, Duration, Local, LocalResult, Offset, TimeZone, Utc};
use cron::Schedule;
use std::str::FromStr;

/// 回拨窗口内最多重试几次。正常路径一次跳跃就落到窗口之外，这个上限只兜底
/// "没能定位重复区间"时逐秒推进的退路。
const MAX_RETRY_STEPS: usize = 3600;

pub fn parse(expression: &str) -> Result<Schedule, String> {
    let trimmed = expression.trim();
    let fields = trimmed.split_whitespace().count();

    // 只支持 6 段：年字段与 @daily 这类宏都不在配置契约里
    if fields != 6 {
        return Err(format!(
            "cron 需要 6 段（秒 分 时 日 月 周），实际 {fields} 段"
        ));
    }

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
    let mut floor = from;

    for _ in 0..MAX_RETRY_STEPS {
        let candidate = schedule.after(&floor.with_timezone(timezone)).next()?;
        let candidate = candidate.with_timezone(&Utc);

        if candidate > from {
            return Some(candidate);
        }

        // cron crate 在夏令时回拨的"重复小时"里返回靠前的那个实例，它必然早于 from。
        // 这类墙钟时刻只认靠前的实例、第二次经过不再触发，所以下一次合法触发只能落
        // 在重复窗口结束之后：整段跳过去，而不是逐秒再问一遍（每天只跑一次的任务
        // 在回拨窗口里要问上千次，而且都发生在调度锁内）。
        floor = match repeated_hour_end(floor, timezone) {
            Some(end) => end - Duration::seconds(1),
            None => floor + Duration::seconds(1),
        };
    }

    None
}

/// 回拨造成的重复窗口的结束时刻（UTC）：这一刻起的墙钟时刻不再有歧义。
///
/// 同一个墙钟时刻的两个 UTC 实例相差正好是偏移变化量，切换时刻落在两者之间：
/// 二分定位后，窗口结束 = 切换时刻 + 偏移变化量。
fn repeated_hour_end<Tz: TimeZone>(instant: DateTime<Utc>, timezone: &Tz) -> Option<DateTime<Utc>> {
    let local = instant.with_timezone(timezone).naive_local();
    let LocalResult::Ambiguous(first, second) = timezone.offset_from_local_datetime(&local) else {
        return None;
    };

    let one = first
        .fix()
        .from_local_datetime(&local)
        .single()?
        .with_timezone(&Utc);
    let other = second
        .fix()
        .from_local_datetime(&local)
        .single()?
        .with_timezone(&Utc);
    let (start, end) = if one <= other {
        (one, other)
    } else {
        (other, one)
    };
    let shift = end - start;

    let before = timezone.offset_from_utc_datetime(&start.naive_utc()).fix();
    let (mut low, mut high) = (start, end);

    while high - low > Duration::seconds(1) {
        let middle = low + (high - low) / 2;
        if timezone.offset_from_utc_datetime(&middle.naive_utc()).fix() == before {
            low = middle;
        } else {
            high = middle;
        }
    }

    Some(high + shift)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, LocalResult, NaiveDate, NaiveDateTime};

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
        assert!(error.contains("实际 5 段"), "{error}");

        // 年字段与宏不在配置契约里，段数直接卡掉
        assert!(parse("0 0 0 * * * 2030").unwrap_err().contains("实际 7 段"));
        assert!(parse("@daily").unwrap_err().contains("实际 1 段"));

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

    /// 2026 年按美国太平洋规则跳变：3-08 10:00Z 前拨、11-01 09:00Z 回拨。
    #[derive(Clone, Debug)]
    struct Pacific;

    fn pst() -> FixedOffset {
        FixedOffset::west_opt(8 * 3600).unwrap()
    }

    fn pdt() -> FixedOffset {
        FixedOffset::west_opt(7 * 3600).unwrap()
    }

    impl TimeZone for Pacific {
        type Offset = FixedOffset;

        fn from_offset(_: &FixedOffset) -> Self {
            Pacific
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<Self::Offset> {
            self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).unwrap())
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
            self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
        }

        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<Self::Offset> {
            let candidates = [pst(), pdt()]
                .into_iter()
                .filter(|offset| {
                    let utc = *local - *offset;
                    self.offset_from_utc_datetime(&utc) == *offset
                })
                .collect::<Vec<_>>();

            match candidates[..] {
                [] => LocalResult::None,
                [only] => LocalResult::Single(only),
                [a, b] => {
                    // 偏移更大的那个对应更早的 UTC 瞬时
                    if a.local_minus_utc() > b.local_minus_utc() {
                        LocalResult::Ambiguous(a, b)
                    } else {
                        LocalResult::Ambiguous(b, a)
                    }
                }
                _ => unreachable!(),
            }
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
            let start = NaiveDate::from_ymd_opt(2026, 3, 8)
                .unwrap()
                .and_hms_opt(10, 0, 0)
                .unwrap();
            let end = NaiveDate::from_ymd_opt(2026, 11, 1)
                .unwrap()
                .and_hms_opt(9, 0, 0)
                .unwrap();

            if *utc >= start && *utc < end {
                pdt()
            } else {
                pst()
            }
        }
    }

    #[test]
    fn repeated_hour_never_returns_a_past_instant() {
        let schedule = parse("0 30 1 * * *").unwrap();
        // 09:00Z = 01:00 PST，回拨之后的第二次经过这个墙钟
        let from = utc(2026, 11, 1, 9, 0);

        let next = next_after_in(&schedule, from, &Pacific).unwrap();
        assert!(next > from, "{next} 不晚于 {from}");
        // 重复小时按墙钟只算一次，所以下一次是第二天的 01:30 PST
        assert_eq!(next, utc(2026, 11, 2, 9, 30));
    }

    #[test]
    fn per_second_task_does_not_stall_in_the_repeated_hour() {
        let schedule = parse("* * * * * *").unwrap();
        let from = utc(2026, 11, 1, 9, 0);

        let next = next_after_in(&schedule, from, &Pacific).unwrap();
        assert!(next > from, "{next} 不晚于 {from}");
        // 02:00:00 PST，重复小时整段没有可用的未来时刻
        assert_eq!(next, utc(2026, 11, 1, 10, 0));
    }

    #[test]
    fn gap_is_skipped_entirely() {
        let schedule = parse("0 30 2 * * *").unwrap();
        // 03-08 01:30 PST，02:30 这个墙钟当天不存在
        assert_eq!(
            next_after_in(&schedule, utc(2026, 3, 8, 9, 30), &Pacific),
            Some(utc(2026, 3, 9, 9, 30))
        );
    }

    #[test]
    fn repeated_hour_window_ends_one_shift_after_the_transition() {
        // 09:00Z 是第二次经过 01:00 的开始，重复窗口到 10:00Z 才结束
        assert_eq!(
            repeated_hour_end(utc(2026, 11, 1, 9, 0), &Pacific),
            Some(utc(2026, 11, 1, 10, 0))
        );

        // 窗口之外没有歧义
        assert_eq!(repeated_hour_end(utc(2026, 11, 1, 12, 0), &Pacific), None);
    }

    #[test]
    fn last_wall_clock_minute_of_the_repeated_hour_fires_once() {
        let schedule = parse("0 59 1 * * *").unwrap();
        let from = utc(2026, 11, 1, 9, 0);

        // 靠前的那次 01:59 已经过去，第二次经过不再触发，下一次是第二天
        assert_eq!(
            next_after_in(&schedule, from, &Pacific),
            Some(utc(2026, 11, 2, 9, 59))
        );
    }
}
