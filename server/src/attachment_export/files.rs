use super::{locations::Location, *};
pub(super) fn accounts(state: &AppState) -> serde_json::Value {
    let items = state
                .ready_runtime()
                .and_then(|runtime| runtime.core.accounts_list().ok())
                .unwrap_or_default()
                .into_iter()
                .map(|a| json!({
                    "id": a.id,
                    "name": a.email_address,
                    "local": matches!(a.authentication, mailx_core::AccountAuthenticationSummary::Local),
                }))
                .collect::<Vec<_>>();

    serde_json::Value::Array(items)
}
impl Service {
    pub(super) fn recorded_directory(&self, l: &Location) -> Result<directory::OpenDir> {
        if l.removing.is_none() {
            self.db(|db| l.require_settled(db))?;
        }
        let dir = self.directory(&l.input.folder)?;
        if dir.identity()? != l.parent {
            return Err(Failure::Changed);
        }
        Ok(dir)
    }
}
