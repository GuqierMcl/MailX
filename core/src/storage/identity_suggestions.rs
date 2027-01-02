use rusqlite::params;

use super::Storage;
use crate::{
    AppError, IdentitySuggestion,
    identities::{sender_identity, valid_sender_address},
};

const PER_ACCOUNT: usize = 5;

impl Storage {
    pub(crate) fn identity_suggestions(&self) -> Result<Vec<IdentitySuggestion>, AppError> {
        let mut candidates = self.db.prepare_cached(
            "SELECT lower(m.from_address), COUNT(*), MAX(COALESCE(m.sent_at, m.received_at))
             FROM accounts a
             JOIN folders f ON f.account_id = a.id AND f.mailbox_source_id = a.mailbox_source_id
             CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = f.id
             WHERE a.id = ?1 AND f.role = 'sent' AND f.selectable = 1
               AND m.account_id = a.id AND m.mailbox_source_id = a.mailbox_source_id
               AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM identity_suggestion_dismissals d
                               WHERE d.account_id = m.account_id AND d.address = lower(m.from_address))
             GROUP BY lower(m.from_address) ORDER BY 2 DESC, 3 DESC, 1",
        )?;
        let identities = self.sender_identities(None)?;
        let mut suggestions = Vec::new();
        for account in identities.chunk_by(|a, b| a.account_id == b.account_id) {
            let id = &account[0].account_id;
            let mut rows = candidates.query([id])?;
            let mut added = 0;
            while let Some(row) = rows.next()? {
                let address: String = row.get(0)?;
                if !valid_sender_address(&address) || sender_identity(account, &address).is_some() {
                    continue;
                }
                suggestions.push(IdentitySuggestion {
                    account_id: id.clone(),
                    address,
                    count: row.get(1)?,
                    last_sent_at: row.get(2)?,
                });
                added += 1;
                if added == PER_ACCOUNT {
                    break;
                }
            }
        }
        Ok(suggestions)
    }

    pub(crate) fn dismiss_identity_suggestion(
        &self,
        account_id: &str,
        address: &str,
        now: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "INSERT INTO identity_suggestion_dismissals (account_id, address, created_at)
             VALUES (?1, ?2, ?3) ON CONFLICT(account_id, address) DO NOTHING",
            params![account_id, address, now],
        )?;
        Ok(())
    }
}
