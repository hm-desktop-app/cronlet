//! 5 段 / 6 段 cron 表达式解析与下次触发计算。
//!
//! 语义对齐 Cronos 0.13（Cronlet 的 .NET 实现）：
//! - 5 段为 "分 时 日 月 周"，6 段在最前面多一个"秒"
//! - 日与周同时受限时取交集（AND），不是 Vixie cron 的并集
//! - 周字段 0 和 7 都表示周日，支持 SUN..SAT 与 JAN..DEC
//! - 支持 @yearly/@monthly/@weekly/@daily/@hourly 宏

use chrono::{DateTime, Datelike, Local, LocalResult, NaiveDate, TimeZone, Utc};

/// 一次搜索最多看多少天。2 月 29 日最长要等 8 年，取 8 年 + 1 天。
const MAX_SEARCH_DAYS: i64 = 366 * 8 + 1;

const MONTH_NAMES: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const DAY_NAMES: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

/// 一个 cron 字段的位图。位下标就是字段取值本身。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Field(u64);

impl Field {
    fn new() -> Self {
        Field(0)
    }

    fn set(&mut self, value: u32) {
        self.0 |= 1 << value;
    }

    fn contains(&self, value: u32) -> bool {
        self.0 & (1 << value) != 0
    }

    fn ascending(&self) -> impl Iterator<Item = u32> + '_ {
        (0..64u32).filter(move |v| self.contains(*v))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronExpr {
    seconds: Field,
    minutes: Field,
    hours: Field,
    days_of_month: Field,
    months: Field,
    days_of_week: Field,
    dom_restricted: bool,
    dow_restricted: bool,
}

impl CronExpr {
    /// 解析表达式。出错时返回给用户看的中文错误信息。
    pub fn parse(expression: &str) -> Result<Self, String> {
        let text = expand_macro(expression)?;
        let fields: Vec<&str> = text.split_whitespace().collect();

        let (seconds, minutes, hours, dom, months, dow) = match fields.len() {
            5 => ("0", fields[0], fields[1], fields[2], fields[3], fields[4]),
            6 => (
                fields[0], fields[1], fields[2], fields[3], fields[4], fields[5],
            ),
            n => return Err(format!("cron 需要 5 段或 6 段，实际 {n} 段")),
        };

        let seconds = parse_field(seconds, 0, 59, &[])?;
        let minutes = parse_field(minutes, 0, 59, &[])?;
        let hours = parse_field(hours, 0, 23, &[])?;
        let (days_of_month, dom_restricted) = parse_field_restricted(dom, 1, 31, &[])?;
        let months = parse_field(months, 1, 12, &MONTH_NAMES)?;

        // 周字段先按 0..7 解析，再把 7 折到 0（都是周日）
        let (days_of_week_raw, dow_restricted) = parse_field_restricted(dow, 0, 7, &DAY_NAMES)?;
        let mut days_of_week = Field::new();
        for value in days_of_week_raw.ascending() {
            days_of_week.set(value % 7);
        }

        Ok(CronExpr {
            seconds,
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_restricted,
            dow_restricted,
        })
    }

    /// 严格晚于 from 的下一次触发时间（UTC），按本机时区解释 cron 的墙钟字段。
    pub fn next_after(&self, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.next_after_in(from, &Local)
    }

    /// 同上，但由调用方指定时区：测试用它把结果钉在固定偏移上，不依赖机器时区。
    pub fn next_after_in<Tz: TimeZone>(
        &self,
        from: DateTime<Utc>,
        timezone: &Tz,
    ) -> Option<DateTime<Utc>> {
        let start = from.with_timezone(timezone).naive_local();
        let mut date = start.date();

        for _ in 0..MAX_SEARCH_DAYS {
            if self.months.contains(date.month())
                && self.day_matches(date)
                && let Some(found) = self.first_time_on(date, &start, from, timezone)
            {
                return Some(found);
            }

            date = date.succ_opt()?;
        }

        None
    }

    fn day_matches(&self, date: NaiveDate) -> bool {
        let dom_ok = self.days_of_month.contains(date.day());
        let dow_ok = self
            .days_of_week
            .contains(date.weekday().num_days_from_sunday());

        match (self.dom_restricted, self.dow_restricted) {
            (true, true) => dom_ok && dow_ok,
            (true, false) => dom_ok,
            (false, true) => dow_ok,
            (false, false) => true,
        }
    }

