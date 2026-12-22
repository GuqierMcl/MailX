//! Pure update policy shared by the desktop and server hosts: release manifest
//! parsing, SemVer ordering, and the snapshot wire shape the frontend reads.
//! Nothing here touches the network, storage, or a UI toolkit.

use std::cmp::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::settings::UpdateSource;

/// The release notes come from a remote manifest: cap what reaches the UI.
pub const NOTES_LIMIT: usize = 20_000;
/// The release manifest is a few kilobytes: a slow answer means a broken
/// network, not a slow link.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// Each source gets half of the check budget so primary + fallback still
/// completes within `CHECK_TIMEOUT`.
pub const CHECK_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(CHECK_TIMEOUT.as_secs() / 2);

pub const GITHUB_MANIFEST_URL: &str =
    "https://github.com/GuqierMcl/MailX/releases/latest/download/latest.json";
pub const CNB_MANIFEST_URL: &str =
    "https://cnb.cool/NIEEX/MailX/-/releases/latest/download/latest.json";

pub fn check_endpoints(source: UpdateSource) -> [&'static str; 2] {
    match source {
        UpdateSource::Github => [GITHUB_MANIFEST_URL, CNB_MANIFEST_URL],
        UpdateSource::Cnb => [CNB_MANIFEST_URL, GITHUB_MANIFEST_URL],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureStage {
    Check,
    Download,
    Install,
}

/// Release information stays available while its package is downloading or ready.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseDetails {
    pub current: String,
    pub notes: Option<String>,
    /// Publication time, seconds since the Unix epoch.
    pub date: Option<i64>,
}

/// What the frontend may know. Download failures retain the release details,
/// while remote and system error text never reaches the UI or the logs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum UpdateState {
    Idle,
    Checking,
    #[serde(rename_all = "camelCase")]
    Available {
        version: String,
        #[serde(flatten)]
        details: ReleaseDetails,
    },
    #[serde(rename_all = "camelCase")]
    Downloading {
        version: String,
        #[serde(flatten)]
        details: ReleaseDetails,
        downloaded: u64,
        total: Option<u64>,
    },
    Ready {
        version: String,
        #[serde(flatten)]
        details: ReleaseDetails,
    },
    Failed {
        stage: FailureStage,
        /// The version whose download failed, so the modal can still name it.
        version: Option<String>,
        #[serde(flatten)]
        details: Option<ReleaseDetails>,
    },
}

impl UpdateState {
    /// Recheck known releases too: a release can be withdrawn or superseded.
    pub fn may_check(&self) -> bool {
        !matches!(self, Self::Checking | Self::Downloading { .. })
    }

    pub fn may_download(&self) -> bool {
        matches!(
            self,
            Self::Available { .. }
                | Self::Failed {
                    stage: FailureStage::Download | FailureStage::Install,
                    ..
                }
        )
    }

    pub fn may_cancel(&self) -> bool {
        matches!(self, Self::Downloading { .. })
    }

    pub fn may_restart(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// Details of the version that was just installed so the app can render
/// localized release notes offline even after the one-time toast is dismissed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledUpdate {
    pub version: String,
    #[serde(flatten)]
    pub details: ReleaseDetails,
}

/// What the frontend receives: the state plus what this edition can do with
/// it. A server edition reports `can_install: false` and only notifies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub can_install: bool,
    pub install_on_quit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_update_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_update: Option<InstalledUpdate>,
    #[serde(flatten)]
    pub state: UpdateState,
}

pub fn cap_notes(notes: Option<String>) -> Option<String> {
    let notes = notes?;
    let notes = notes.trim();
    if notes.is_empty() {
        return None;
    }
    Some(notes.chars().take(NOTES_LIMIT).collect())
}

/// The part of `latest.json` every edition reads. `platforms` is not here:
/// a notify-only edition has no use for it and must not require it.
#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub pub_date: Option<String>,
}

pub fn parse_manifest(text: &str) -> Option<Manifest> {
    let mut manifest: Manifest = serde_json::from_str(text).ok()?;
    Version::parse(&manifest.version)?;
    manifest.version = normalize_version(&manifest.version);
    Some(manifest)
}

/// The manifest's version is shown and turned into a release tag URL, so a
/// tolerated leading `v`, surrounding whitespace or build metadata is removed
/// before it reaches the UI.
fn normalize_version(text: &str) -> String {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    text.split('+').next().unwrap_or(text).to_owned()
}

