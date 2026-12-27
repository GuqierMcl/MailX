//! RFC 8305 Happy Eyeballs dual-stack TCP connection racing.
//!
//! Sequential `TcpStream::connect(&[SocketAddr])` waits for each candidate
//! address to fail at the OS level before trying the next one. On dual-stack
//! hosts where IPv6 is advertised locally but silently blackholed upstream
//! (common on Windows Wi-Fi / ISP / proxy-residual networks), the first IPv6
//! SYN retransmission window (~21s) exceeds `CONNECT_TIMEOUT` (15s), starving
//! IPv4 candidates entirely.
//!
//! This module interleaves resolved candidates across address families
//! (preserving the OS-preferred family first) and staggers concurrent attempts
//! by [`HAPPY_EYEBALLS_DELAY`] (250ms), returning the first connected stream
//! and cancelling all remaining in-flight attempts.

use std::collections::VecDeque;
use std::future::Future;
use std::io::{Error, ErrorKind};
use std::net::SocketAddr;
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::net::TcpStream;
use tokio::time::Instant;

/// RFC 8305 §5 Connection Attempt Delay before racing the next candidate.
pub(super) const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);

/// Upper bound on deduplicated interleaved candidates to prevent an oversized
/// DNS answer from spawning excessive concurrent sockets.
const MAX_CANDIDATES: usize = 32;

/// Deduplicates `addresses` and interleaves IPv6/IPv4 candidates 1-by-1 while
/// keeping the OS resolver's preferred family (taken from `addresses[0]`) first.
///
/// Partitioning occurs before applying [`MAX_CANDIDATES`] so a long list of
/// AAAA records can never crowd out IPv4 candidates.
pub(super) fn interleave_addrs(addresses: &[SocketAddr]) -> Vec<SocketAddr> {
    let Some(first) = addresses.first() else {
        return Vec::new();
    };
    let prefer_v6 = first.is_ipv6();
    let mut primary = VecDeque::new();
    let mut secondary = VecDeque::new();

    for &addr in addresses {
        let bucket = if addr.is_ipv6() == prefer_v6 {
            &mut primary
        } else {
            &mut secondary
        };
        if !bucket.contains(&addr) {
            bucket.push_back(addr);
        }
    }

    let mut out = Vec::with_capacity((primary.len() + secondary.len()).min(MAX_CANDIDATES));
    while out.len() < MAX_CANDIDATES {
        match (primary.pop_front(), secondary.pop_front()) {
            (Some(p), Some(s)) => {
                out.push(p);
                if out.len() < MAX_CANDIDATES {
                    out.push(s);
                }
            }
            (Some(p), None) => out.push(p),
            (None, Some(s)) => out.push(s),
            (None, None) => break,
        }
    }
    out
}

/// Connects to the first reachable address in `addresses` using RFC 8305
/// staggered concurrent attempts across address families.
pub(super) async fn connect_addrs(addresses: &[SocketAddr]) -> std::io::Result<TcpStream> {
    race_connect_with(addresses, HAPPY_EYEBALLS_DELAY, TcpStream::connect).await
}

async fn run_attempt<T, Fut>(idx: usize, fut: Fut) -> (usize, std::io::Result<T>)
where
    Fut: Future<Output = std::io::Result<T>>,
{
    (idx, fut.await)
}

fn error_specificity(kind: ErrorKind) -> u8 {
    match kind {
        ErrorKind::ConnectionRefused => 3,
        ErrorKind::PermissionDenied => 2,
        ErrorKind::TimedOut => 1,
        _ => 0,
    }
}

fn update_best_error(slot: &mut Option<Error>, candidate: Error) {
    let replace = match slot {
        None => true,
        Some(existing) => error_specificity(candidate.kind()) >= error_specificity(existing.kind()),
    };
    if replace {
        *slot = Some(candidate);
    }
}