    /// 枚举这一天里匹配的时间，返回第一个严格晚于 from 的时刻。
    fn first_time_on<Tz: TimeZone>(
        &self,
        date: NaiveDate,
        start: &chrono::NaiveDateTime,
        from: DateTime<Utc>,
        timezone: &Tz,
    ) -> Option<DateTime<Utc>> {
        for hour in self.hours.ascending() {
            for minute in self.minutes.ascending() {
                for second in self.seconds.ascending() {
                    let naive = date.and_hms_opt(hour, minute, second)?;

                    // 第一天只保留晚于起始时刻的候选
                    if naive < *start {
                        continue;
                    }

                    let candidate = match timezone.from_local_datetime(&naive) {
                        LocalResult::Single(dt) => Some(dt.with_timezone(&Utc)),
                        LocalResult::Ambiguous(earlier, later) => {
                            let first = earlier.with_timezone(&Utc);
                            let second = later.with_timezone(&Utc);
                            Some(if first > from { first } else { second })
                        }
                        // 夏令时跳过的本地时间不存在
                        LocalResult::None => None,
                    };

                    if let Some(utc) = candidate
                        && utc > from
                    {
                        return Some(utc);
                    }
                }
            }
        }

        None
    }
}

fn expand_macro(expression: &str) -> Result<String, String> {
    let trimmed = expression.trim();

    let expanded = match trimmed.to_ascii_lowercase().as_str() {
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        _ if trimmed.starts_with('@') => {
            return Err(format!("无法识别的 cron 宏: {trimmed}"));
        }
        _ => return Ok(trimmed.to_string()),
    };

    Ok(expanded.to_string())
}

fn parse_field_restricted(
    spec: &str,
    min: u32,
    max: u32,
    names: &[&str],
) -> Result<(Field, bool), String> {
    let restricted = spec.trim() != "*";
    Ok((parse_field(spec, min, max, names)?, restricted))
}

fn parse_field(spec: &str, min: u32, max: u32, names: &[&str]) -> Result<Field, String> {
    let mut field = Field::new();

    for item in spec.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return Err(format!("cron 字段里有多余的逗号: {spec}"));
        }

        let has_step = item.contains('/');
        let (base, step) = match item.split_once('/') {
            Some((base, step)) => {
                let step: u32 = step
                    .parse()
                    .map_err(|_| format!("cron 步长不是数字: {item}"))?;
                if step == 0 {
                    return Err(format!("cron 步长不能为 0: {item}"));
                }
                (base.trim(), step)
            }
            None => (item, 1),
        };

        let (low, high) = if base == "*" {
            (min, max)
        } else if let Some((left, right)) = base.split_once('-') {
            (
                parse_value(left, names, min, max)?,
                parse_value(right, names, min, max)?,
            )
        } else {
            let value = parse_value(base, names, min, max)?;
            // 单个值带步长时，例如 5/10，表示从 5 起到上限按 10 步进
            (value, if has_step { max } else { value })
        };

        if low > high {
            return Err(format!("cron 范围起点大于终点: {item}"));
        }

        let mut value = low;
        while value <= high {
            field.set(value);
            value += step;
        }
    }

    Ok(field)
}

