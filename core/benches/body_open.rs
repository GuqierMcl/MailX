//! Time from clicking a message to its body document being ready to display.
//!
//! `body_fetch` measures the download alone. This follows the whole host side
//! of opening a message in the order the desktop reader asks for it:
//!
//! 1. `detail`   – `emails_get`
//! 2. `fetch`    – `emails_fetch_body`, only when the body is not cached
//! 3. `prepare`  – `emails_prepare_body`
//! 4. `document` – the `mailx-body` document request (see [`document`])
//! 5. `images`   – the `cid:` images of that document, requested together
//!
//! `ready` is 1–4, when the text can be shown; `images` comes on top of it.
//! IPC, React and WebView layout are not part of it.
//!
//! ```text
//! cargo bench -p mailx-core --features test-support --bench body_open
//! ```
//!
//! `BODY_OPEN_RUNS` sets the number of cached runs (default 10, at least 5);
//! downloads run half as often, but at least 5 times, because the simulated
//! network decides most of their time. `BODY_OPEN_JSON` names a file for the raw
//! samples, to compare two builds.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use futures_util::future::join_all;
use mailx_core::{
    AppearanceSettings, MailxCore,
    bench_support::{BodyBenchFixture, MockImapProfile, ReaderMailKind, build_corpus_reader_kinds},
    diagnostics::DiagnosticEvent,
    mail::{
        BodySource, action_detect,
        render::{self, ResourceBinding},
        render_body_css,
    },
};
use serde_json::json;

const ORIGIN: &str = "http://mailx-body.localhost";
/// Messages of each kind opened per run when every open downloads.
const DOWNLOADS_PER_KIND: usize = 3;
/// From the hint a resting pointer sends to the click that follows it.
const HOVER_BEFORE_CLICK: Duration = Duration::from_millis(300);

/// A home connection to a mail provider: about 40 ms per round trip and 4 MiB/s.
/// The mock servers speak no TLS, so TCP and TLS setup are part of `connect_delay`.
/// The Graph one can only hold back its first answer for it, so there that time
/// shows as transfer instead of connect.
fn network() -> MockImapProfile {
    MockImapProfile {
        connect_delay: Duration::from_millis(120),
        command_rtt: Duration::from_millis(40),
        bandwidth_bytes_per_sec: Some(4 * 1024 * 1024),
        first_attempt_drop_uids: Default::default(),
    }
}

