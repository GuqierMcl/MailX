#[cfg(test)]
mod tests;

use super::{sync_plan::PlanError, *};
use crate::{
    MailxCore,
    mailhub::{self, Client},
    net::NetRoute,
    storage::{bodies::BodyIdentity, messages::SyncTarget},
};

struct Setup {
    origin: String,
    token: SecretValue,
    route: NetRoute,
    #[cfg(test)]
    test_tls: Option<Arc<rustls::ClientConfig>>,
}

impl Setup {
    async fn verify(&self) -> Result<MailHubConnectionConfig, AppError> {
        let client = Client::new(&self.origin, self.token.expose_secret(), &self.route)
            .map_err(connection_error)?;
        #[cfg(test)]
        let client = client.with_test_tls(self.test_tls.clone());
        self.verify_client(client).await
    }

    async fn verify_client(&self, client: Client<'_>) -> Result<MailHubConnectionConfig, AppError> {
        let identity = client.connection().await.map_err(connection_error)?;
        Ok(MailHubConnectionConfig {
            origin: self.origin.clone(),
            instance_id: identity.instance_id,
            mail_epoch: identity.mail_epoch,
            name: identity.name,
        })
    }
}

fn connection_error(error: mailhub::Error) -> AppError {
    use mailhub::Error::*;
    AppError::new(match error {
        InvalidOrigin => return AppError::validation("origin"),
        InvalidToken => return AppError::validation("token"),
        Proxy => ErrorCode::MailHubProxy,
        Unauthorized => ErrorCode::Forbidden,
        Network | Timeout | Unavailable(_) => ErrorCode::MailHubUnavailable,
        _ => ErrorCode::MailHubInvalidResponse,
    })
}

fn route_error(error: PlanError) -> AppError {
    match error {
        PlanError::Account(error) => error,
        PlanError::CredentialMissing => AppError::new(ErrorCode::SecretMissing),
        PlanError::CredentialUntrusted => AppError::validation("route.authentication"),
    }
}

pub(crate) struct MailHubPlan {
    pub revision: u32,
    pub mailbox_source_id: String,
    pub connection: MailHubConnectionConfig,
    token: SecretValue,
    route: NetRoute,
    #[cfg(test)]
    test_tls: Option<Arc<rustls::ClientConfig>>,
}

impl MailHubPlan {
    pub(crate) fn check_identity(&self, identity: &mailhub::Identity) -> Result<(), AppError> {
        if identity.instance_id != self.connection.instance_id
            || identity.mail_epoch != self.connection.mail_epoch
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        Ok(())
    }

    pub(crate) fn client(&self) -> Result<Client<'_>, mailhub::Error> {
        let client = Client::new(
            &self.connection.origin,
            self.token.expose_secret(),
            &self.route,
        )?;
        #[cfg(test)]
        let client = client.with_test_tls(self.test_tls.clone());
        Ok(client)
    }
}

impl MailxCore {
    /// Performs the same routed identity check as create, without persisting anything.
    pub async fn verify_mailhub_connection(
        &self,
        request: VerifyMailHubConnection,
    ) -> Result<MailHubConnectionConfig, AppError> {
        let (setup, _, _) = self.accounts()?.prepare_mailhub(request, &new_id())?;
        setup.verify().await
    }

    pub async fn create_mailhub_account(
        &self,
        request: CreateMailHubAccountRequest,
    ) -> Result<Account, AppError> {
        let CreateMailHubAccountRequest {
            request_id,
            connection,
            mut profile,
        } = request;
        validate_uuid(&request_id, "requestId")?;
        validate_profile(&mut profile)?;
        let id = new_id();
        let (setup, route, writes) = self.accounts()?.prepare_mailhub(connection, &id)?;
        let identity = setup.verify().await?;
        let account = self.accounts()?.create_verified_mailhub(
            id,
            request_id,
            profile,
            identity,
            setup.token,
            route,
            writes,
        )?;
        self.sync.restart(&account.id);
        Ok(account)
    }

