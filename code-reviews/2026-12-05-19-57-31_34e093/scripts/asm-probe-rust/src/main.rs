// LineAssembler 单项探针：量“超长行”喂入耗时，验证 chars().count() 的 O(n^2) 行为。
#[path = "assembler.rs"]
mod assembler;

use assembler::LineAssembler;
use std::time::Instant;

fn main() {
    let sizes = [12_000usize, 20_000, 100_000, 1_000_000];

    for size in sizes {
        let text = "a".repeat(size) + "\n";
        let mut feed = LineAssembler::new(8 * 1024, 4096);
        let started = Instant::now();
        let lines = feed.feed(&text);
        let elapsed = started.elapsed();
        println!(
            "{size}\t{} lines\t{} ms\t{:.1} us/char",
            lines.len(),
            elapsed.as_millis(),
            elapsed.as_secs_f64() * 1e6 / size as f64
        );
    }

    // 多行累计：300 行 x 20KB，日常任务可能出现的量级
    let mut feed = LineAssembler::new(8 * 1024, 4096);
    let started = Instant::now();
    let mut count = 0usize;
    for _ in 0..300 {
        count += feed.feed(&("x".repeat(20_000) + "\n")).len();
    }
    println!(
        "300 x 20KB lines\t{count} lines\t{} ms",
        started.elapsed().as_millis()
    );
}
