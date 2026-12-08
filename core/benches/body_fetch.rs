use std::time::{Duration, Instant};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use mailx_core::bench_support::{
    BodyBenchFixture, MockImapProfile, build_corpus_3_5mb_faulty, build_corpus_mixed_attachments,
};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio multi-thread bench runtime")
}

async fn run_sequential(
    fixture: &BodyBenchFixture,
    ids: &[String],
) -> Vec<Result<mailx_core::EmailDetail, mailx_core::AppError>> {
    let mut results = Vec::with_capacity(ids.len());
    for id in ids {
        results.push(fixture.core.fetch_body(id.clone()).await);
    }
    results
}

async fn run_burst_concurrent(
    fixture: &BodyBenchFixture,
    ids: &[String],
    concurrency: usize,
) -> Vec<Result<mailx_core::EmailDetail, mailx_core::AppError>> {
    use futures_util::stream::{self, StreamExt};
    stream::iter(ids.iter().cloned())
        .map(|id| fixture.core.fetch_body(id))
        .buffer_unordered(concurrency)
        .collect()
        .await
}

fn emit_determinism_summary(rt: &tokio::runtime::Runtime) {
    let (corpus_a, drops) = build_corpus_3_5mb_faulty();
    let corpus_a_mb =
        corpus_a.iter().map(|m| m.raw.len()).sum::<usize>() as f64 / (1024.0 * 1024.0);
    let corpus_b = build_corpus_mixed_attachments();
    let corpus_b_mb =
        corpus_b.iter().map(|m| m.raw.len()).sum::<usize>() as f64 / (1024.0 * 1024.0);

    println!("\n=== MailX 50k WAL/FTS5 Body Fetch Metrics Summary ===");
    println!(
        "Corpus A raw MIME: {:.2} MiB (50 msgs, {} injected first-attempt EOFs) | Corpus B raw MIME: {:.2} MiB (50 msgs)",
        corpus_a_mb,
        drops.len(),
        corpus_b_mb
    );
    println!(
        "| Scenario | Ready/Total (Hit%) | Wall (ms) | P50 / P95 / P99 (ms) | Conn | Examine | BS | Wire | Errors |"
    );
    println!("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |");

    // 1) Corpus A: 50k WAL/FTS5 + ~3.49 MiB Top-50 + 46% transient drop on first fetch
    let profile_a = MockImapProfile {
        connect_delay: Duration::from_millis(12),
        command_rtt: Duration::from_millis(2),
        bandwidth_bytes_per_sec: Some(12 * 1024 * 1024),
        first_attempt_drop_uids: drops.clone(),
    };
    let fixture_a = rt.block_on(async {
        BodyBenchFixture::open_50k(
            &tokio::runtime::Handle::current(),
            corpus_a,
            profile_a.clone(),
        )
    });
    let ids_a = fixture_a.top50_ids.clone();
    let t0 = Instant::now();
    let res_a = rt.block_on(run_sequential(&fixture_a, &ids_a));
    let report_a = fixture_a.collect_report("A: Top-50 ~3.49MB + 46% Faults", t0.elapsed(), &res_a);
    println!("{}", report_a.format_markdown_row());
    drop(fixture_a);

    // 2) Corpus B: 50k WAL/FTS5 + mixed attachments
    let profile_b = MockImapProfile {
        connect_delay: Duration::from_millis(12),
        command_rtt: Duration::from_millis(2),
        bandwidth_bytes_per_sec: Some(12 * 1024 * 1024),
        first_attempt_drop_uids: Default::default(),
    };
    let fixture_b = rt.block_on(async {
        BodyBenchFixture::open_50k(
            &tokio::runtime::Handle::current(),
            corpus_b,
            profile_b.clone(),
        )
    });
    let ids_b = fixture_b.top50_ids.clone();
    let t1 = Instant::now();
    let res_b = rt.block_on(run_sequential(&fixture_b, &ids_b));
    let report_b = fixture_b.collect_report("B: Top-50 Mixed Attach", t1.elapsed(), &res_b);
    println!("{}", report_b.format_markdown_row());

    // 3) Burst concurrent 4 on Top-20 of Corpus B
    fixture_b.reset_top50(profile_b.clone());
    let top20 = ids_b[..20].to_vec();
    let t2 = Instant::now();
    let res_c = rt.block_on(run_burst_concurrent(&fixture_b, &top20, 4));
    let report_c = fixture_b.collect_report("C: Top-20 Burst Conc=4", t2.elapsed(), &res_c);
    println!("{}", report_c.format_markdown_row());

    // 4) Inbox Top-50 read (cold baseline here; warmed by P1 background prefetch later)
    fixture_b.reset_top50(profile_b.clone());
    let t3 = Instant::now();
    let res_d = rt.block_on(run_sequential(&fixture_b, &ids_b));
    let report_d =
        fixture_b.collect_report("D: Top-50 Inbox Read (no prefetch)", t3.elapsed(), &res_d);
    println!("{}", report_d.format_markdown_row());

    println!(
        "Details: A(attempts={}, avg_conn={:.1}ms, avg_xfer={:.1}ms, avg_proc={:.1}ms, faults={}) | \
         B(attempts={}, avg_conn={:.1}ms, avg_xfer={:.1}ms, avg_proc={:.1}ms, partial={}) | \
         C(attempts={}, avg_conn={:.1}ms, avg_xfer={:.1}ms, avg_proc={:.1}ms) | \
         D(attempts={}, avg_conn={:.1}ms, avg_xfer={:.1}ms, avg_proc={:.1}ms)\n",
        report_a.total_attempts,
        report_a.avg_connect_ms,
        report_a.avg_transfer_ms,
        report_a.avg_process_ms,
        report_a.injected_faults,
        report_b.total_attempts,
        report_b.avg_connect_ms,
        report_b.avg_transfer_ms,
        report_b.avg_process_ms,
        report_b.partial_ready_count,
        report_c.total_attempts,
        report_c.avg_connect_ms,
        report_c.avg_transfer_ms,
        report_c.avg_process_ms,
        report_d.total_attempts,
        report_d.avg_connect_ms,
        report_d.avg_transfer_ms,
        report_d.avg_process_ms,
    );
}

