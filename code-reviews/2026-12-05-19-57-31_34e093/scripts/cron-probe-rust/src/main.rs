// 跨语言 cron 探针（Rust 侧）：直接调用 rust-ver/src/cron.rs 的 next_after_in，
// 输出格式与 .NET 探针一致，便于 diff。
//
// 运行脚本会把 rust-ver/src/cron.rs 复制到本目录，所以这里用 #[path] 引入。
#[path = "cron.rs"]
mod cron;

use chrono::{
    DateTime, Datelike, Duration, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, Offset,
    TimeZone, Utc, Weekday,
};
use cron::CronExpr;

fn main() {
    let mut tz = "fixed8".to_string();
    let mut from = "2026-12-05T11:57:31Z".to_string();
    let mut exprs: Vec<String> = Vec::new();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--tz" if index + 1 < args.len() => {
                tz = args[index + 1].clone();
                index += 2;
            }
            "--from" if index + 1 < args.len() => {
                from = args[index + 1].clone();
                index += 2;
            }
            other => {
                exprs.push(other.to_string());
                index += 1;
            }
        }
    }

    let start: DateTime<Utc> = DateTime::parse_from_rfc3339(&from).unwrap().with_timezone(&Utc);

    for text in &exprs {
        let expression = match CronExpr::parse(text) {
            Ok(expression) => expression,
            Err(error) => {
                println!("{text}\tPARSE_ERROR\t{error}");
                continue;
            }
        };

        let mut cursor = start;
        for i in 0..3 {
            let next = match tz.as_str() {
                "utc" => expression.next_after_in(cursor, &Utc),
                "dst" => expression.next_after_in(cursor, &Pst),
                _ => expression.next_after_in(cursor, &fixed8()),
            };

            match next {
                Some(when) => {
                    println!("{text}\t{}\t{i}", when.format("%Y-%m-%dT%H:%M:%SZ"));
                    cursor = when;
                }
                None => {
                    println!("{text}\tNONE\t{i}");
                    break;
                }
            }
        }
    }
}

fn fixed8() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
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
        // 必须按变体返回真实偏移：from_local_datetime 用 local - offset.fix() 反推 UTC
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
            // 两个解释都成立：回拨造成的重复时刻，按 (earliest, latest) 顺序给出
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