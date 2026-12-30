//! Exercise the same open, sync, no-replace rename, reopen and link operations as an export.
use super::*;

impl OpenDir {
    pub fn probe(&self) -> Result<bool> {
        let mut file = self.stage()?;
        file.write_all(b"MailX")?;
        file.file.sync_all()?;
        let stamp = Stamp {
            identity: file.identity.clone(),
            size: 5,
            digest: file.digest(),
        };
        self.verify(&file.temp, &stamp)?;
        let name = random();
        rename(self, &file.temp, &name)?;
        let published = Writing {
            writing: name.clone(),
            identity: file.identity.clone(),
        };
        let check = (|| {
            self.handle.sync_all()?;
            self.verify(&name, &stamp)?;
            if !link(self, self, &name, &file.temp)? {
                return Ok(false);
            }
            let verified = self.verify(&file.temp, &stamp);
            self.discard_partial(&file.writing())?;
            verified?;
            Ok(true)
        })();
        self.discard_partial(&published)?;
        check
    }
}
#[test]
fn probe_and_publication_classify_the_same_link_errors() {
    assert_eq!(link_result(Ok(())), Ok(true));
    for e in [Errno::XDEV, Errno::NOSYS, Errno::MLINK, Errno::OPNOTSUPP] {
        assert_eq!(link_result(Err(e)), Ok(false));
    }
    assert_eq!(link_result(Err(Errno::NOTSUP)), Ok(false));
    #[cfg(target_os = "linux")]
    assert_eq!(link_result(Err(Errno::PERM)), Ok(false));
    assert_eq!(link_result(Err(Errno::ACCESS)), Err(Failure::Permission));
    assert_eq!(link_result(Err(Errno::NOSPC)), Err(Failure::Full));
    assert_eq!(link_result(Err(Errno::IO)), Err(Failure::Storage));
}
