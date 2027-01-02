use super::channels::RateLimit;
use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};
use tokio::time::Instant;

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
const MAX_KEYS: usize = 256;

#[derive(Default)]
pub(super) struct Limits(HashMap<[u8; 32], Bucket>);

#[derive(Default)]
struct Bucket {
    times: VecDeque<Instant>,
    // Keep the duration separate. A server can name a delay larger than Instant supports.
    wait: Option<(Instant, Duration)>,
}

impl Bucket {
    fn remaining(&self, now: Instant) -> Duration {
        self.wait.map_or(Duration::ZERO, |(start, duration)| {
            duration.saturating_sub(now.saturating_duration_since(start))
        })
    }
}

impl Limits {
    pub fn defer(&mut self, limits: &[RateLimit], now: Instant, seconds: u64) {
        let wait = Duration::from_secs(seconds);
        for limit in limits {
            // Reservations live for at least a minute, longer than the transport timeout.
            if let Some(bucket) = self.0.get_mut(&limit.key)
                && wait > bucket.remaining(now)
            {
                bucket.wait = Some((now, wait));
            }
        }
    }

    /// Reserve every associated bucket together, including shared robot keys.
    pub fn reserve(&mut self, limits: &[RateLimit], now: Instant) -> Result<(), Instant> {
        if limits.is_empty() {
            return Ok(());
        }
        self.0.retain(|_, bucket| {
            let times = &mut bucket.times;
            while times
                .front()
                .is_some_and(|at| now.duration_since(*at) >= MINUTE)
            {
                times.pop_front();
            }
            !times.is_empty() || !bucket.remaining(now).is_zero()
        });
        let mut ready = now;
        let mut new_keys = 0;
        for limit in limits {
            let Some(bucket) = self.0.get(&limit.key) else {
                new_keys += 1;
                continue;
            };
            ready = ready.max(now + bucket.remaining(now).min(super::display::LIFETIME));
            let times = &bucket.times;
            for (count, window) in [(limit.per_second, SECOND), (limit.per_minute, MINUTE)] {
                if count != 0 && times.len() >= count {
                    ready = ready.max(times[times.len() - count] + window);
                }
            }
        }
        if self.0.len() + new_keys > MAX_KEYS {
            return Err(now + MINUTE);
        }
        if ready > now {
            return Err(ready);
        }
        for limit in limits {
            let times = &mut self.0.entry(limit.key).or_default().times;
            if limit.per_second == 0 && limit.per_minute == 0 {
                times.clear();
            }
            times.push_back(now);
        }
        Ok(())
    }
}

#[test]
fn excessive_wait_cannot_overflow_or_be_shortened_by_another_response() {
    let mut limits = Limits::default();
    let keys = [RateLimit::shared(&["synthetic"], 0, 0)];
    let now = Instant::now();
    limits.reserve(&keys, now).unwrap();
    limits.defer(&keys, now, u64::MAX);
    limits.defer(&keys, now + SECOND, 1);
    let later = now + MINUTE * 10;
    assert_eq!(
        limits.reserve(&keys, later),
        Err(later + super::display::LIFETIME)
    );
}
