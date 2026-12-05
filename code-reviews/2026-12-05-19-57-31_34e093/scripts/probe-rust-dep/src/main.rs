// 通过 path 依赖直接调用 rust-ver 的库接口（不修改仓库、不新增 bin）。
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use cronlet::log::{truncate_line, MAX_LINE_BYTES, TRUNCATED_SUFFIX};
use cronlet::scheduler::pick_jitter;

fn format_values(values: &std::collections::BTreeSet<i32>) -> String {
    if values.len() > 12 {
        return format!("(too many: min={} max={})", values.iter().next().unwrap(), values.iter().next_back().unwrap());
    }
    format!("{values:?}")
}

fn main() {
    // 1) pick_jitter 的取值分布
    for limit in [10i32, 59, 200] {
        let mut histogram: BTreeMap<i32, u32> = BTreeMap::new();
        for _ in 0..2000 {
            *histogram.entry(pick_jitter(limit)).or_insert(0) += 1;
        }
        println!(
            "pick_jitter({limit}): distinct={} values={:?}",
            histogram.len(),
            histogram.keys().collect::<Vec<_>>()
        );
    }

    // 1b) 同一轮里连续调用（启动时批量入队的形态）与带间隔调用的对比
    for limit in [9i32, 59] {
        let mut tight = std::collections::BTreeSet::new();
        for _ in 0..2000 {
            tight.insert(pick_jitter(limit));
        }
        let mut spaced = std::collections::BTreeSet::new();
        for _ in 0..200 {
            spaced.insert(pick_jitter(limit));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        println!(
            "pick_jitter({limit}): tight-loop distinct={} {} , 1ms-spaced distinct={} {}",
            tight.len(),
            format_values(&tight),
            spaced.len(),
            format_values(&spaced)
        );
    }

    // 2) subsec_nanos 本身的粒度（pick_jitter 的唯一随机源）
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..500 {
        if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
            seen.insert(now.subsec_nanos());
        }
    }
    println!(
        "subsec_nanos: distinct={} / 500, min={:?}, max={:?}",
        seen.len(),
        seen.iter().next(),
        seen.iter().next_back()
    );

    // 3) 截断点与字形簇：组合字符会在字节上限处被切开（已知有意差异的量化）
    let line = format!("a{}", "e\u{301}".repeat(3000));
    println!("input bytes={}", line.len());
    let cut = truncate_line(&line);
    let body = cut.strip_suffix(TRUNCATED_SUFFIX).unwrap();
    println!(
        "truncated: body_bytes={} <= {MAX_LINE_BYTES}={} suffix_bytes={}",
        body.len(),
        body.len() <= MAX_LINE_BYTES,
        TRUNCATED_SUFFIX.len()
    );
    let tail: Vec<String> = body
        .chars()
        .rev()
        .take(4)
        .map(|c| format!("U+{:04X}", c as u32))
        .collect();
    println!("body tail chars = {:?}", tail);
    println!(
        "ends mid-cluster (dangling e) = {}",
        tail.get(0).map(|c| c == "U+0065").unwrap_or(false)
    );
}