fn instant_network() -> MockImapProfile {
    MockImapProfile {
        connect_delay: Duration::ZERO,
        command_rtt: Duration::ZERO,
        bandwidth_bytes_per_sec: None,
        first_attempt_drop_uids: Default::default(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Scenario {
    /// The body is already on this device.
    Cached,
    /// The body is downloaded over a connection an earlier message left open.
    DownloadReused,
    /// The body is downloaded and no connection is open yet.
    DownloadConnect,
    /// Microsoft 365: downloaded right after another message.
    GraphNext,
    /// Microsoft 365: the first download after a while.
    GraphFirst,
    /// Microsoft 365: the first download, after resting the pointer on its row.
    GraphHovered,
}

impl Scenario {
    fn label(self) -> &'static str {
        match self {
            Self::Cached => "cached",
            Self::DownloadReused => "download, reused connection",
            Self::DownloadConnect => "download, new connection",
            Self::GraphNext => "Microsoft 365, next download",
            Self::GraphFirst => "Microsoft 365, first download",
            Self::GraphHovered => "Microsoft 365, first download after hover",
        }
    }
}

/// Milliseconds spent in each stage of one open.
#[derive(Clone, Copy, Debug, Default)]
struct Sample {
    detail: f64,
    fetch: f64,
    /// Parts of `fetch` as the app's own `body_fetch` diagnostic reports them.
    fetch_connect: f64,
    fetch_transfer: f64,
    fetch_process: f64,
    prepare: f64,
    document: f64,
    images: f64,
}

impl Sample {
    fn ready(&self) -> f64 {
        self.detail + self.fetch + self.prepare + self.document
    }

    fn with_images(&self) -> f64 {
        self.ready() + self.images
    }
}

fn milliseconds(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

fn resource_url(route: &str, id: &str, tail: &str) -> String {
    let mut url = url::Url::parse(ORIGIN).expect("fixed origin");
    url.path_segments_mut()
        .expect("origin has a path")
        .extend([route, id, tail]);
    url.query_pairs_mut()
        .append_pair("token", "00000000-0000-4000-8000-000000000000");
    url.to_string()
}

/// Builds the document as `Route::Document` in `desktop/src/body_protocol.rs`
/// does for a received message in an auto-sized frame, without a translation and
/// with remote images blocked. Keep both in step. Returns it with its images.
async fn document(core: &MailxCore, source: &BodySource, id: &str) -> (String, Vec<String>) {
    let html = source.document(core).await.expect("cached document");
    let html = render::fold_quotes(&html, "Quoted text");
    let (subject, received_at) = core
        .email_l1_context(id.to_owned())
        .await
        .expect("action item context");
    let (html, _) = action_detect::annotate_html(
        &html,
        &subject,
        received_at.as_deref(),
        action_detect::MAX_DETECTED_ITEMS,
    );
    let html = render::prepare_autosize_html(&html);
    let mut images = Vec::new();
    let html = render::bind_resources(&html, |binding| match binding {
        ResourceBinding::Remote { .. } => None,
        ResourceBinding::Part { content_id } => {
            images.push(content_id.to_owned());
            Some(resource_url("part", id, content_id))
        }
        ResourceBinding::PartIndex { index } => {
            Some(resource_url("partindex", id, &index.to_string()))
        }
        ResourceBinding::Link { index } => Some(resource_url("link", id, &index.to_string())),
        ResourceBinding::Action { index } => Some(resource_url("action", id, &index.to_string())),
    });
    let css = render_body_css(&AppearanceSettings::default(), false);
    let page = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>{css}</style></head><body><div class=\"mailx-page\">{html}</div></body></html>"
    );
    (page, images)
}

async fn open(fixture: &BodyBenchFixture, id: &str, download: bool) -> Sample {
    let core = &fixture.core;
    let mut sample = Sample::default();

    let started = Instant::now();
    let detail = {
        let (core, id) = (core.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || core.get_email(&id))
            .await
            .expect("detail task")
            .expect("email detail")
    };
    sample.detail = milliseconds(started);
    assert_eq!(detail.body.is_none(), download, "unexpected cache state");

    if download {
        fixture.diagnostics.clear();
        let started = Instant::now();
        let detail = core.fetch_body(id.to_owned()).await.expect("fetch body");
        sample.fetch = milliseconds(started);
        assert!(
            detail.body.is_some(),
            "body was not downloaded: {:?}",
            detail.body_failure
        );
        for event in fixture.diagnostics.snapshot() {
            if let DiagnosticEvent::BodyFetch {
                connect_ms,
                transfer_ms,
                process_ms,
                ..
            } = event
            {
                sample.fetch_connect += connect_ms as f64;
                sample.fetch_transfer += transfer_ms as f64;
                sample.fetch_process += process_ms as f64;
            }
        }
    }

    let started = Instant::now();
    {
        let (core, id) = (core.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || core.is_email_sender_blocked(&id))
            .await
            .expect("sender task")
            .expect("sender rule");
    }
    let links = core
        .body_links(id.to_owned(), None)
        .await
        .expect("body links");
    let source = BodySource::from(links.binding);
    sample.prepare = milliseconds(started);

    let started = Instant::now();
    let (page, images) = document(core, &source, id).await;
    sample.document = milliseconds(started);
    std::hint::black_box(page);

    if !images.is_empty() {
        let started = Instant::now();
        let loaded = join_all(images.into_iter().map(|cid| source.part(core, cid))).await;
        sample.images = milliseconds(started);
        for image in loaded {
            std::hint::black_box(image.expect("inline image"));
        }
    }
    sample
}

type Samples = BTreeMap<(Scenario, usize), Vec<Vec<Sample>>>;

/// Opens the given messages in order; every call is one run of `scenario`.
async fn run(
    fixture: &BodyBenchFixture,
    scenario: Scenario,
    messages: &[(usize, String)],
    samples: &mut Samples,
) {
    let mut by_kind: BTreeMap<usize, Vec<Sample>> = BTreeMap::new();
    for (kind, id) in messages {
        if matches!(
            scenario,
            Scenario::DownloadConnect | Scenario::GraphFirst | Scenario::GraphHovered
        ) {
            fixture.drop_sessions();
        }
        if scenario == Scenario::GraphHovered {
            fixture.core.warm_body_session(id.clone());
            tokio::time::sleep(HOVER_BEFORE_CLICK).await;
        }
        let sample = open(fixture, id, scenario != Scenario::Cached).await;
        by_kind.entry(*kind).or_default().push(sample);
    }
    for (kind, run) in by_kind {
        samples.entry((scenario, kind)).or_default().push(run);
    }
}

fn median(values: impl IntoIterator<Item = f64>) -> f64 {
    percentile(values, 50)
}

/// Nearest-rank percentile; the median of an even count is the mean of the middle two.
fn percentile(values: impl IntoIterator<Item = f64>, percent: usize) -> f64 {
    let mut values = values.into_iter().collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    if values.is_empty() {
        return 0.0;
    }
    if percent == 50 && values.len().is_multiple_of(2) {
        return (values[values.len() / 2 - 1] + values[values.len() / 2]) / 2.0;
    }
    values[(values.len() * percent).div_ceil(100).max(1) - 1]
}

/// A fixed amount of single-threaded work. A second value well above the first
/// means the machine slowed down during the measurement (power, heat, or
/// Windows moving a background process to efficiency cores).
fn cpu_calibration() -> f64 {
    let started = Instant::now();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..50_000_000u32 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
    }
    std::hint::black_box(state);
    milliseconds(started)
}

/// What a 40 ms simulated round trip really takes with this system's timer.
async fn round_trip_calibration() -> f64 {
    let mut values = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        tokio::time::sleep(network().command_rtt).await;
        values.push(milliseconds(started));
    }
    median(values)
}