fn parse_value(text: &str, names: &[&str], min: u32, max: u32) -> Result<u32, String> {
    let text = text.trim();

    if !names.is_empty() {
        let upper = text.to_ascii_uppercase();
        if let Some(index) = names.iter().position(|name| *name == upper) {
            // 月名从 1 开始，周名从 0 开始，用 min 判断
            return Ok(if min == 1 {
                index as u32 + 1
            } else {
                index as u32
            });
        }
    }

    let value: u32 = text
        .parse()
        .map_err(|_| format!("cron 字段无法解析: {text}"))?;
    if value < min || value > max {
        return Err(format!("cron 字段 {value} 超出范围 {min}..{max}"));
    }

    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    /// 固定按 UTC+8 计算，避免测试结果随机器/CI 的时区变化。
    fn fixed_offset() -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(8 * 3600).unwrap()
    }

    fn next_n(expr: &str, from: DateTime<Utc>, n: usize) -> Vec<DateTime<Utc>> {
        let parsed = CronExpr::parse(expr).unwrap();
        let mut out = Vec::new();
        let mut cursor = from;
        for _ in 0..n {
            match parsed.next_after_in(cursor, &fixed_offset()) {
                Some(next) => {
                    out.push(next);
                    cursor = next;
                }
                None => break,
            }
        }
        out
    }

    // 期望值按 UTC+8 换算；测试固定用这个偏移，与机器时区无关。
    #[test]
    fn every_five_minutes() {
        let got = next_n("*/5 * * * *", utc(2026, 12, 5, 0, 0), 3);
        assert_eq!(
            got,
            vec![
                utc(2026, 12, 5, 0, 5),
                utc(2026, 12, 5, 0, 10),
                utc(2026, 12, 5, 0, 15)
            ]
        );
    }

    #[test]
    fn daily_at_eight_local() {
        let got = next_n("0 8 * * *", utc(2026, 12, 5, 0, 0), 2);
        assert_eq!(got, vec![utc(2026, 12, 6, 0, 0), utc(2026, 12, 7, 0, 0)]);
    }

    #[test]
    fn honors_the_given_timezone() {
        let expression = CronExpr::parse("0 8 * * *").unwrap();

        // UTC 下 8 点就是 08:00Z；如果实现偷懒用本机时区，UTC+8 机器上这里会拿到 00:00Z
        let next = expression
            .next_after_in(utc(2026, 12, 5, 0, 0), &Utc)
            .unwrap();
        assert_eq!(next, utc(2026, 12, 5, 8, 0));
    }

    #[test]
    fn dom_and_dow_are_intersected() {
        // 2027-02-01 既是周一又是 1 号
        let got = next_n("0 8 1 * MON", utc(2026, 12, 5, 0, 0), 1);
        assert_eq!(got, vec![utc(2027, 2, 1, 0, 0)]);
    }

    #[test]
    fn dom_only() {
        let got = next_n("0 8 1 * *", utc(2026, 12, 5, 0, 0), 2);
        assert_eq!(got, vec![utc(2027, 1, 1, 0, 0), utc(2027, 2, 1, 0, 0)]);
    }

    #[test]
    fn dow_only() {
        let got = next_n("0 8 * * MON", utc(2026, 12, 5, 0, 0), 2);
        assert_eq!(got, vec![utc(2026, 12, 7, 0, 0), utc(2026, 12, 14, 0, 0)]);
    }

    #[test]
    fn sunday_is_zero_and_seven() {
        let a = next_n("0 8 * * 0", utc(2026, 12, 5, 0, 0), 1);
        let b = next_n("0 8 * * 7", utc(2026, 12, 5, 0, 0), 1);
        assert_eq!(a, b);
        assert_eq!(a, vec![utc(2026, 12, 6, 0, 0)]);
        assert_eq!(
            next_n("0 8 * * SUN", utc(2026, 12, 5, 0, 0), 1),
            vec![utc(2026, 12, 6, 0, 0)]
        );
    }

    #[test]
    fn month_and_weekday_names() {
        assert_eq!(
            next_n("0 8 * JAN MON", utc(2026, 12, 5, 0, 0), 1),
            vec![utc(2027, 1, 4, 0, 0)]
        );
    }

    #[test]
    fn leap_day_only_exists_in_leap_years() {
        let got = next_n("0 0 29 2 *", utc(2026, 12, 5, 0, 0), 2);
        assert_eq!(got, vec![utc(2028, 2, 28, 16, 0), utc(2032, 2, 28, 16, 0)]);
    }

    #[test]
    fn impossible_date_never_fires() {
        assert!(
            CronExpr::parse("0 0 31 2 *")
                .unwrap()
                .next_after_in(utc(2026, 12, 5, 0, 0), &fixed_offset())
                .is_none()
        );
    }

    #[test]
    fn weekday_range() {
        let got = next_n("0 8 * * MON-FRI", utc(2026, 12, 5, 0, 0), 3);
        assert_eq!(
            got,
            vec![
                utc(2026, 12, 7, 0, 0),
                utc(2026, 12, 8, 0, 0),
                utc(2026, 12, 9, 0, 0)
            ]
        );
    }

    #[test]
    fn step_on_weekday() {
        let got = next_n("0 8 * * */2", utc(2026, 12, 5, 0, 0), 4);
        assert_eq!(
            got,
            vec![
                utc(2026, 12, 6, 0, 0),
                utc(2026, 12, 8, 0, 0),
                utc(2026, 12, 10, 0, 0),
                utc(2026, 12, 12, 0, 0)
            ]
        );
    }

    #[test]
    fn ranges_and_lists() {
        let got = next_n("0 8 1-5 * 1-5", utc(2026, 12, 5, 0, 0), 3);
        assert_eq!(
            got,
            vec![
                utc(2027, 1, 1, 0, 0),
                utc(2027, 1, 4, 0, 0),
                utc(2027, 1, 5, 0, 0)
            ]
        );
    }

    #[test]
    fn macros_expand() {
        // 本地 00:00 触发，UTC 是前一天 16:00
        assert_eq!(
            next_n("@daily", utc(2026, 12, 5, 0, 0), 1),
            vec![utc(2026, 12, 5, 16, 0)]
        );
        assert_eq!(
            next_n("@hourly", utc(2026, 12, 5, 0, 0), 1),
            vec![utc(2026, 12, 5, 1, 0)]
        );
    }

    #[test]
    fn six_field_expression_has_seconds() {
        let got = next_n("*/5 * * * * *", utc(2026, 12, 5, 0, 0), 3);
        assert_eq!(
            got,
            vec![
                utc(2026, 12, 5, 0, 0) + chrono::Duration::seconds(5),
                utc(2026, 12, 5, 0, 0) + chrono::Duration::seconds(10),
                utc(2026, 12, 5, 0, 0) + chrono::Duration::seconds(15)
            ]
        );
    }

    #[test]
    fn rejects_bad_expressions() {
        for bad in [
            "",
            "* * * *",
            "60 * * * *",
            "* * * * 8",
            "*/0 * * * *",
            "* * * FOO *",
            "@every 5m",
        ] {
            assert!(CronExpr::parse(bad).is_err(), "应当拒绝: {bad}");
        }
    }
}
