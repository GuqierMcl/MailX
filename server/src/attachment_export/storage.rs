//! File operations are relative to opened directories. Never truncate an existing name.
mod probe;
use super::{
    Failure, Result,
    directory::{CREATE, OpenDir, file_component},
};
use rustix::{
    fs::{self, AtFlags, Mode, OFlags, RenameFlags},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Seek, Write},
    os::unix::fs::MetadataExt,
};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Stamp {
    pub identity: String,
    pub size: u64,
    pub digest: String,
}
/// A temporary name owned by one in-flight write. It is never a published file.
#[derive(Serialize, Deserialize)]
pub(super) struct Writing {
    writing: String,
    identity: String,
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
    fs::openat(&dir.handle, name, flags, Mode::empty())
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
fn inspect(file: &mut File) -> Result<Stamp> {
    let identity = identity(file)?;
    file.rewind()?;
    let mut hash = Sha256::new();
    let size = io::copy(file, &mut hash)?;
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
    fs::renameat_with(&dir.handle, from, &dir.handle, to, RenameFlags::NOREPLACE).map_err(|err| {
        match err {
            Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP => Failure::Unsupported,
            other => other.into(),
        }
    })
}
fn fallback(e: Errno) -> bool {
    matches!(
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
    link_result(fs::linkat(
        &source.handle,
        name,
        &target.handle,
        temp,
        AtFlags::empty(),
    ))
}
impl OpenDir {
    pub fn verify(&self, name: &str, expected: &Stamp) -> Result<File> {
        let mut file = open(self, name)?;
        if identity(&file)? != expected.identity
            || file.metadata()?.len() != expected.size
            || inspect(&mut file)? != *expected
        {
            return Err(Failure::Changed);
        }
        Ok(file)
    }
    pub fn stage(&self) -> Result<Staged<'_>> {
        let temp = random();
        let file: File = fs::openat(
            &self.handle,
            temp.as_str(),
            CREATE,
            Mode::from_raw_mode(0o660),
        )?
        .into();
        let identity = identity(&file)?;
        Ok(Staged {
            dir: self,
            file,
            temp,
            identity,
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
        fs::unlinkat(&self.handle, record.writing.as_str(), AtFlags::empty())?;
        self.handle.sync_all()?;
        Ok(())
    }
}

pub(super) struct Staged<'a> {
    dir: &'a OpenDir,
    file: File,
    temp: String,
    identity: String,
    hash: Sha256,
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
            let _ = fs::unlinkat(&self.dir.handle, self.temp.as_str(), AtFlags::empty());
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment_export::Directory;
    #[test]
    fn partial_recovery_checks_identity_before_removal() {
        let root = crate::test_support::instance_dir();
        let dir = OpenDir {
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
}
