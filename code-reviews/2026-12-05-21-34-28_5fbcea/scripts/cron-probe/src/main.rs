//! cron crate 行为探针：段数、周字段编号、问号、L/W/#、环绕区间、日/周交集、
//! 永不触发的搜索耗时，以及夏令时缺口/重复小时的实际取值。
//!
//! 与 cronlet 的接法完全相同：Schedule::after(&from.with_timezone(tz)).next()。
use chrono::{DateTime, Datelike, Duration, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone, Utc, Weekday};
use cron::Schedule;
use std::str::FromStr;
use std::time::Instant;

fn fixed8() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

fn next_in<Tz: TimeZone>(schedule: &Schedule, from: DateTime<Utc>, tz: &Tz) -> Option<DateTime<Utc>> {
    schedule.after(&from.with_timezone(tz)).next().map(|w| w.with_timezone(&Utc))
}

/// 复刻 src/cron_expr.rs 的错误信息整理，用来观察用户实际看到的文案。
fn cronlet_reason(trimmed: &str, text: &str) -> String {
    let reason = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| *line != trimmed)
        .filter(|line| !line.bytes().all(|byte| byte == b'^' || byte == b' '))
        .collect::<Vec<_>>()
        .join(" ");

    if reason.is_empty() {
        "字段数量或取值非法".to_string()
    } else {
        reason
    }
}

#[derive(Clone, Copy)]
enum Tz {
    Fixed8,
    Pst,
}

fn check(label: &str, expr: &str, from: DateTime<Utc>, tz: Tz) {
    match Schedule::from_str(expr) {
        Ok(schedule) => {
            let started = Instant::now();
            let next = match tz {
                Tz::Fixed8 => next_in(&schedule, from, &fixed8()),
                Tz::Pst => next_in(&schedule, from, &Pst),
            };
            let elapsed = started.elapsed();
            match next {
                Some(when) => {
                    let flag = if when <= from { "PAST!" } else { "" };
                    println!(
                        "{label}\tOK\t{}\t{}us\t{flag}",
                        when.format("%Y-%m-%dT%H:%M:%SZ"),
                        elapsed.as_micros()
                    );
                }
                None => println!("{label}\tNONE\t-\t{}us", elapsed.as_micros()),
            }
        }
        Err(error) => {
            let text = error.to_string();
            let trimmed = expr.trim();
            println!(
                "{label}\tPARSE_ERROR\t{}\traw={:?}",
                cronlet_reason(trimmed, &text),
                text
            );
        }
    }
}

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
}

fn main() {
    let anchor = utc("2026-12-05T00:00:00Z");
    let shape_from = utc("2026-12-05T04:00:00Z");
    let strict_from = utc("2026-12-05T00:05:00Z");

    println!("## 段数与语法（本地固定 UTC+8）");
    check("5 段", "*/5 * * * *", anchor, Tz::Fixed8);
    check("5 段(带秒写法)", "0 */5 * * *", anchor, Tz::Fixed8);
    check("6 段", "0 */5 * * * *", anchor, Tz::Fixed8);
    check("7 段(年)", "0 0 0 1 1 * 2030", anchor, Tz::Fixed8);
    check("7 段(过去年)", "0 0 0 1 1 * 2020", anchor, Tz::Fixed8);
    check("8 段", "0 0 0 1 1 * 2030 2031", anchor, Tz::Fixed8);
    check("@daily", "@daily", anchor, Tz::Fixed8);
    check("全名星期", "0 0 0 * * MONDAY", anchor, Tz::Fixed8);
    check("问号在秒", "? * * * * *", shape_from, Tz::Fixed8);
    check("问号在分", "* ? * * * *", shape_from, Tz::Fixed8);
    check("问号在时", "* * ? * * *", shape_from, Tz::Fixed8);
    check("问号在日", "0 0 0 ? * MON", shape_from, Tz::Fixed8);
    check("问号在周", "0 0 0 1 * ?", shape_from, Tz::Fixed8);
    check("问号在月", "0 0 0 * ? *", shape_from, Tz::Fixed8);
    check("L", "0 0 0 L * *", shape_from, Tz::Fixed8);
    check("W", "0 0 0 15W * *", shape_from, Tz::Fixed8);
    check("井号", "0 0 0 * * 5#2", shape_from, Tz::Fixed8);
    check("环绕区间", "0 0 0 * * 5-1", shape_from, Tz::Fixed8);
    check("跨月区间", "0 0 0 * 11-1 *", shape_from, Tz::Fixed8);
    check("步长 0", "*/0 * * * * *", shape_from, Tz::Fixed8);
    check("越界", "0 0 0 32 * *", shape_from, Tz::Fixed8);

    println!();
    println!("## 周字段编号（2026-12-05 是周六）");
    for day in 1..=7 {
        check(&format!("周字段={day}"), &format!("0 0 0 * * {day}"), anchor, Tz::Fixed8);
    }
    check("SUN", "0 0 0 * * SUN", anchor, Tz::Fixed8);
    check("SAT", "0 0 0 * * SAT", anchor, Tz::Fixed8);
    check("1-7 等价星号", "0 0 0 * * 1-7", anchor, Tz::Fixed8);
    check("周字段=0", "0 0 0 * * 0", anchor, Tz::Fixed8);

    println!();
    println!("## 日/周交集与永不触发");
    check("1 号且周一", "0 0 0 1 * MON", anchor, Tz::Fixed8);
    check("1 号且周二", "0 0 0 1 * TUE", anchor, Tz::Fixed8);
    check("2 月 31 日", "0 0 0 31 2 *", anchor, Tz::Fixed8);
    check("2 月 30 日+周一", "0 0 0 30 2 MON", anchor, Tz::Fixed8);
    check("2 月 29 日且周一", "0 0 0 29 2 MON", anchor, Tz::Fixed8);
    check("2 月 29 日且周日", "0 0 0 29 2 SUN", anchor, Tz::Fixed8);
    check("4 月 31 日", "0 0 0 31 4 *", anchor, Tz::Fixed8);

    println!();
    println!("## after() 的严格大于");
    check("正中触发点", "0 */5 * * * *", strict_from, Tz::Fixed8);
    check("触发点前 1 秒", "0 */5 * * * *", strict_from - Duration::seconds(1), Tz::Fixed8);
    check("每秒任务", "* * * * * *", strict_from, Tz::Fixed8);

    println!();
    println!("## 夏令时（America/Los_Angeles 规则，标准 UTC-8 / 夏令 UTC-7）");
    let spring_before = utc("2026-03-08T09:30:00Z");
    let fall_first = utc("2026-11-01T08:30:00Z");
    let fall_second_pass = utc("2026-11-01T09:00:00Z");
    let fall_second_pass_2 = utc("2026-11-01T09:29:59Z");

    check("春季缺口 02:30", "0 30 2 * * *", spring_before, Tz::Pst);
    check("春季缺口 02:00", "0 0 2 * * *", spring_before, Tz::Pst);
    check("春季缺口当天只此一次", "0 0 2 8 3 *", spring_before, Tz::Pst);
    check("回拨 01:30（第一次之前）", "0 30 1 * * *", fall_first, Tz::Pst);
    check("回拨 01:30（第二次小时内）", "0 30 1 * * *", fall_second_pass, Tz::Pst);
    check("回拨 01:00（第二次小时内）", "0 0 1 * * *", fall_second_pass, Tz::Pst);
    check("回拨 01:30（第二次小时末尾）", "0 30 1 * * *", fall_second_pass_2, Tz::Pst);
    check("回拨 02:00（第二次小时内）", "0 0 2 * * *", fall_second_pass, Tz::Pst);
    check("回拨 每分钟", "0 * * * * *", fall_second_pass, Tz::Pst);
}

