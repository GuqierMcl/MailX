//! File operations are relative to opened directories. Never truncate an existing name.
mod probe;
use super::{
    Failure, Result,
    directory::{CREATE, OpenDir, file_component},
};
use rustix::{
    fs::{self, AtFlags, Mode, OFlags, RenameFlags},
    io::{Errno, retry_on_intr},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    os::unix::fs::MetadataExt,
};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Stamp {
    pub identity: String,
    pub size: u64,
    pub digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Pending {
    pub parent: String,
    pub temp: String,
    pub name: String,
    pub stamp: Stamp,
    pub kind: String,
}
/// A temporary name owned by one in-flight write. It is never a published file.
#[derive(Serialize, Deserialize)]
pub(super) struct Writing {
    writing: String,
    identity: String,
}
impl Pending {
    pub(super) fn writing(&self) -> Writing {
        Writing {
            writing: self.temp.clone(),
            identity: self.stamp.identity.clone(),
        }
    }
}
fn identity(file: &File) -> Result<String> {
    let m = file.metadata()?;
    if !m.is_file() {
        return Err(Failure::Changed);
    }
    Ok(format!("{}:{}", m.dev(), m.ino()))
}
fn open(dir: &OpenDir, name: &str) -> Result<File> {
    if !file_component(name) && !temporary(name) {
        return Err(Failure::Invalid);
    }
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    retry_on_intr(|| fs::openat(&dir.handle, name, flags, Mode::empty()))
        .map(File::from)
        .map_err(|e| match e {
            Errno::LOOP => Failure::Changed,
            _ => e.into(),
        })
}
pub(super) fn temporary(name: &str) -> bool {
    name.strip_prefix(".mailx-")
        .is_some_and(|s| Uuid::parse_str(s).is_ok())
}
pub(super) fn random() -> String {
    format!(".mailx-{}", Uuid::new_v4())
}
fn inspect(dir: &OpenDir, file: &mut File) -> Result<Stamp> {
    let identity = identity(file)?;
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        dir.worker.check_stop()?;
        let n = match file.read(&mut buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        size += n as u64;
    }
    file.rewind()?;
    Ok(Stamp {
        identity,
        size,
        digest: hex::encode(hash.finalize()),
    })
}
pub(super) fn rename(dir: &OpenDir, from: &str, to: &str) -> Result<()> {
    // For same-directory regular files with validated names, Linux also
    // reports EINVAL when the filesystem cannot honor RENAME_NOREPLACE.
    retry_on_intr(|| fs::renameat_with(&dir.handle, from, &dir.handle, to, RenameFlags::NOREPLACE))
        .map_err(|err| match err {
            Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP => Failure::Unsupported,
            e if e == Errno::NOTSUP => Failure::Unsupported,
            other => other.into(),
        })
}
fn fallback(e: Errno) -> bool {
    // Darwin distinguishes ENOTSUP and EOPNOTSUPP. Linux filesystems
    // without a link operation can return EPERM even for our own files.
    e == Errno::NOTSUP
        || (cfg!(target_os = "linux") && e == Errno::PERM)
        || matches!(
            e,
            Errno::XDEV | Errno::MLINK | Errno::OPNOTSUPP | Errno::NOSYS
        )
}
fn link_result(result: rustix::io::Result<()>) -> Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(e) if fallback(e) => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn link(target: &OpenDir, source: &OpenDir, name: &str, temp: &str) -> Result<bool> {
    link_result(retry_on_intr(|| {
        fs::linkat(&source.handle, name, &target.handle, temp, AtFlags::empty())
    }))
}
impl OpenDir {
    pub fn verify(&self, name: &str, expected: &Stamp) -> Result<File> {
        let mut file = open(self, name)?;
        if identity(&file)? != expected.identity
            || file.metadata()?.len() != expected.size
            || inspect(self, &mut file)? != *expected
        {
            return Err(Failure::Changed);
        }
        Ok(file)
    }
    // Move to a journaled random name before unlinking. A raced substitution
    // must pass a second identity and content check or be restored intact.
    pub fn remove(&self, name: &str, stamp: &Stamp, quarantine: &str, staged: bool) -> Result<()> {
        if !file_component(name) || !temporary(quarantine) {
            return Err(Failure::Invalid);
        }
        if !staged {
            match self.verify(name, stamp) {
                Ok(_) => rename(self, name, quarantine)?,
                Err(Failure::Missing) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        if let Err(e) = self.verify(quarantine, stamp) {
            if !staged {
                let _ = rename(self, quarantine, name);
            }
            return Err(e);
        }
        if let Err(e) = retry_on_intr(|| fs::unlinkat(&self.handle, quarantine, AtFlags::empty())) {
            if !staged {
                let _ = rename(self, quarantine, name);
            }
            return Err(e.into());
        }
        self.handle.sync_all()?;
        Ok(())
    }
    pub fn stage(&self) -> Result<Staged<'_>> {
        let temp = random();
        let file: File = retry_on_intr(|| {
            fs::openat(
                &self.handle,
                temp.as_str(),
                CREATE,
                Mode::from_raw_mode(0o660),
            )
        })?
        .into();
        let identity = identity(&file)?;
        Ok(Staged {
            dir: self,
            file,
            temp,
            identity,
            kind: "copy",
            expected: None,
            hash: Sha256::new(),
        })
    }
    pub fn discard_partial(&self, record: &Writing) -> Result<()> {
        if !temporary(&record.writing) {
            return Err(Failure::Invalid);
        }
        let file = match open(self, &record.writing) {
            Ok(file) => file,
            Err(Failure::Missing) => return Ok(self.handle.sync_all()?),
            Err(e) => return Err(e),
        };
        if identity(&file)? != record.identity {
            return Err(Failure::Changed);
        }
        retry_on_intr(|| fs::unlinkat(&self.handle, record.writing.as_str(), AtFlags::empty()))?;
        self.handle.sync_all()?;
        Ok(())
    }
    pub fn duplicate(
        &self,
        source: &OpenDir,
        name: &str,
        expected: &Stamp,
        independent: bool,
        register: impl FnOnce(&Writing) -> Result<()>,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<Staged<'_>> {
        let mut file = source.verify(name, expected)?;
        if !independent {
            let temp = random();
            if link(self, source, name, &temp)? {
                let link = Staged {
                    dir: self,
                    file,
                    temp,
                    identity: expected.identity.clone(),
                    kind: "link",
                    expected: Some(expected.clone()),
                    hash: Sha256::new(),
                };
                register(&link.writing())?;
                return Ok(link);
            }
        }
        let mut copy = self.stage()?;
        register(&copy.writing())?;
        if !independent {
            copy.kind = "fallback";
        }
        let mut buffer = vec![0; 64 * 1024];
        loop {
            check()?;
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            copy.write_all(&buffer[..n])?;
        }
        if hex::encode(copy.hash.clone().finalize()) != expected.digest {
            return Err(Failure::Changed);
        }
        Ok(copy)
    }
    // A journaled rename may already have succeeded when the process stopped.
    pub fn resume(
        &self,
        base: &str,
        pending: &Pending,
        try_reserve: impl FnMut(&Pending) -> Result<bool>,
    ) -> Result<Pending> {
        if !file_component(base) || !file_component(&pending.name) || !temporary(&pending.temp) {
            return Err(Failure::Invalid);
        }
        match self.verify(&pending.temp, &pending.stamp) {
            Ok(_) => self.publish_pending(base, pending.clone(), try_reserve),
            Err(Failure::Missing) => {
                self.handle.sync_all()?;
                self.verify(&pending.name, &pending.stamp)?;
                Ok(pending.clone())
            }
            Err(e) => Err(e),
        }
    }
    fn publish_pending(
        &self,
        base: &str,
        mut pending: Pending,
        mut try_reserve: impl FnMut(&Pending) -> Result<bool>,
    ) -> Result<Pending> {
        for n in 0..1000 {
            if n > 0 {
                pending.name = match base.rsplit_once('.') {
                    Some((stem, ext)) => format!("{stem} ({n}).{ext}"),
                    None => format!("{base} ({n})"),
                };
            }
            if !try_reserve(&pending)? {
                continue;
            }
            match rename(self, &pending.temp, &pending.name) {
                Err(Failure::Conflict) => continue,
                Err(error) => {
                    // A remote filesystem can lose the reply after committing the rename.
                    // Only retry from scratch when we can still verify the staged file.
                    self.verify(&pending.temp, &pending.stamp)
                        .map_err(|_| Failure::Unverified)?;
                    return Err(error);
                }
                Ok(()) => {
                    // A successful rename is irreversible here. Keep its journal if the
                    // directory flush or the final verification is inconclusive.
                    self.handle.sync_all().map_err(|_| Failure::Unverified)?;
                    self.verify(&pending.name, &pending.stamp)
                        .map_err(|_| Failure::Unverified)?;
                    return Ok(pending);
                }
            }
        }
        Err(Failure::Conflict)
    }
}

pub(super) struct Staged<'a> {
    dir: &'a OpenDir,
    file: File,
    temp: String,
    identity: String,
    kind: &'static str,
    hash: Sha256,
    expected: Option<Stamp>,
}
impl Write for Staged<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.file.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.temp.is_empty()
            && let Ok(file) = open(self.dir, &self.temp)
            && identity(&file).as_ref() == Ok(&self.identity)
        {
            let _ = retry_on_intr(|| {
                fs::unlinkat(&self.dir.handle, self.temp.as_str(), AtFlags::empty())
            });
        }
    }
}
impl Staged<'_> {
    pub fn writing(&self) -> Writing {
        Writing {
            writing: self.temp.clone(),
            identity: self.identity.clone(),
        }
    }
    pub fn digest(&self) -> String {
        hex::encode(self.hash.clone().finalize())
    }
    pub fn publish(
        mut self,
        base: &str,
        mut try_reserve: impl FnMut(&Pending) -> Result<bool>,
        restore_write: impl FnOnce(&Writing) -> Result<()>,
    ) -> Result<Pending> {
        if !file_component(base) {
            return Err(Failure::Invalid);
        }
        if self.kind != "link" {
            self.file.sync_all()?;
        }
        let stamp = match self.expected.take() {
            Some(stamp) => stamp,
            None => Stamp {
                identity: self.identity.clone(),
                size: self.file.metadata()?.len(),
                digest: self.digest(),
            },
        };
        self.dir.verify(&self.temp, &stamp)?;
        let pending = Pending {
            parent: self.dir.identity()?,
            stamp,
            temp: self.temp.clone(),
            name: base.into(),
            kind: self.kind.into(),
        };
        let mut reserved = false;
        let result = self.dir.publish_pending(base, pending, |candidate| {
            let accepted = try_reserve(candidate)?;
            reserved |= accepted;
            Ok(accepted)
        });
        // A conflicting name can be a user's hard link to the same source.
        // Retire the candidate in the journal before removing our temporary
        // name, otherwise a restart can mistake that link for our rename.
        if let Err(error) = result.as_ref()
            && (*error == Failure::Unverified
                || (reserved && restore_write(&self.writing()).is_err()))
        {
            // An inconclusive rename or journal write must retain both names.
            self.temp.clear();
            return Err(Failure::Unverified);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment_export::Directory;
    #[test]
    fn partial_recovery_checks_identity_before_removal() {
        let root = crate::test_support::instance_dir();
        let dir = OpenDir {
            protected: Default::default(),
            worker: Default::default(),
            handle: File::open(root.path()).unwrap(),
            info: Directory {
                id: "root".into(),
                path: String::new(),
            },
        };
        let mut stage = dir.stage().unwrap();
        let record = stage.writing();
        stage.write_all(b"partial").unwrap();
        let path = root.path().join(&record.writing);
        let other = root.path().join(random());
        std::fs::write(&other, b"unrelated").unwrap();
        dir.discard_partial(&record).unwrap();
        assert!(!path.exists());
        dir.discard_partial(&record).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert_eq!(dir.discard_partial(&record), Err(Failure::Changed));
        drop(stage);
        assert_eq!(std::fs::read(path).unwrap(), b"replacement");
        assert_eq!(std::fs::read(other).unwrap(), b"unrelated");
    }
    #[test]
    fn recovery_skips_a_preexisting_name() {
        let root = crate::test_support::instance_dir();
        let dir = OpenDir {
            protected: Default::default(),
            worker: Default::default(),
            handle: File::open(root.path()).unwrap(),
            info: Directory {
                id: "root".into(),
                path: String::new(),
            },
        };
        std::fs::write(root.path().join("a.txt"), b"prior").unwrap();
        let mut stage = dir.stage().unwrap();
        stage.write_all(b"fresh").unwrap();
        let pending = Pending {
            parent: dir.identity().unwrap(),
            name: "a.txt".into(),
            temp: stage.temp.clone(),
            stamp: inspect(&dir, &mut stage.file).unwrap(),
            kind: "copy".into(),
        };
        let saved = dir.resume("a.txt", &pending, |_| Ok(true)).unwrap();
        assert_eq!(saved.name, "a (1).txt");
        assert_eq!(std::fs::read(root.path().join("a.txt")).unwrap(), b"prior");
        assert_eq!(
            std::fs::read(root.path().join(saved.name)).unwrap(),
            b"fresh"
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
    }
    #[test]
    fn independent_copy_stops_before_the_next_chunk() -> Result<()> {
        let root = crate::test_support::instance_dir();
        let dir = OpenDir {
            protected: Default::default(),
            worker: Default::default(),
            handle: File::open(root.path())?,
            info: Directory {
                id: "root".into(),
                path: String::new(),
            },
        };
        let mut file = dir.stage()?;
        file.write_all(&[42; 131072])?;
        let a = file.publish("large", |_| Ok(true), |_| Ok(()))?;
        let mut chunks = 0;
        let result = dir.duplicate(
            &dir,
            &a.name,
            &a.stamp,
            true,
            |_| Ok(()),
            || {
                chunks += 1;
                if chunks == 2 {
                    return Err(Failure::Conflict);
                }
                Ok(())
            },
        );
        assert!(matches!(result, Err(Failure::Conflict)));
        assert_eq!(chunks, 2);
        assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }
    #[test]
    fn publish_link_copy_and_recover() {
        let root = crate::test_support::instance_dir();
        let dir = OpenDir {
            protected: Default::default(),
            worker: Default::default(),
            handle: File::open(root.path()).unwrap(),
            info: Directory {
                id: "root".into(),
                path: String::new(),
            },
        };
        dir.create("其他").unwrap();
        let other = dir.child("其他").unwrap();
        let mut file = dir.stage().unwrap();
        file.write_all(b"data").unwrap();
        let a = file.publish("发票.pdf", |_| Ok(true), |_| Ok(())).unwrap();
        dir.resume(&a.name, &a, |_| Ok(true)).unwrap();
        let b = dir
            .stage()
            .unwrap()
            .publish(&a.name, |_| Ok(true), |_| Ok(()))
            .unwrap();
        assert_eq!(b.name, "发票 (1).pdf");
        assert_eq!(b.stamp.size, 0);
        let linked = other
            .duplicate(&dir, &a.name, &a.stamp, false, |_| Ok(()), || Ok(()))
            .unwrap()
            .publish(&a.name, |_| Ok(true), |_| Ok(()))
            .unwrap();
        let copy = other
            .duplicate(&dir, &a.name, &a.stamp, true, |_| Ok(()), || Ok(()))
            .unwrap()
            .publish(&a.name, |_| Ok(true), |_| Ok(()))
            .unwrap();
        assert_eq!(linked.stamp, a.stamp);
        assert_ne!(copy.stamp.identity, a.stamp.identity);
        assert_eq!(copy.stamp.digest, a.stamp.digest);
        std::fs::remove_file(root.path().join(&a.name)).unwrap();
        other.verify(&linked.name, &linked.stamp).unwrap();
        std::fs::write(root.path().join("其他").join(&a.name), b"edit").unwrap();
        assert_eq!(
            other.verify(&a.name, &a.stamp).unwrap_err(),
            Failure::Changed
        );
        other.verify(&copy.name, &copy.stamp).unwrap();
        assert!(
            dir.stage()
                .unwrap()
                .publish("../bad", |_| Ok(true), |_| Ok(()))
                .is_err()
        );
        assert!(fallback(Errno::XDEV) && fallback(Errno::MLINK));
        assert!(!fallback(Errno::ACCESS) && !fallback(Errno::NOSPC));
    }
}