fn print_table(samples: &Samples) {
    println!(
        "| Scenario | Mail | Ready median (ms) | Run medians min–max | p95 | detail | fetch (connect / transfer / process) | prepare | document | + images |"
    );
    println!("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    for ((scenario, kind), runs) in samples {
        let run_medians = runs
            .iter()
            .map(|run| median(run.iter().map(Sample::ready)))
            .collect::<Vec<_>>();
        let all = runs.iter().flatten().copied().collect::<Vec<_>>();
        let stage = |read: fn(&Sample) -> f64| median(all.iter().map(read));
        let fetch = if *scenario == Scenario::Cached {
            "-".to_owned()
        } else {
            format!(
                "{:.0} ({:.0} / {:.0} / {:.0})",
                stage(|s| s.fetch),
                stage(|s| s.fetch_connect),
                stage(|s| s.fetch_transfer),
                stage(|s| s.fetch_process)
            )
        };
        let images = stage(|s| s.images);
        println!(
            "| {} | {} | {:.1} | {:.1}–{:.1} | {:.1} | {:.1} | {} | {:.1} | {:.1} | {} |",
            scenario.label(),
            ReaderMailKind::ALL[*kind].label(),
            median(run_medians.iter().copied()),
            run_medians.iter().copied().fold(f64::INFINITY, f64::min),
            run_medians.iter().copied().fold(0.0, f64::max),
            percentile(all.iter().map(Sample::ready), 95),
            stage(|s| s.detail),
            fetch,
            stage(|s| s.prepare),
            stage(|s| s.document),
            if images > 0.0 {
                format!("{images:.1}")
            } else {
                "-".to_owned()
            },
        );
    }
}

fn samples_json(samples: &Samples) -> serde_json::Value {
    samples
        .iter()
        .map(|((scenario, kind), runs)| {
            json!({
                "scenario": scenario.label(),
                "mail": ReaderMailKind::ALL[*kind].label(),
                "runs": runs.iter().map(|run| run.iter().map(|s| json!({
                    "ready": s.ready(), "withImages": s.with_images(), "detail": s.detail,
                    "fetch": s.fetch, "fetchConnect": s.fetch_connect,
                    "fetchTransfer": s.fetch_transfer, "fetchProcess": s.fetch_process,
                    "prepare": s.prepare, "document": s.document, "images": s.images,
                })).collect::<Vec<_>>()).collect::<Vec<_>>(),
            })
        })
        .collect()
}

