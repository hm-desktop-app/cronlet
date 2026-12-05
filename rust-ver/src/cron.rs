//! 5 段 cron 表达式解析与下次触发计算。
//!
//! 语义对齐 Cronos 0.13（Cronlet 的 .NET 实现）：
//! - 5 段为 "分 时 日 月 周"
//! - 日与周同时受限时取交集（AND），不是 Vixie cron 的并集
//! - 周字段 0 和 7 都表示周日，支持 SUN..SAT 与 JAN..DEC
//! - 支持 @yearly/@monthly/@weekly/@daily/@hourly 宏
//! - 日/周字段里的 ? 与 * 等价
//! - 起点大于终点的区间按跨边界展开，例如 5-1 = 5..59 与 0..1

use chrono::{
    DateTime, Datelike, Duration, Local, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone,
    Utc,
};

/// 一次搜索最多看多少天。
///
/// 格里历的日期与星期组合 400 年一循环，因此 400 年内没有命中的表达式永远不会触发。
/// 按天推进 14 万次只是毫秒级，比"猜一个更小的年限"稳妥。
const MAX_SEARCH_DAYS: i64 = 366 * 400 + 1;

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

        let [minutes, hours, dom, months, dow] = fields[..] else {
            return Err(format!("cron 需要 5 段，实际 {} 段", fields.len()));
        };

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
        start: &NaiveDateTime,
        from: DateTime<Utc>,
        timezone: &Tz,
    ) -> Option<DateTime<Utc>> {
        for hour in self.hours.ascending() {
            for minute in self.minutes.ascending() {
                let naive = date.and_hms_opt(hour, minute, 0)?;

                // 第一天只保留晚于起始时刻的候选
                if naive < *start {
                    continue;
                }

                let utc = resolve_local(timezone, naive);
                if utc > from {
                    return Some(utc);
                }
            }
        }

        None
    }
}

/// 把本地墙钟时刻换成 UTC 瞬时，语义对齐 Cronos：
///
/// - 重复小时（秋季回拨）按墙钟只走一遍，取靠前的那个实例；
/// - 缺口里的时刻不存在（春季前拨），夹到切换发生的瞬时。
fn resolve_local<Tz: TimeZone>(timezone: &Tz, naive: NaiveDateTime) -> DateTime<Utc> {
    match timezone.from_local_datetime(&naive) {
        LocalResult::Single(dt) => dt.with_timezone(&Utc),
        LocalResult::Ambiguous(earlier, _) => earlier.with_timezone(&Utc),
        LocalResult::None => transition_instant(timezone, naive),
    }
}