    pub async fn rotate_mailhub_credential(
        &self,
        request: RotateMailHubCredentialRequest,
    ) -> Result<Account, AppError> {
        let RotateMailHubCredentialRequest {
            account_id,
            expected_revision,
            token,
        } = request;
        let setup =
            self.accounts()?
                .prepare_mailhub_rotation(&account_id, expected_revision, token)?;
        let identity = setup.verify().await?;
        let (account, body_restart) = {
            let mut service = self.accounts()?;
            let account = service.rotate_verified_mailhub(
                &account_id,
                expected_revision,
                identity,
                setup.token,
            )?;
            let body_restart = self.bodies.restart(&account.id, &mut service);
            (account, body_restart)
        };
        self.sync.restart(&account.id);
        body_restart?;
        Ok(account)
    }
}

type SecretWrites = Vec<(String, SecretValue)>;
type BuiltRoute = (RouteConfig, Option<ProxySecret>);

impl AccountService {
    fn prepare_mailhub(
        &self,
        request: VerifyMailHubConnection,
        id: &str,
    ) -> Result<(Setup, BuiltRoute, SecretWrites), AppError> {
        let VerifyMailHubConnection {
            origin,
            token,
            mut route,
        } = request;
        let origin = mailhub::origin(&origin)
            .map_err(connection_error)?
            .origin()
            .ascii_serialization();
        validate_secret(&token, "token")?;
        validate_route(&mut route)?;
        let mut writes = Vec::new();
        let built = self.build_route(id, route, None, &mut writes)?;
        let route = self
            .resolve_route(&built.0, built.1.as_ref(), |key| {
                Ok(writes
                    .iter()
                    .find(|(candidate, _)| candidate == key)
                    .map(|(_, value)| value.clone()))
            })
            .map_err(route_error)?;
        let mut setup = Setup {
            origin,
            token,
            route,
            #[cfg(test)]
            test_tls: self.mailhub_test_tls.clone(),
        };
        setup.route.image_proxy_dns = false;
        Ok((setup, built, writes))
    }

