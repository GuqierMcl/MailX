//! Hybrid Logical Clock (HLC) for decentralized record-level convergence.
//!
//! Encoded as fixed-width `"{physical_ms:013}-{logical:04}-{device_id}"` so
//! lexicographic string ordering matches struct ordering identically.

use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Maximum acceptable future physical-clock drift from a remote device (24 hours).
pub const MAX_CLOCK_DRIFT_MS: u64 = 86_400_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClockDriftError {
    FutureDriftExceeded { remote_ms: u64, now_ms: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HlcTimestamp {
    pub physical_ms: u64,
    pub logical: u16,
    pub device_id: String,
}

impl HlcTimestamp {
    pub fn zero() -> Self {
        Self {
            physical_ms: 0,
            logical: 0,
            device_id: "00000000".to_owned(),
        }
    }

    pub fn new(physical_ms: u64, logical: u16, device_id: impl Into<String>) -> Self {
        Self {
            physical_ms,
            logical,
            device_id: device_id.into(),
        }
    }

    pub fn encode(&self) -> String {
        format!(
            "{:013}-{:04}-{}",
            self.physical_ms, self.logical, self.device_id
        )
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.splitn(3, '-');
        let physical_str = parts.next()?;
        let logical_str = parts.next()?;
        let device_id = parts.next()?;
        if physical_str.len() < 13 || logical_str.len() != 4 || device_id.trim().is_empty() {
            return None;
        }
        let physical_ms = physical_str.parse::<u64>().ok()?;
        let logical = logical_str.parse::<u16>().ok()?;
        Some(Self {
            physical_ms,
            logical,
            device_id: device_id.to_owned(),
        })
    }

    /// Advances the local HLC for a local mutation event.
    pub fn tick(last: &Self, now_ms: u64, device_id: &str) -> Self {
        if now_ms > last.physical_ms {
            Self::new(now_ms, 0, device_id)
        } else {
            Self::new(last.physical_ms, last.logical.saturating_add(1), device_id)
        }
    }

    /// Advances the local HLC upon observing a remote HLC, rejecting timestamps
    /// that exceed `MAX_CLOCK_DRIFT_MS` into the future.
    pub fn receive(
        last: &Self,
        remote: &Self,
        now_ms: u64,
        device_id: &str,
    ) -> Result<Self, ClockDriftError> {
        if remote.physical_ms > now_ms.saturating_add(MAX_CLOCK_DRIFT_MS) {
            return Err(ClockDriftError::FutureDriftExceeded {
                remote_ms: remote.physical_ms,
                now_ms,
            });
        }
        let max_pt = now_ms.max(last.physical_ms).max(remote.physical_ms);
        let logical = if max_pt == last.physical_ms && max_pt == remote.physical_ms {
            last.logical.max(remote.logical).saturating_add(1)
        } else if max_pt == last.physical_ms {
            last.logical.saturating_add(1)
        } else if max_pt == remote.physical_ms {
            remote.logical.saturating_add(1)
        } else {
            0
        };
        Ok(Self::new(max_pt, logical, device_id))
    }
}

impl Ord for HlcTimestamp {
    fn cmp(&self, other: &Self) -> Ordering {
        self.physical_ms
            .cmp(&other.physical_ms)
            .then_with(|| self.logical.cmp(&other.logical))
            .then_with(|| self.device_id.cmp(&other.device_id))
    }
}

impl PartialOrd for HlcTimestamp {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for HlcTimestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.encode())
    }
}

impl Serialize for HlcTimestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.encode())
    }
}

impl<'de> Deserialize<'de> for HlcTimestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| serde::de::Error::custom("invalid HLC timestamp"))
    }
}

pub fn now_utc_ms() -> u64 {
    let ms = chrono::Utc::now().timestamp_millis();
    u64::try_from(ms).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_parse_preserve_lexicographic_order() {
        let a = HlcTimestamp::new(1_700_000_000_000, 0, "dev_a");
        let b = HlcTimestamp::new(1_700_000_000_000, 1, "dev_a");
        let c = HlcTimestamp::new(1_700_000_000_000, 1, "dev_b");
        let d = HlcTimestamp::new(1_700_000_000_001, 0, "dev_a");

        assert!(a < b && b < c && c < d);
        assert!(a.encode() < b.encode() && b.encode() < c.encode() && c.encode() < d.encode());
        for ts in [&a, &b, &c, &d] {
            assert_eq!(HlcTimestamp::parse(&ts.encode()).as_ref(), Some(ts));
        }
    }

    #[test]
    fn tick_stays_monotonic_when_wall_clock_moves_backward() {
        let t1 = HlcTimestamp::tick(&HlcTimestamp::zero(), 1_700_000_000_500, "dev_a");
        let t2 = HlcTimestamp::tick(&t1, 1_700_000_000_100, "dev_a");
        let t3 = HlcTimestamp::tick(&t2, 1_700_000_000_900, "dev_a");

        assert_eq!(t1.physical_ms, 1_700_000_000_500);
        assert_eq!(t1.logical, 0);
        assert_eq!(t2.physical_ms, 1_700_000_000_500);
        assert_eq!(t2.logical, 1);
        assert_eq!(t3.physical_ms, 1_700_000_000_900);
        assert_eq!(t3.logical, 0);
        assert!(t1 < t2 && t2 < t3);
    }

    #[test]
    fn receive_rejects_excessive_future_clock_drift() {
        let local = HlcTimestamp::new(1_700_000_000_000, 0, "dev_a");
        let poisoned = HlcTimestamp::new(1_700_000_000_000 + MAX_CLOCK_DRIFT_MS + 1, 0, "dev_b");
        assert!(HlcTimestamp::receive(&local, &poisoned, 1_700_000_000_000, "dev_a").is_err());

        let valid = HlcTimestamp::new(1_700_000_000_000 + 60_000, 3, "dev_b");
        let merged = HlcTimestamp::receive(&local, &valid, 1_700_000_000_000, "dev_a").unwrap();
        assert_eq!(merged.physical_ms, valid.physical_ms);
        assert_eq!(merged.logical, 4);
        assert!(merged > valid);
    }
}
