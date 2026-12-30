//! Directory identifiers include the opened root and destination identities. A stale
//! browser cannot redirect a pending job by changing the configured default.
use super::{Failure, Result, Service};
use icu_properties::{CodePointMapData, props::GeneralCategory};
use rusqlite::OptionalExtension;
use rustix::fs::{self, FileType, Mode, OFlags};
use rustix::io::retry_on_intr;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
pub(super) const CREATE: OFlags = OFlags::RDWR
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
#[derive(Clone, Debug, Serialize)]
pub(super) struct Directory {
    pub id: String,
    pub path: String,
}
pub(super) struct OpenDir {
    pub handle: File,
    pub info: Directory,
    pub(super) protected: Arc<Vec<(u64, u64)>>,
    pub(super) worker: Arc<super::worker::Worker>,
}

fn component(name: &str) -> bool {
    name.trim() == name && file_component(name)
}
// Core preserves non-ASCII spaces in attachment names. Directory input has
// stricter whitespace rules, but the same single-component path constraints.
pub(super) fn file_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 240
        && !name.starts_with('.')
        && name.trim_matches(' ') == name
        && !name.ends_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}
// Only directory lookup is safe to retry on explicit network failures. A
// timed-out write or rename can already have reached the server.
pub(super) fn lookup_error(error: impl Into<std::io::Error>) -> Failure {
    use std::io::ErrorKind::*;
    let error = error.into();
    match error.kind() {
        TimedOut | NotConnected | NetworkUnreachable | HostUnreachable | NetworkDown
        | ConnectionReset | ConnectionAborted | ConnectionRefused => Failure::Offline,
        _ => error.into(),
    }
}
fn identity(handle: &File) -> Result<String> {
    let m = handle.metadata().map_err(lookup_error)?;
    Ok(format!("{}:{}", m.dev(), m.ino()))
}
fn open_root(root: &Path) -> Result<File> {
    if !root.is_absolute() || root.parent().is_none() {
        return Err(Failure::Invalid);
    }
    let mut dir = retry_on_intr(|| fs::open("/", DIR, Mode::empty())).map_err(lookup_error)?;
    for segment in root.components() {
        match segment {
            Component::RootDir => continue,
            Component::Normal(s) => {
                dir = retry_on_intr(|| fs::openat(&dir, s, DIR, Mode::empty()))
                    .map_err(lookup_error)?
            }
            _ => return Err(Failure::Invalid),
        }
    }
    Ok(dir.into())
}
// A not-yet-created asset or key file can still sit below a symlink.
fn protected_path(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for ancestor in absolute.ancestors() {
        match ancestor.canonicalize() {
            Ok(base) if ancestor == absolute => return Ok(base),
            Ok(base) => {
                let suffix = absolute
                    .strip_prefix(ancestor)
                    .map_err(|_| Failure::Invalid)?;
                if suffix
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
                {
                    return Err(Failure::Invalid);
                }
                return Ok(base.join(suffix));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if ancestor.symlink_metadata().is_ok() {
                    return Err(Failure::Invalid);
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(Failure::Invalid)
}
impl Service {
    pub(super) fn root(&self) -> Result<OpenDir> {
        self.worker.check_stop()?;
        let cfg = &self.config;
        let root = cfg.export_dir.as_deref().ok_or(Failure::Offline)?;
        let handle = open_root(root).map_err(|e| {
            if e == Failure::Missing {
                Failure::Offline
            } else {
                e
            }
        })?;
        let root_id = identity(&handle)?;
        let absolute = root.canonicalize().map_err(lookup_error)?;
        if absolute.parent().is_none() {
            return Err(Failure::Invalid);
        }
        let resolved = absolute.symlink_metadata().map_err(lookup_error)?;
        if !resolved.is_dir() || format!("{}:{}", resolved.dev(), resolved.ino()) != root_id {
            return Err(Failure::Changed);
        }
        let mut protected = Vec::new();
        for path in [
            Some(&cfg.data_dir),
            Some(&cfg.data_dir.join("auth")),
            Some(&cfg.data_dir.join("mail")),
            cfg.static_dir.as_ref(),
            cfg.web_branding.custom_static_dir.as_ref(),
            cfg.external_key_path.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            let p = protected_path(path)?;
            if p.starts_with(&absolute) || absolute.starts_with(&p) {
                return Err(Failure::Invalid);
            }
            match p.metadata() {
                Ok(m) => protected.push((m.dev(), m.ino())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        if protected.contains(&(resolved.dev(), resolved.ino())) {
            return Err(Failure::Invalid);
        }
        Ok(OpenDir {
            protected: Arc::new(protected),
            worker: self.worker.clone(),
            handle,
            info: Directory {
                id: root_id,
                path: String::new(),
            },
        })
    }
    pub(super) fn directory(&self, id: &str) -> Result<OpenDir> {
        self.resolve(id).map(|(dir, _)| dir)
    }
    pub(super) fn resolve(&self, id: &str) -> Result<(OpenDir, Vec<Directory>)> {
        let mut dir = self.root()?;
        let mut trail = Vec::new();
        if id.is_empty() {
            return Ok((dir, trail));
        }
        let registered: Option<String> = self.db(|db| {
            Ok(db
                .query_row(
                    "SELECT path FROM attachment_export_directories WHERE id=?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        let path = match registered {
            Some(path) => path,
            None => self
                .browsed
                .lock()
                .map_err(|_| Failure::Storage)?
                .iter()
                .rev()
                .find(|d| d.id == id)
                .map(|d| d.path.clone())
                .ok_or(Failure::Changed)?,
        };
        for name in path.split('/') {
            let child = dir.child(name).map_err(|err| {
                if err == Failure::Missing {
                    Failure::Offline
                } else {
                    err
                }
            })?;
            // On case-insensitive shares openat("A") may open "a". Use the
            // same spelling check for selection, publication and management.
            dir.require_entry(name)?;
            dir = child;
            trail.push(dir.info.clone());
        }
        if dir.info.id != id {
            return Err(Failure::Changed);
        }
        Ok((dir, trail))
    }
}
impl OpenDir {
    pub fn identity(&self) -> Result<String> {
        identity(&self.handle)
    }
    fn require_entry(&self, name: &str) -> Result<()> {
        for entry in retry_on_intr(|| fs::Dir::read_from(&self.handle)).map_err(lookup_error)? {
            self.worker.check_stop()?;
            if entry.map_err(lookup_error)?.file_name().to_bytes() == name.as_bytes() {
                return Ok(());
            }
        }
        Err(Failure::Changed)
    }
    pub fn child(&self, name: &str) -> Result<Self> {
        self.worker.check_stop()?;
        if !component(name) || self.info.path.len() + name.len() > 1024 {
            return Err(Failure::Invalid);
        }
        let handle: File = retry_on_intr(|| fs::openat(&self.handle, name, DIR, Mode::empty()))
            .map_err(lookup_error)?
            .into();
        let meta = handle.metadata().map_err(lookup_error)?;
        if self.protected.contains(&(meta.dev(), meta.ino())) {
            return Err(Failure::Invalid);
        }
        let path = if self.info.path.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.info.path)
        };
        let id = hex::encode(Sha256::digest(format!(
            "{}:{}:{}:{name}",
            self.info.id,
            meta.dev(),
            meta.ino()
        )));
        Ok(Self {
            handle,
            info: Directory { id, path },
            protected: self.protected.clone(),
            worker: self.worker.clone(),
        })
    }
    pub fn create(&self, name: &str) -> Result<Directory> {
        // Existing folders remain addressable. Do not silently rewrite a new
        // name that would not survive a Windows or Samba round trip.
        if !component(name)
            || self.info.path.len() + name.len() > 1024
            || name.chars().any(|c| {
                CodePointMapData::<GeneralCategory>::new().get(c) == GeneralCategory::Format
            })
            || mailx_core::mail::filename::safe_file_name(Some(name), "") != name
        {
            return Err(Failure::Invalid);
        }
        retry_on_intr(|| fs::mkdirat(&self.handle, name, Mode::from_raw_mode(0o770)))?;
        Ok(self.child(name)?.info)
    }
    pub fn children(&self, filter: &str, offset: usize) -> Result<Vec<Directory>> {
        // Enumerating a share is expensive. Never open known files or unmatched
        // directories. Unknown entry types still require a no-follow directory open.
        let filter = filter.to_lowercase();
        let mut names = vec![];
        for entry in retry_on_intr(|| fs::Dir::read_from(&self.handle)).map_err(lookup_error)? {
            self.worker.check_stop()?;
            let entry = entry.map_err(lookup_error)?;
            if matches!(entry.file_type(), FileType::Directory | FileType::Unknown)
                && let Ok(name) = entry.file_name().to_str()
                && component(name)
                && (filter.is_empty() || name.to_lowercase().contains(&filter))
            {
                names.push(name.to_owned());
            }
        }
        names.sort_unstable();
        Ok(names
            .into_iter()
            .filter_map(|name| self.child(&name).ok().map(|d| d.info))
            .skip(offset)
            .take(21)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_paths_follow_existing_ancestors_and_block_aliased_children() -> Result<()> {
        let root = crate::test_support::instance_dir();
        let data = crate::test_support::instance_dir();
        std::os::unix::fs::symlink(root.path(), data.path().join("assets"))?;
        assert_eq!(
            protected_path(&data.path().join("assets/missing/file"))?,
            root.path().join("missing/file")
        );
        let key = data.path().join("key");
        std::fs::write(&key, b"test")?;
        assert!(protected_path(&key)?.is_file());
        let mail = root.path().join("mail");
        std::fs::create_dir(&mail)?;
        let meta = mail.metadata()?;
        let dir = OpenDir {
            handle: open_root(root.path())?,
            worker: Arc::default(),
            protected: Arc::new(vec![(meta.dev(), meta.ino())]),
            info: Directory {
                id: "root".into(),
                path: String::new(),
            },
        };
        assert!(matches!(dir.child("mail"), Err(Failure::Invalid)));
        assert!(dir.children("", 0)?.is_empty());
        Ok(())
    }
    #[test]
    fn only_directory_lookups_retry_network_errors() {
        use std::io::ErrorKind::*;
        for kind in [
            TimedOut,
            NotConnected,
            NetworkUnreachable,
            HostUnreachable,
            NetworkDown,
            ConnectionReset,
            ConnectionAborted,
            ConnectionRefused,
        ] {
            assert_eq!(lookup_error(kind), Failure::Offline);
            assert_eq!(Failure::from(std::io::Error::from(kind)), Failure::Storage);
        }
        assert_eq!(lookup_error(rustix::io::Errno::TIMEDOUT), Failure::Offline);
        assert_eq!(lookup_error(PermissionDenied), Failure::Permission);
        assert_eq!(lookup_error(Other), Failure::Storage);
        assert_eq!(lookup_error(NotFound), Failure::Missing);
    }
    #[test]
    fn many_ordinary_files_do_not_change_filtered_directory_pages() -> Result<()> {
        let root = crate::test_support::instance_dir();
        let dir = OpenDir {
            protected: Arc::default(),
            worker: Arc::default(),
            handle: open_root(root.path())?,
            info: Directory {
                id: "root".into(),
                path: String::new(),
            },
        };
        for i in 0..2048 {
            std::fs::write(root.path().join(format!("Work file {i}")), [])?;
        }
        for i in (0..45).rev() {
            dir.create(&format!("Work {i:02}"))?;
        }
        dir.create("other")?;
        std::os::unix::fs::symlink(root.path(), root.path().join("Work 00-alias"))?;
        for (offset, count) in [(0, 21), (20, 21), (40, 5)] {
            let children = dir.children("work", offset)?;
            assert_eq!(children.len(), count);
            assert_eq!(children[0].path, format!("Work {offset:02}"));
        }
        assert!(dir.children("absent", 0)?.is_empty());
        Ok(())
    }
    #[test]
    fn scoped_directory_and_probe() {
        let root = crate::test_support::instance_dir();
        let dir = OpenDir {
            protected: Arc::default(),
            worker: Arc::default(),
            handle: open_root(root.path()).unwrap(),
            info: Directory {
                id: "root".into(),
                path: String::new(),
            },
        };
        for bad in [
            ".",
            "../b",
            "..",
            "",
            ".hidden",
            "a/b",
            r"a\b",
            "a:",
            " x",
            "NUL.txt",
            "lpt²",
            "f?",
            "a|b",
            "a<b",
            "a>b",
            "a\"b",
            "a*b",
            "b\u{202e}i",
            "a\u{200b}",
            "b\u{ad}i",
        ] {
            assert!(dir.create(bad).is_err());
        }
        let entry = dir.create("发票").unwrap();
        std::os::unix::fs::symlink(root.path(), root.path().join("alias")).unwrap();
        assert!(dir.child("alias").is_err());
        assert!(open_root(&root.path().join("alias")).is_err());
        assert_eq!(dir.children("", 0).unwrap().len(), 1);
        assert_eq!(entry.id, dir.child("发票").unwrap().info.id);
        assert!(dir.child("发票").unwrap().probe().unwrap());
        assert_eq!(
            std::fs::read_dir(root.path().join("发票")).unwrap().count(),
            0
        );
    }
}