/// 本地时刻落在夏令时缺口里时，二分出偏移量跳变的那一刻。
///
/// 缺口前一天的偏移与缺口后一天的偏移分别落在跳变两侧，取定区间后二分即可，
/// 只在切换当天被调用。
fn transition_instant<Tz: TimeZone>(timezone: &Tz, naive: NaiveDateTime) -> DateTime<Utc> {
    let before = timezone
        .offset_from_utc_datetime(&(naive - Duration::hours(24)))
        .fix();
    let after = timezone
        .offset_from_utc_datetime(&(naive + Duration::hours(24)))
        .fix();

    let mut before_side = naive - after;
    let mut after_side = naive - before;

    for _ in 0..64 {
        if after_side <= before_side {
            break;
        }

        let middle = before_side + (after_side - before_side) / 2;
        if timezone.offset_from_utc_datetime(&middle).fix() == after {
            after_side = middle;
        } else {
            before_side = middle;
        }
    }

    Utc.from_utc_datetime(&after_side)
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
    let trimmed = spec.trim();
    let restricted = trimmed != "*" && trimmed != "?";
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

        // ? 与 * 等价（Cronos 接受这种 Quartz 风格写法）
        let (low, high) = if base == "*" || base == "?" {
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

        if low <= high {
            let mut value = low;
            while value <= high {
                field.set(value);
                value += step;
            }
        } else {
            // 起点大于终点：按跨边界展开，步长越过上界后从下界继续
            let span = max - min + 1;
            let total = (max - low + 1) + (high - min + 1);

            let mut offset = 0;
            while offset < total {
                field.set(min + (low - min + offset) % span);
                offset += step;
            }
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
    use chrono::{FixedOffset, TimeZone};

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    /// 固定按 UTC+8 计算，避免测试结果随机器/CI 的时区变化。
    fn fixed_offset() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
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
    fn question_mark_is_a_wildcard() {
        // Cronos 0.13 在五个字段里都接受 ?，与 * 等价
        for (with_question, with_star) in [
            ("? * * * *", "* * * * *"),
            ("0 ? * * *", "0 * * * *"),
            ("0 0 ? * MON", "0 0 * * MON"),
            ("0 0 1 * ?", "0 0 1 * *"),
        ] {
            assert_eq!(
                next_n(with_question, utc(2026, 12, 5, 0, 0), 3),
                next_n(with_star, utc(2026, 12, 5, 0, 0), 3),
                "{with_question} 应当等价于 {with_star}"
            );
        }
    }

    #[test]
    fn wrapping_range_crosses_the_boundary() {
        // 5-1 = 5..59 与 0..1
        let got = next_n("5-1 * * * *", utc(2026, 12, 5, 0, 0), 4);
        assert_eq!(
            got,
            vec![
                utc(2026, 12, 5, 0, 1),
                utc(2026, 12, 5, 0, 5),
                utc(2026, 12, 5, 0, 6),
                utc(2026, 12, 5, 0, 7)
            ]
        );
    }

    #[test]
    fn wrapping_range_continues_the_step_across_the_boundary() {
        // 10-5/3 = 10,13,...,58,1,4：步长越过上界后从下界继续
        let got = next_n("10-5/3 * * * *", utc(2026, 12, 5, 0, 0), 4);
        assert_eq!(
            got,
            vec![
                utc(2026, 12, 5, 0, 1),
                utc(2026, 12, 5, 0, 4),
                utc(2026, 12, 5, 0, 10),
                utc(2026, 12, 5, 0, 13)
            ]
        );
    }

    #[test]
    fn wrapping_weekday_range() {
        // SAT-SUN = 6,7,0；7 折成 0 后与 SUN 相同
        assert_eq!(
            next_n("0 0 * * SAT-SUN", utc(2026, 12, 5, 0, 0), 4),
            vec![
                utc(2026, 12, 5, 16, 0),
                utc(2026, 12, 11, 16, 0),
                utc(2026, 12, 12, 16, 0),
                utc(2026, 12, 18, 16, 0)
            ]
        );
    }

    #[test]
    fn searches_more_than_a_decade_for_a_rare_date() {
        // 2 月 29 日且是周一：下一次在 2044 年，远超"闰年最长 8 年"
        let got = next_n("0 0 29 2 MON", utc(2026, 12, 5, 0, 0), 2);
        assert_eq!(got, vec![utc(2044, 2, 28, 16, 0), utc(2072, 2, 28, 16, 0)]);
    }

    #[test]
    fn rejects_bad_expressions() {
        for bad in [
            "",
            "* * * *",
            "* * * * * *",
            "60 * * * *",
            "* * * * 8",
            "*/0 * * * *",
            "* * * FOO *",
            "@every 5m",
        ] {
            assert!(CronExpr::parse(bad).is_err(), "应当拒绝: {bad}");
        }
    }

    /// 只在 2026 年按美国太平洋规则跳变的时区：3-08 10:00Z 前拨、11-01 09:00Z 回拨。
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
    fn dst_gap_collapses_to_the_transition_instant() {
        // .NET 版把 02:30 夹到切换瞬时（10:00Z，本地其实是 03:00），而不是整天跳过
        let expression = CronExpr::parse("30 2 * * *").unwrap();
        assert_eq!(
            expression
                .next_after_in(utc(2026, 3, 8, 9, 30), &Pacific)
                .unwrap(),
            utc(2026, 3, 8, 10, 0)
        );

        // 缺口只出现一次的那天也一样
        let expression = CronExpr::parse("0 2 8 3 *").unwrap();
        assert_eq!(
            expression
                .next_after_in(utc(2026, 3, 8, 9, 30), &Pacific)
                .unwrap(),
            utc(2026, 3, 8, 10, 0)
        );
    }

    #[test]
    fn dst_repeated_hour_runs_once() {
        // 秋季回拨：01:30 的第一次已经跑过，下一次是第二天的 01:30
        let expression = CronExpr::parse("30 1 * * *").unwrap();
        assert_eq!(
            expression
                .next_after_in(utc(2026, 11, 1, 8, 30), &Pacific)
                .unwrap(),
            utc(2026, 11, 2, 9, 30)
        );

        // 回拨前一刻（01:29 PDT）排到的是第一个 01:30
        let expression = CronExpr::parse("30 1 * * *").unwrap();
        assert_eq!(
            expression
                .next_after_in(utc(2026, 11, 1, 8, 29), &Pacific)
                .unwrap(),
            utc(2026, 11, 1, 8, 30)
        );
    }
}