async fn race_connect_with<T, F, Fut>(
    addresses: &[SocketAddr],
    delay: Duration,
    mut connect_fn: F,
) -> std::io::Result<T>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = std::io::Result<T>>,
{
    let candidates = interleave_addrs(addresses);
    if candidates.is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "could not resolve to any addresses",
        ));
    }
    if candidates.len() == 1 {
        return connect_fn(candidates[0]).await;
    }

    let mut in_flight = FuturesUnordered::new();
    in_flight.push(run_attempt(0, connect_fn(candidates[0])));
    let mut next_idx = 1usize;
    let mut latest_launched = 0usize;
    let mut best_error: Option<Error> = None;

    let stagger_timer = tokio::time::sleep(delay);
    tokio::pin!(stagger_timer);

    while !in_flight.is_empty() {
        tokio::select! {
            biased;
            Some((idx, outcome)) = in_flight.next() => {
                match outcome {
                    Ok(stream) => return Ok(stream),
                    Err(error) => {
                        update_best_error(&mut best_error, error);
                        if next_idx < candidates.len()
                            && (in_flight.is_empty() || idx == latest_launched)
                        {
                            let launch_idx = next_idx;
                            in_flight.push(run_attempt(
                                launch_idx,
                                connect_fn(candidates[launch_idx]),
                            ));
                            latest_launched = launch_idx;
                            next_idx += 1;
                            if next_idx < candidates.len() {
                                stagger_timer.as_mut().reset(Instant::now() + delay);
                            }
                        }
                    }
                }
            }
            () = &mut stagger_timer, if next_idx < candidates.len() => {
                let launch_idx = next_idx;
                in_flight.push(run_attempt(
                    launch_idx,
                    connect_fn(candidates[launch_idx]),
                ));
                latest_launched = launch_idx;
                next_idx += 1;
                if next_idx < candidates.len() {
                    stagger_timer.as_mut().reset(Instant::now() + delay);
                }
            }
        }
    }

    Err(best_error.unwrap_or_else(|| {
        Error::new(
            ErrorKind::InvalidInput,
            "could not resolve to any addresses",
        )
    }))
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::time::Instant;

    use super::*;

    fn v4(last: u8) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, last)), 993)
    }

    fn v6(last: u16) -> SocketAddr {
        SocketAddr::new(
            IpAddr::V6(Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, last)),
            993,
        )
    }

    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn interleave_preserves_preferred_family_deduplicates_and_caps_fairly() {
        assert!(interleave_addrs(&[]).is_empty());

        // IPv6 preferred with duplicates and extra IPv6 records.
        assert_eq!(
            interleave_addrs(&[v6(1), v6(2), v6(1), v6(3), v4(1), v4(2), v4(1)]),
            vec![v6(1), v4(1), v6(2), v4(2), v6(3)]
        );

        // IPv4 preferred keeps IPv4 first.
        assert_eq!(
            interleave_addrs(&[v4(1), v4(2), v6(1), v6(2), v6(3)]),
            vec![v4(1), v6(1), v4(2), v6(2), v6(3)]
        );

        // Single family preserves order.
        assert_eq!(interleave_addrs(&[v4(1), v4(2)]), vec![v4(1), v4(2)]);

        // Oversized AAAA list must not starve A records when capped.
        let mut flooded: Vec<SocketAddr> = (1..=40).map(v6).collect();
        flooded.extend((1..=5).map(v4));
        let interleaved = interleave_addrs(&flooded);
        assert_eq!(interleaved.len(), MAX_CANDIDATES);
        for i in 0..5 {
            assert_eq!(interleaved[i * 2], v6((i + 1) as u16));
            assert_eq!(interleaved[i * 2 + 1], v4((i + 1) as u8));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn blackholed_ipv6_falls_back_to_ipv4_after_delay() {
        let attempted = Arc::new(Mutex::new(Vec::new()));
        let v6_dropped = Arc::new(AtomicBool::new(false));
        let started = Instant::now();

        let attempted_clone = Arc::clone(&attempted);
        let v6_dropped_clone = Arc::clone(&v6_dropped);
        let winner = race_connect_with(&[v6(1), v6(2), v4(1)], HAPPY_EYEBALLS_DELAY, move |addr| {
            attempted_clone.lock().unwrap().push(addr);
            let v6_dropped = Arc::clone(&v6_dropped_clone);
            async move {
                if addr.is_ipv6() {
                    let _guard = DropFlag(v6_dropped);
                    std::future::pending::<std::io::Result<SocketAddr>>().await
                } else {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok(addr)
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(winner, v4(1));
        assert_eq!(started.elapsed(), Duration::from_millis(270));
        assert_eq!(*attempted.lock().unwrap(), vec![v6(1), v4(1)]);
        assert!(v6_dropped.load(Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn fast_primary_does_not_open_secondary_socket() {
        let attempted = Arc::new(Mutex::new(Vec::new()));
        let started = Instant::now();

        let attempted_clone = Arc::clone(&attempted);
        let winner = race_connect_with(&[v6(1), v4(1)], HAPPY_EYEBALLS_DELAY, move |addr| {
            attempted_clone.lock().unwrap().push(addr);
            async move {
                tokio::time::sleep(Duration::from_millis(40)).await;
                Ok(addr)
            }
        })
        .await
        .unwrap();

        assert_eq!(winner, v6(1));
        assert_eq!(started.elapsed(), Duration::from_millis(40));
        assert_eq!(*attempted.lock().unwrap(), vec![v6(1)]);
    }

    #[tokio::test(start_paused = true)]
    async fn immediate_primary_failure_starts_fallback_without_delay() {
        let attempted = Arc::new(Mutex::new(Vec::new()));
        let started = Instant::now();

        let attempted_clone = Arc::clone(&attempted);
        let winner = race_connect_with(&[v6(1), v4(1)], HAPPY_EYEBALLS_DELAY, move |addr| {
            attempted_clone.lock().unwrap().push(addr);
            async move {
                if addr.is_ipv6() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    Err(Error::new(ErrorKind::AddrNotAvailable, "no ipv6 route"))
                } else {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    Ok(addr)
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(winner, v4(1));
        assert_eq!(started.elapsed(), Duration::from_millis(20));
        assert_eq!(*attempted.lock().unwrap(), vec![v6(1), v4(1)]);
    }

    #[tokio::test(start_paused = true)]
    async fn latest_attempt_immediate_failure_advances_while_earlier_attempt_stalls() {
        let attempted = Arc::new(Mutex::new(Vec::new()));
        let started = Instant::now();

        let attempted_clone = Arc::clone(&attempted);
        let winner = race_connect_with(
            &[v6(1), v6(2), v4(1), v4(2)],
            HAPPY_EYEBALLS_DELAY,
            move |addr| {
                attempted_clone.lock().unwrap().push(addr);
                async move {
                    if addr == v6(1) {
                        std::future::pending::<std::io::Result<SocketAddr>>().await
                    } else if addr == v4(1) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        Err(Error::new(ErrorKind::ConnectionRefused, "refused"))
                    } else if addr == v6(2) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        Err(Error::new(ErrorKind::AddrNotAvailable, "unreachable"))
                    } else {
                        tokio::time::sleep(Duration::from_millis(15)).await;
                        Ok(addr)
                    }
                }
            },
        )
        .await
        .unwrap();

        assert_eq!(winner, v4(2));
        // 250ms (stagger past v6(1)) + 5ms (v4(1) fails) + 5ms (v6(2) fails) + 15ms (v4(2) wins)
        assert_eq!(started.elapsed(), Duration::from_millis(275));
        assert_eq!(*attempted.lock().unwrap(), vec![v6(1), v4(1), v6(2), v4(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn error_selection_preserves_most_specific_failure() {
        let err = race_connect_with(
            &[v6(1), v4(1)],
            HAPPY_EYEBALLS_DELAY,
            move |addr| async move {
                if addr.is_ipv6() {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    Err::<SocketAddr, _>(Error::new(ErrorKind::AddrNotAvailable, "no ipv6 route"))
                } else {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    Err(Error::new(ErrorKind::ConnectionRefused, "port closed"))
                }
            },
        )
        .await
        .unwrap_err();

        assert_eq!(err.kind(), ErrorKind::ConnectionRefused);
    }

    #[tokio::test]
    async fn real_tcp_connect_falls_back_from_ipv6_to_ipv4() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(b"happy-eyeballs").await.unwrap();
        });

        let mut stream = tokio::time::timeout(
            Duration::from_secs(5),
            connect_addrs(&[
                SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            ]),
        )
        .await
        .unwrap()
        .unwrap();

        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        assert_eq!(buf, b"happy-eyeballs");
        server.await.unwrap();
    }
}