fn bench_body_fetch(c: &mut Criterion) {
    let rt = runtime();
    emit_determinism_summary(&rt);

    let (corpus_a, drops) = build_corpus_3_5mb_faulty();
    let profile_a = MockImapProfile {
        connect_delay: Duration::from_millis(12),
        command_rtt: Duration::from_millis(2),
        bandwidth_bytes_per_sec: Some(12 * 1024 * 1024),
        first_attempt_drop_uids: drops,
    };
    let fixture_a = rt.block_on(async {
        BodyBenchFixture::open_50k(
            &tokio::runtime::Handle::current(),
            corpus_a,
            profile_a.clone(),
        )
    });

    let corpus_b = build_corpus_mixed_attachments();
    let profile_b = MockImapProfile {
        connect_delay: Duration::from_millis(12),
        command_rtt: Duration::from_millis(2),
        bandwidth_bytes_per_sec: Some(12 * 1024 * 1024),
        first_attempt_drop_uids: Default::default(),
    };
    let fixture_b = rt.block_on(async {
        BodyBenchFixture::open_50k(
            &tokio::runtime::Handle::current(),
            corpus_b,
            profile_b.clone(),
        )
    });

    let mut group = c.benchmark_group("body_fetch_50k_wal_fts5");
    group.sample_size(10);

    group.bench_function("top50_sequential_faulty_3_5mb", |b| {
        b.iter_batched(
            || fixture_a.reset_top50(profile_a.clone()),
            |()| {
                let res = rt.block_on(run_sequential(&fixture_a, &fixture_a.top50_ids));
                std::hint::black_box(res);
            },
            BatchSize::PerIteration,
        );
    });

    group.bench_function("top50_sequential_mixed_attachments", |b| {
        b.iter_batched(
            || fixture_b.reset_top50(profile_b.clone()),
            |()| {
                let res = rt.block_on(run_sequential(&fixture_b, &fixture_b.top50_ids));
                std::hint::black_box(res);
            },
            BatchSize::PerIteration,
        );
    });

    let top20 = fixture_b.top50_ids[..20].to_vec();
    group.bench_function("top20_burst_concurrent_4", |b| {
        b.iter_batched(
            || fixture_b.reset_top50(profile_b.clone()),
            |()| {
                let res = rt.block_on(run_burst_concurrent(&fixture_b, &top20, 4));
                std::hint::black_box(res);
            },
            BatchSize::PerIteration,
        );
    });

    group.bench_function("top50_inbox_warm_read", |b| {
        b.iter_batched(
            || fixture_b.reset_top50(profile_b.clone()),
            |()| {
                let res = rt.block_on(run_sequential(&fixture_b, &fixture_b.top50_ids));
                std::hint::black_box(res);
            },
            BatchSize::PerIteration,
        );
    });

    group.finish();
}

criterion_group!(benches, bench_body_fetch);
criterion_main!(benches);
