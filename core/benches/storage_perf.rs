use mailx_core::storage_perf_bench::run_storage_perf_suite;

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio bench runtime");

    let rows = run_storage_perf_suite(rt.handle());
    println!("\n=== MailX 60k Multi-Folder Real-Disk Storage Benchmark ===");
    println!("| Scenario | Runs | P50 (ms) | P95 (ms) | Mean (ms) | Note |");
    println!("| --- | ---: | ---: | ---: | ---: | --- |");
    for row in &rows {
        println!("{}", row.markdown_row());
    }
}
