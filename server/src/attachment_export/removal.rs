//! Journalled deletion and explicit, re-authorized recovery of a single location.
use super::{locations::Location, *};
use crate::auth::LocalProof;
use rusqlite::params;
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Recovery {
    Staged,
    Original,
    Missing,
    Blocked,
}

impl Service {
    pub(super) fn recovery(&self, l: &Location) -> Result<Recovery> {
        let name = l.removing.as_deref().ok_or(Failure::Conflict)?;
        if !storage::temporary(name) || !directory::file_component(&l.name) {
            return Err(Failure::Invalid);
        }
        let dir = self.recorded_directory(l)?;
        match dir.verify(name, &l.stamp) {
            Ok(_) => return Ok(Recovery::Staged),
            Err(Failure::Missing) => (),
            Err(e) => return Err(e),
        }
        // The record keeps this name reserved until removal or restore commits.
        match dir.verify(&l.name, &l.stamp) {
            Ok(_) => Ok(Recovery::Original),
            Err(Failure::Missing) => Ok(Recovery::Missing),
            Err(e) => Err(e),
        }
    }
    fn restore_location(&self, id: i64) -> Result<()> {
        let l = self.db(|db| Location::load(db, id))?;
        let held = l.removing.as_deref().ok_or(Failure::Conflict)?;
        let dir = self.recorded_directory(&l)?;
        match self.recovery(&l)? {
            Recovery::Staged => storage::rename(&dir, held, &l.name)?,
            Recovery::Original => (),
            Recovery::Missing => return Err(Failure::Missing),
            Recovery::Blocked => return Err(Failure::Changed),
        }
        dir.handle.sync_all()?;
        self.check(&l)?;
        self.db(|db| {
            db.execute(
                "UPDATE attachment_export_locations SET removing=NULL WHERE id=? AND removing=?",
                params![id, held],
            )?;
            Ok(())
        })
    }
    fn remove_location(&self, l: &Location) -> Result<()> {
        let dir = self.recorded_directory(l)?;
        let interrupted = l.removing.as_ref().map(|_| self.recovery(l)).transpose()?;
        let quarantine: String = self.db(|db| {
            let sql = "UPDATE attachment_export_locations SET removing=coalesce(removing,?)
                WHERE id=? AND removed IS NULL RETURNING removing";
            Ok(db.query_row(sql, params![storage::random(), l.id], |r| r.get(0))?)
        })?;
        // Never fall back to the original path if the quarantined entry disappears.
        if interrupted == Some(Recovery::Missing) {
            dir.handle.sync_all()?;
        } else if let Err(error) = dir.remove(
            &l.name,
            &l.stamp,
            &quarantine,
            interrupted == Some(Recovery::Staged),
        ) {
            // Leave a marker only if a staged removal might need recovery.
            if l.removing.is_none()
                && matches!(dir.verify(&quarantine, &l.stamp), Err(Failure::Missing))
                && !matches!(dir.verify(&l.name, &l.stamp), Err(Failure::Missing))
            {
                self.db(|db| {
                    db.execute(
                        "UPDATE attachment_export_locations SET removing=NULL WHERE id=?",
                        [l.id],
                    )?;
                    Ok(())
                })?;
            }
            return Err(error);
        }
        self.db(|db| {
            db.execute("UPDATE attachment_export_locations SET removed=unixepoch(),removing=NULL WHERE id=?",[l.id])?;
            Ok(())
        })
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Remove {
    ids: Vec<i64>,
    proof: LocalProof,
    last: Option<Vec<i64>>,
    #[serde(default)]
    interrupted: Vec<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    ids: Vec<i64>,
}

// Check alternatives across all pages and filters. A missing or changed file
// does not count as a surviving copy of the original payload.
#[derive(Serialize)]
struct Preview {
    last: Vec<i64>,
    interrupted: Vec<i64>,
}
fn preview_locations(service: &Service, selected: &[i64]) -> Result<Preview> {
    if selected.is_empty() || selected.len() > 20 {
        return Err(Failure::Invalid);
    }
    let mut interrupted = vec![];
    let paths = service.db(|db| {
        selected
            .iter()
            .map(|id| {
                let location = Location::load(db, *id)?;
                if location.removing.is_some() {
                    interrupted.push(*id);
                }
                Ok((location.input.folder, location.name))
            })
            .collect::<Result<HashSet<_>>>()
    })?;
    let mut last = vec![];
    for &id in selected {
        service.worker.check_stop()?;
        let candidates = service.db(|db| {
            let current = Location::load(db, id)?;
            Location::candidates(db, &current.input, &current.stamp.digest)
        })?;
        if !candidates.iter().any(|other| {
            !paths.contains(&(other.input.folder.clone(), other.name.clone()))
                && service.check(other).is_ok()
        }) {
            last.push(id);
        }
    }
    Ok(Preview { last, interrupted })
}

pub(super) async fn preview(
    Extension(access): Extension<Access>,
    Json(selection): Json<Selection>,
) -> Result<Response> {
    access
        .on_mount(move |service, _| preview_locations(service, &selection.ids))
        .await
}

pub(super) async fn delete(
    Extension(access): Extension<Access>,
    Json(req): Json<Remove>,
) -> Result<Response> {
    if req.last.is_none() || req.ids.len() > 20 {
        return Err(Failure::Invalid);
    }
    remove(access, req, None).await
}
pub(super) async fn remove(
    access: Access,
    req: Remove,
    migration_job: Option<String>,
) -> Result<Response> {
    if req.ids.is_empty()
        || req.ids.len() > 1000
        || req.ids.iter().collect::<HashSet<_>>().len() != req.ids.len()
    {
        return Err(Failure::Invalid);
    }
    let (guard, permit, destinations, ids) = access
        .mount(move |service, _| {
            let guard = lock(service)?;
            // Keep the entire submitted scope eligible until the last unlink. The
            // worker guard alone does not serialize changes by other browsers.
            let permit = migration_job
                .as_ref()
                .map(|_| {
                    service
                        .worker
                        .cleanup
                        .clone()
                        .try_write_owned()
                        .map_err(|_| Failure::Busy)
                })
                .transpose()?;
            let mut destinations = HashMap::new();
            if let Some(job) = migration_job {
                for candidate in service.db(|db| migration::cleanup_candidates(db, &job))? {
                    destinations.insert(candidate.id, candidate.target);
                }
                if req.ids.iter().any(|id| !destinations.contains_key(id)) {
                    return Err(Failure::Conflict);
                }
            }
            // Another device may have removed a surviving copy after the preview.
            // Check the entire selection under the worker lock before the first unlink.
            if let Some(confirmed) = req.last {
                let current = preview_locations(service, &req.ids)?;
                if current.last.iter().any(|id| !confirmed.contains(id))
                    || current.interrupted != req.interrupted
                {
                    return Err(Failure::Review);
                }
            }
            Ok((guard, permit, destinations, req.ids))
        })
        .await?;
    authorized(access, guard, req.proof, move |service| {
        let _permit = permit;
        let results = ids
            .into_iter()
            .map(|id| {
                let outcome = service.worker.check_stop().and_then(|_| {
                    let l = service.db(|db| Location::load(db, id))?;
                    if let Some(target) = destinations.get(&id) {
                        service.check(&service.db(|db| Location::load(db, *target))?)?;
                    }
                    service.worker.check_stop()?;
                    service.remove_location(&l)
                });
                json!({"id":id,"error":outcome.err()})
            })
            .collect::<Vec<_>>();
        Ok(results)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Restore {
    proof: LocalProof,
}

pub(super) async fn restore(
    Extension(access): Extension<Access>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    Json(req): Json<Restore>,
) -> Result<Response> {
    let guard = lock(&access.state.exports)?;
    authorized(access, guard, req.proof, move |service| {
        let outcome = service.restore_location(id);
        Ok(vec![json!({"id":id,"error":outcome.err()})])
    })
    .await
}

fn lock(service: &Service) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    service
        .worker
        .exclusive
        .clone()
        .try_lock_owned()
        .map_err(|_| Failure::Busy)
}

async fn authorized(
    access: Access,
    guard: tokio::sync::OwnedMutexGuard<()>,
    proof: LocalProof,
    run: impl FnOnce(&Service) -> Result<Vec<serde_json::Value>> + Send + 'static,
) -> Result<Response> {
    access.state.exports.worker.check_stop()?;
    let state = access.state;
    if let Err(error) = state
        .run_auth(move |auth| {
            auth.with_local_proof(&access.session, &proof, &access.client_ip, |_, _| Ok(()))
        })
        .await
    {
        return Ok(auth_err_response(error));
    }
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let service = &state.exports;
        service.worker.check_stop()?;
        let results = run(service)?;
        if let Some(runtime) = state.ready_runtime() {
            runtime.emit_sse("attachment-export", json!({"files":true}));
        }
        Ok(api_ok(results))
    })
    .await
    .map_err(|_| Failure::Storage)?
}
