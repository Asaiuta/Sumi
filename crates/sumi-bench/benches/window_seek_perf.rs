use sumi_application::player::bench_support::benchmark_resident_window_seeks_for_bench;
use sumi_bench::bench_gate::{self, GateMode};

fn percentile(sorted: &[u64], percentile: f64) -> u64 {
    let index = ((sorted.len() - 1) as f64 * percentile).ceil() as usize;
    sorted[index]
}

fn main() {
    let args = std::env::args().collect::<Vec<_>>();
    let quick = args.iter().any(|arg| arg == "--quick");
    let bench_args = bench_gate::parse_report_check_args_or_exit(&args);
    let check = bench_args.mode == GateMode::Check;
    if bench_args.gate_self_test {
        bench_gate::gate_self_test().expect("gate self-test failed");
        println!("bench_gate self_test=passed");
        return;
    }
    let iterations = if quick { 200 } else { 2_000 };
    let callback_period_ns = 512_u64 * 1_000_000_000 / 48_000;

    println!(
        "window_seek_perf iterations={} callback_period_ns={} coverage=request_to_applied,first_audible_target",
        iterations, callback_period_ns
    );
    let reports = benchmark_resident_window_seeks_for_bench(iterations);
    if check {
        assert_eq!(reports.len(), 6, "unexpected window-seek scenario count");
    }
    for (scenario, mut samples) in reports {
        if check {
            assert_eq!(
                samples.len(),
                iterations,
                "incomplete samples for {scenario}"
            );
        }
        samples.sort_unstable();
        let p50 = percentile(&samples, 0.50);
        let p99 = percentile(&samples, 0.99);
        let max = *samples.last().expect("seek samples");
        println!(
            "window_seek scenario={} p50_ns={} p99_ns={} max_ns={} applied_exact=true",
            scenario, p50, p99, max
        );
    }
}