/// `MAJOR.MINOR.PATCH[-prerelease]`, ordered like semver (build metadata is
/// ignored). A leading `v` is tolerated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<PreIdent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreIdent {
    Number(u64),
    Text(String),
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = core.split('.');
        let mut parts = [0_u64; 3];
        for part in &mut parts {
            *part = numbers.next()?.parse().ok()?;
        }
        if numbers.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre
                .split('.')
                .map(|ident| match ident.parse::<u64>() {
                    Ok(number) => Some(PreIdent::Number(number)),
                    Err(_) if !ident.is_empty() => Some(PreIdent::Text(ident.to_string())),
                    Err(_) => None,
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { core: parts, pre })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A release outranks its own pre-releases.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
        }
    }
}

/// Whether `candidate` is a newer version than `current`. Unparseable input
/// is never newer.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (Version::parse(current), Version::parse(candidate)) {
        (Some(current), Some(candidate)) => candidate > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_like_semver() {
        let ordered = [
            "0.1.0-alpha.2",
            "0.1.0-alpha.10",
            "0.1.0-beta",
            "0.1.0",
            "0.1.1",
            "0.2.0",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(is_newer(pair[0], pair[1]), "{pair:?}");
            assert!(!is_newer(pair[1], pair[0]), "{pair:?}");
        }
        assert!(!is_newer("0.1.0", "v0.1.0+build5"));
        assert!(is_newer("v0.1.0", "0.1.1"));
    }

    #[test]
    fn unparseable_versions_are_never_newer() {
        for bad in ["", "1", "1.2", "1.2.3.4", "a.b.c", "1.2.3-", "1.2.3-a..b"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
            assert!(!is_newer("0.1.0", bad), "{bad}");
            assert!(!is_newer(bad, "0.1.0"), "{bad}");
        }
    }

    #[test]
    fn manifests_parse_without_platforms() {
        let text = r#"{"version":"0.2.0","notes":"- fixed","pub_date":"2026-01-02T03:04:05Z"}"#;
        let manifest = parse_manifest(text).unwrap();
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.notes.as_deref(), Some("- fixed"));
        assert_eq!(manifest.pub_date.as_deref(), Some("2026-01-02T03:04:05Z"));
        let bare = parse_manifest(r#"{"version":"0.2.0"}"#).unwrap();
        assert_eq!((bare.notes, bare.pub_date), (None, None));
        let full =
            r#"{"version":"0.2.0","platforms":{"darwin-aarch64":{"url":"u","signature":"s"}}}"#;
        assert!(parse_manifest(full).is_some());
        let normalized = parse_manifest(r#"{"version":" v0.2.0+build.5 "}"#).unwrap();
        assert_eq!(normalized.version, "0.2.0");
    }

    #[test]
    fn invalid_manifests_are_rejected() {
        for bad in ["", "{}", "[]", r#"{"version":"soon"}"#, r#"{"version":3}"#] {
            assert!(parse_manifest(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn notes_are_trimmed_and_capped() {
        assert_eq!(cap_notes(None), None);
        assert_eq!(cap_notes(Some("  \n ".into())), None);
        assert_eq!(cap_notes(Some(" hi ".into())).as_deref(), Some("hi"));
        let long = "字".repeat(NOTES_LIMIT + 10);
        assert_eq!(cap_notes(Some(long)).unwrap().chars().count(), NOTES_LIMIT);
    }

    #[test]
    fn snapshots_carry_the_capability_flat() {
        let json = serde_json::to_value(Snapshot {
            can_install: false,
            install_on_quit: false,
            installed_update_version: Some("0.1.0".into()),
            installed_update: Some(InstalledUpdate {
                version: "0.1.0".into(),
                details: ReleaseDetails {
                    current: "0.0.9".into(),
                    notes: Some("- Installed note".into()),
                    date: Some(1767254400),
                },
            }),
            state: UpdateState::Available {
                version: "0.2.0".into(),
                details: ReleaseDetails {
                    current: "0.1.0".into(),
                    notes: None,
                    date: None,
                },
            },
        })
        .unwrap();
        assert_eq!(json["canInstall"], false);
        assert_eq!(json["installedUpdateVersion"], "0.1.0");
        assert_eq!(json["installedUpdate"]["version"], "0.1.0");
        assert_eq!(json["installedUpdate"]["current"], "0.0.9");
        assert_eq!(json["installedUpdate"]["notes"], "- Installed note");
        assert_eq!(json["installedUpdate"]["date"], 1767254400);
        assert_eq!(json["phase"], "available");
        assert_eq!(json["version"], "0.2.0");
        assert_eq!(json["current"], "0.1.0");
    }
}
