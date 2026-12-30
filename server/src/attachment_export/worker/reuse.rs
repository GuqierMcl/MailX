//! Pick a verified location without linking an independent copy into another folder.
use super::*;

pub(super) enum Choice {
    Existing(Location),
    From(Location, OpenDir),
    Fresh,
}
impl Item {
    pub(super) fn source(&self, service: &Service) -> Result<Option<(Location, OpenDir)>> {
        let input = &self.input;
        if let Some(old) = input.source {
            let location = service.db(|db| Location::load(db, old))?;
            if location.removing.is_some() {
                return Err(Failure::Changed);
            }
            let dir = service.recorded_directory(&location)?;
            dir.verify(&location.name, &location.stamp)?;
            Ok(Some((location, dir)))
        } else {
            // Subsequent destinations of this request use the first verified payload.
            // Avoid a second IMAP fetch or allocating another full temporary copy.
            let prior = service.db(|db| {
                let sql = format!(
                    "{}{} JOIN attachment_export_items i ON i.location=l.id
                    WHERE i.job=? AND i.attachment=? AND i.status='done'
                      AND l.removed IS NULL AND l.removing IS NULL ORDER BY i.id DESC",
                    locations::SELECT,
                    locations::JOINS
                );
                let mut stmt = db.prepare(&sql)?;
                let rows = stmt.query_map(params![self.job, input.attachment], Location::row)?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            Ok(prior.into_iter().find_map(|l| {
                if l.input.independent && !input.independent {
                    return None;
                }
                let dir = service.recorded_directory(&l).ok()?;
                dir.verify(&l.name, &l.stamp).ok()?;
                Some((l, dir))
            }))
        }
    }
    pub(super) fn choose(
        &self,
        service: &Service,
        target: &OpenDir,
        source: Option<(Location, OpenDir)>,
        digest: &str,
    ) -> Result<Choice> {
        let input = &self.input;
        let device = format!("{}:", target.handle.metadata()?.dev());
        let local = |l: &Location| l.stamp.identity.starts_with(&device);
        let mut candidates = service.db(|db| Location::candidates(db, input, digest))?;
        // Only a hint for ordering. Any candidate must still match its registered
        // directory, file identity and digest. Keep newest first within each tier.
        candidates.sort_by_key(|l| (l.input.folder != input.folder, !local(l)));
        let mut reusable = source;
        for candidate in candidates {
            service.worker.check_stop()?;
            if candidate.input.folder == input.folder {
                if target.identity()? == candidate.parent
                    && service.db(|db| candidate.require_settled(db)).is_ok()
                    && let Ok(file) = target.verify(&candidate.name, &candidate.stamp)
                    && (!input.independent
                        || (candidate.input.independent && file.metadata()?.nlink() == 1))
                {
                    return Ok(Choice::Existing(candidate));
                }
                continue;
            }
            if input.independent || candidate.input.independent {
                continue;
            }
            if let Some((prior, _)) = &reusable
                && (local(prior) || !local(&candidate))
            {
                continue;
            }
            if let Ok(dir) = service.recorded_directory(&candidate)
                && dir.verify(&candidate.name, &candidate.stamp).is_ok()
            {
                reusable = Some((candidate, dir));
            }
        }
        Ok(match reusable {
            Some((l, dir)) => Choice::From(l, dir),
            None => Choice::Fresh,
        })
    }
}