// ---- 探针自带的 DST 时区：近似 Windows 的 "Pacific Standard Time"（2026 年规则）----
// 标准时 UTC-8，夏令时 UTC-7；3 月第二个周日 02:00 起、11 月第一个周日 02:00 止。
#[derive(Clone, Copy, Debug)]
struct Pst;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PstOffset {
    Std,
    Dst,
}

const STD_SECONDS: i32 = -8 * 3600;
const DST_SECONDS: i32 = -7 * 3600;

impl Offset for PstOffset {
    fn fix(&self) -> FixedOffset {
        match self {
            PstOffset::Std => FixedOffset::east_opt(STD_SECONDS).unwrap(),
            PstOffset::Dst => FixedOffset::east_opt(DST_SECONDS).unwrap(),
        }
    }
}

fn nth_sunday(year: i32, month: u32, n: u32) -> NaiveDate {
    let mut date = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    while date.weekday() != Weekday::Sun {
        date = date.succ_opt().unwrap();
    }
    date + Duration::days(i64::from((n - 1) * 7))
}

fn dst_window(year: i32) -> (NaiveDateTime, NaiveDateTime) {
    (
        nth_sunday(year, 3, 2).and_hms_opt(10, 0, 0).unwrap(),
        nth_sunday(year, 11, 1).and_hms_opt(9, 0, 0).unwrap(),
    )
}

fn offset_at_utc(utc: &NaiveDateTime) -> PstOffset {
    let (start, end) = dst_window(utc.year());
    if *utc >= start && *utc < end {
        PstOffset::Dst
    } else {
        PstOffset::Std
    }
}

impl TimeZone for Pst {
    type Offset = PstOffset;

    fn from_offset(_offset: &PstOffset) -> Self {
        Pst
    }

    fn offset_from_local_date(&self, _local: &NaiveDate) -> LocalResult<PstOffset> {
        LocalResult::Single(PstOffset::Std)
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<PstOffset> {
        let as_std = *local - Duration::seconds(i64::from(STD_SECONDS));
        let as_dst = *local - Duration::seconds(i64::from(DST_SECONDS));
        let std_ok = offset_at_utc(&as_std) == PstOffset::Std;
        let dst_ok = offset_at_utc(&as_dst) == PstOffset::Dst;

        match (std_ok, dst_ok) {
            (true, true) => LocalResult::Ambiguous(PstOffset::Dst, PstOffset::Std),
            (true, false) => LocalResult::Single(PstOffset::Std),
            (false, true) => LocalResult::Single(PstOffset::Dst),
            (false, false) => LocalResult::None,
        }
    }

    fn offset_from_utc_date(&self, _utc: &NaiveDate) -> PstOffset {
        PstOffset::Std
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> PstOffset {
        offset_at_utc(utc)
    }
}