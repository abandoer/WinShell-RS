//! Read-only benchmark for `list_recycle_bin`.
//!
//! Usage: `cargo run -p win-fs --example recycle_bench [iterations]`
//! It never modifies the Recycle Bin; pass a temporary
//! `WIN_SHELL_RECYCLE_CACHE` when measuring only.

use std::time::Instant;

fn main() {
    let iterations = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(2)
        .max(1);
    for round in 1..=iterations {
        let start = Instant::now();
        let entries = win_fs::list_recycle_bin();
        let elapsed = start.elapsed().as_secs_f64();
        println!(
            "round={round} entries={} elapsed={elapsed:.4}s",
            entries.len()
        );
    }
}