fn main() {
    let runs = std::env::var("BODY_OPEN_RUNS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(10)
        .max(5);
    let download_runs = runs.div_ceil(2).max(5);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio bench runtime");

    let fixture = rt.block_on(async {
        BodyBenchFixture::open_50k(
            &tokio::runtime::Handle::current(),
            build_corpus_reader_kinds(),
            instant_network(),
        )
    });
    let kind_of = |index: usize| {
        let kind = ReaderMailKind::of_top50(index);
        ReaderMailKind::ALL
            .iter()
            .position(|other| *other == kind)
            .expect("listed kind")
    };
    // Kinds take turns, so a slow moment does not fall on one kind alone.
    let mut messages = fixture
        .top50_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (index % 10, kind_of(index), id.clone()))
        .collect::<Vec<_>>();
    messages.sort();
    let messages = messages
        .into_iter()
        .map(|(_, kind, id)| (kind, id))
        .collect::<Vec<_>>();
    let (downloads, rest) = messages.split_at(DOWNLOADS_PER_KIND * ReaderMailKind::ALL.len());
    let primer = &rest[0].1;
    // The same mail again, in a Microsoft 365 mailbox.
    let graph = rt.block_on(async {
        fixture.add_graph_mailbox(
            &tokio::runtime::Handle::current(),
            &build_corpus_reader_kinds(),
        )
    });
    let in_graph = |id: &String| {
        let index = fixture.top50_ids.iter().position(|other| other == id);
        graph.ids[index.expect("top 50 message")].clone()
    };
    let graph_downloads = downloads
        .iter()
        .map(|(kind, id)| (*kind, in_graph(id)))
        .collect::<Vec<_>>();
    let graph_primer = in_graph(primer);

    let cpu_before = cpu_calibration();
    let mut samples = Samples::new();

    // Cached: put every body in the cache, then open each once unmeasured.
    rt.block_on(async {
        for (_, id) in &messages {
            fixture
                .core
                .fetch_body(id.clone())
                .await
                .expect("fill cache");
        }
        run(&fixture, Scenario::Cached, &messages, &mut Samples::new()).await;
        for _ in 0..runs {
            run(&fixture, Scenario::Cached, &messages, &mut samples).await;
        }
    });

    let round_trip = rt.block_on(round_trip_calibration());
    for _ in 0..download_runs {
        fixture.reset_top50(network());
        rt.block_on(async {
            fixture
                .core
                .fetch_body(primer.clone())
                .await
                .expect("open the connection");
            run(&fixture, Scenario::DownloadReused, downloads, &mut samples).await;
        });
        fixture.reset_top50(network());
        rt.block_on(run(
            &fixture,
            Scenario::DownloadConnect,
            downloads,
            &mut samples,
        ));

        fixture.reset_graph(&graph, network());
        rt.block_on(async {
            fixture
                .core
                .fetch_body(graph_primer.clone())
                .await
                .expect("open the connection");
            run(
                &fixture,
                Scenario::GraphNext,
                &graph_downloads,
                &mut samples,
            )
            .await;
        });
        for scenario in [Scenario::GraphFirst, Scenario::GraphHovered] {
            fixture.reset_graph(&graph, network());
            rt.block_on(run(&fixture, scenario, &graph_downloads, &mut samples));
        }
    }
    let cpu_after = cpu_calibration();

    println!("\n=== MailX body open: click to document ready ===");
    println!(
        "Runs x opens per kind: {runs} x {} cached, {download_runs} x {DOWNLOADS_PER_KIND} downloaded | 40 ms round trip measured as {round_trip:.1} ms | CPU calibration {cpu_before:.0} ms before, {cpu_after:.0} ms after",
        messages.len() / ReaderMailKind::ALL.len(),
    );
    print_table(&samples);

    if let Some(path) = std::env::var_os("BODY_OPEN_JSON") {
        let report = json!({
            "runs": runs,
            "downloadRuns": download_runs,
            "roundTripMs": round_trip,
            "cpuCalibrationMs": [cpu_before, cpu_after],
            "samples": samples_json(&samples),
        });
        std::fs::write(&path, report.to_string()).expect("write BODY_OPEN_JSON");
    }
}