    #[allow(clippy::too_many_arguments)]
    fn create_verified_mailhub(
        &mut self,
        id: String,
        request_id: String,
        profile: AccountProfileInput,
        identity: MailHubConnectionConfig,
        token: SecretValue,
        (route, proxy_secret): BuiltRoute,
        mut writes: SecretWrites,
    ) -> Result<Account, AppError> {
        self.recover()?;
        if self.storage.create_request_was_removed(&request_id)? {
            return Err(AppError::new(ErrorCode::IdempotencyConflict));
        }
        let canonical = encode(&(
            "mailHub",
            &identity.origin,
            &identity.instance_id,
            &identity.mail_epoch,
            &route,
            &profile.display_name,
            &profile.color,
            &profile.sender_name,
            profile.use_provider_icon,
            profile.sync_window,
        ))?;
        if let Some((existing, saved)) = self.storage.create_request(&request_id)? {
            let snapshot = self.storage.load(&existing)?;
            let mut matches = saved == canonical && snapshot.account.revision == 1;
            if matches {
                let old = snapshot
                    .profile(&snapshot.account.authentication.receive().id)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                matches = self
                    .secrets
                    .get(&old.secret_ref)?
                    .is_some_and(|stored| stored.expose_secret() == token.expose_secret());
                if let (Some((_, submitted)), Some(old_proxy)) =
                    (writes.first(), &snapshot.proxy_secret)
                {
                    matches &= self
                        .secrets
                        .get(&old_proxy.secret_ref)?
                        .is_some_and(|stored| stored.expose_secret() == submitted.expose_secret());
                }
            }
            if !matches {
                return Err(AppError::new(ErrorCode::IdempotencyConflict));
            }
            return self.get(&existing);
        }
        if self.storage.duplicate_mailhub(&identity)? {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let timestamp = now();
        let auth = AuthRecord {
            id: new_id(),
            generation: 1,
            secret_ref: secret_key(&id),
            trusted_endpoints: vec![TrustEndpoint::mailhub(&identity.origin)],
            oauth: None,
        };
        writes.push((auth.secret_ref.clone(), token));
        let account = Account {
            id,
            revision: 1,
            display_name: profile.display_name,
            color: profile.color,
            sender_name: profile.sender_name,
            use_provider_icon: profile.use_provider_icon,
            sync_window: profile.sync_window,
            email_address: String::new(),
            provider_id: None,
            mailbox_source_id: new_id(),
            authentication: mailhub_summary(&auth, &identity.origin),
            connection: MailConnection::MailHub {
                backend: MailHubBackend::MailHub,
                mail_hub: identity,
            },
            default_route_revision: matches!(route, RouteConfig::Inherit).then_some(1),
            route,
            route_revision: 1,
            connection_status: ConnectionStatus::Unverified,
            created_at: timestamp.clone(),
            updated_at: timestamp,
        };
        let journal = Journal {
            id: new_id(),
            expected_revision: None,
            new_refs: writes.iter().map(|(key, _)| key.clone()).collect(),
            retired_refs: vec![],
            snapshot: Snapshot {
                account,
                profiles: vec![auth],
                proxy_secret,
            },
            create_request: Some((request_id, canonical)),
            applied: false,
        };
        self.commit(journal, writes)
    }

    fn prepare_mailhub_rotation(
        &self,
        id: &str,
        revision: u32,
        token: SecretValue,
    ) -> Result<Setup, AppError> {
        validate_uuid(id, "accountId")?;
        validate_secret(&token, "token")?;
        let snapshot = self.storage.load(id)?;
        let origin = rotation_target(&snapshot, revision)?.origin.clone();
        let route = self.mailhub_route(&snapshot)?;
        Ok(Setup {
            origin,
            token,
            route,
            #[cfg(test)]
            test_tls: self.mailhub_test_tls.clone(),
        })
    }

    fn rotate_verified_mailhub(
        &mut self,
        id: &str,
        revision: u32,
        identity: MailHubConnectionConfig,
        token: SecretValue,
    ) -> Result<Account, AppError> {
        self.recover()?;
        let mut snapshot = self.storage.load(id)?;
        let old = rotation_target(&snapshot, revision)?;
        if old.origin != identity.origin
            || old.instance_id != identity.instance_id
            || old.mail_epoch != identity.mail_epoch
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let auth_id = snapshot.account.authentication.receive().id;
        let auth = snapshot
            .profiles
            .iter_mut()
            .find(|p| p.id == auth_id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let new_ref = secret_key(id);
        let retired = std::mem::replace(&mut auth.secret_ref, new_ref.clone());
        auth.generation = next_version(auth.generation)?;
        snapshot.account.authentication = mailhub_summary(auth, &identity.origin);
        snapshot.account.connection = MailConnection::MailHub {
            backend: MailHubBackend::MailHub,
            mail_hub: identity,
        };
        snapshot.account.revision = next_version(revision)?;
        snapshot.account.updated_at = now();
        let journal = Journal {
            id: new_id(),
            expected_revision: Some(revision),
            new_refs: vec![new_ref.clone()],
            retired_refs: vec![retired],
            snapshot,
            create_request: None,
            applied: false,
        };
        self.commit(journal, vec![(new_ref, token)])
    }

    fn mailhub_route(&self, snapshot: &Snapshot) -> Result<NetRoute, AppError> {
        let mut route = self
            .resolve_route(
                &snapshot.account.route,
                snapshot.proxy_secret.as_ref(),
                |key| self.secrets.get(key).map_err(Into::into),
            )
            .map_err(route_error)?;
        route.image_proxy_dns = false;
        Ok(route)
    }

    // Background/body owners take this under the service lock, then release it
    // before I/O. Recheck revision/source before applying results.
    pub(crate) fn mailhub_directory(&self, id: &str) -> Result<crate::MailHubDirectory, AppError> {
        validate_uuid(id, "accountId")?;
        let account = self.storage.load(id)?.account;
        if account.connection.mail_hub().is_none() {
            return Err(AppError::validation("accountId"));
        }
        self.storage
            .mailhub_directory(id, &account.mailbox_source_id)
    }

    pub(crate) fn mailhub_plan(&self, id: &str) -> Result<MailHubPlan, AppError> {
        validate_uuid(id, "accountId")?;
        let snapshot = self.storage.load(id)?;
        let account = &snapshot.account;
        let connection = account
            .connection
            .mail_hub()
            .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?
            .clone();
        let credential = account.authentication.receive();
        if credential.trust != CredentialTrust::Trusted {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        let profile = snapshot
            .profile(&credential.id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        Ok(MailHubPlan {
            revision: account.revision,
            mailbox_source_id: account.mailbox_source_id.clone(),
            connection,
            token: self
                .secrets
                .get(&profile.secret_ref)?
                .ok_or_else(|| AppError::new(ErrorCode::SecretMissing))?,
            route: self.mailhub_route(&snapshot)?,
            #[cfg(test)]
            test_tls: self.mailhub_test_tls.clone(),
        })
    }

    pub(crate) fn mailhub_body_plan(
        &self,
        body: &BodyIdentity,
    ) -> Result<Option<(MailHubPlan, String)>, AppError> {
        if !self.storage.is_mailhub(&body.account_id)? {
            return Ok(None);
        }
        let plan = self.mailhub_plan(&body.account_id)?;
        if plan.revision != body.account_revision
            || plan.mailbox_source_id != body.mailbox_source_id
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let target = SyncTarget {
            account_id: body.account_id.clone(),
            mailbox_source_id: body.mailbox_source_id.clone(),
            folder_id: body.folder_id.clone(),
            uid_validity: body.uid_validity,
        };
        let id = self
            .storage
            .mailhub_remote_id(&target, body.uid)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        Ok(Some((plan, id)))
    }

    pub(crate) fn mailhub_inbox(
        &mut self,
        account_id: &str,
        source: &str,
    ) -> Result<SyncTarget, AppError> {
        if let Some(inbox) = self.storage.mailhub_inbox(account_id, source)? {
            return Ok(inbox);
        }
        self.store_folders(
            account_id,
            source,
            &[crate::sync::folders::FolderRecord {
                remote_name: "INBOX".into(),
                parent_remote_name: None,
                name: "Inbox".into(),
                delimiter: None,
                role: crate::FolderRole::Inbox,
                selectable: true,
                attributes: vec![],
                status: Some(crate::imap::FolderStatus {
                    messages: 0,
                    unseen: 0,
                    uid_next: None,
                    uid_validity: Some(1),
                }),
            }],
        )?;
        self.storage
            .mailhub_inbox(account_id, source)?
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
    }

    pub(crate) fn mailhub_cursors(
        &self,
        target: &SyncTarget,
        identity: &mailhub::Identity,
    ) -> Result<Option<crate::storage::mailhub::Cursors>, AppError> {
        self.storage.mailhub_cursors(target, identity)
    }

    pub(crate) fn apply_mailhub_page(
        &mut self,
        target: &SyncTarget,
        revision: u32,
        identity: &mailhub::Identity,
        mode: mailhub::Mode<'_>,
        page: mailhub::Page,
    ) -> Result<Vec<u32>, AppError> {
        self.storage
            .apply_mailhub_page(target, revision, identity, mode, page)
    }

    pub(crate) fn replace_mailhub_directory(
        &mut self,
        account_id: &str,
        directory: Vec<mailhub::Address>,
    ) -> Result<(), AppError> {
        self.storage
            .replace_mailhub_directory(account_id, directory)
    }
}

fn rotation_target(
    snapshot: &Snapshot,
    revision: u32,
) -> Result<&MailHubConnectionConfig, AppError> {
    let config = snapshot
        .account
        .connection
        .mail_hub()
        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
    if snapshot.account.revision != revision {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(config)
}

fn mailhub_summary(auth: &AuthRecord, origin: &str) -> AccountAuthenticationSummary {
    AccountAuthenticationSummary::MailHub(MailHubAuthenticationSummary {
        credential: (&auth.summary(&TrustEndpoint::mailhub(origin))).into(),
    })
}
