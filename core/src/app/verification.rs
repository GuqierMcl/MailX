//! Bounded, read-only diagnostics for saved connections and unsaved new accounts.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use ts_rs::TS;

use super::MailxCore;
use crate::accounts::draft_connection;
use crate::accounts::types::ConnectionInput;
use crate::accounts::{sync_plan::PlanError, validate_uuid};
use crate::error::{AppError, ErrorCode};
use crate::ews::{EwsClient, EwsError};
use crate::imap::{self, ImapError};
use crate::net::{CertificateDetails, NetError, NetRoute};
use crate::smtp::{self, FailureReason, SmtpOutcome};

const BUDGET: Duration = Duration::from_secs(45);
// The main window has one add-account form. Its unsaved attempts share one
// slot, independently of diagnostics for existing saved accounts.
const DRAFT_SLOT: &str = "draft";

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyDraftConnection {
    pub verification_id: String,
    pub connection: ConnectionInput,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelDraftVerification {
    pub verification_id: String,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyAccountConnection {
    pub account_id: String,
    pub expected_revision: u32,
    /// Unique per attempt, so closing an old view cannot cancel a newer attempt.
    pub verification_id: String,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyIdentitySmtp {
    pub account_id: String,
    pub identity_id: String,
    pub verification_id: String,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelConnectionVerification {
    pub account_id: String,
    pub verification_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionVerificationStatus {
    Verified,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionVerificationStage {
    Configuration,
    Connection,
    Tls,
    Authentication,
    Mailbox,
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionVerificationCode {
    CredentialUntrusted,
    CredentialMissing,
    SecretStore,
    Network,
    Proxy,
    Tls,
    /// The system refused the server certificate; see `certificate`.
    Certificate,
    Timeout,
    Authentication,
    /// The server is limiting sign-ins for now; the credentials are not in question.
    ServerBusy,
    ProviderPolicy,
    AuthUnavailable,
    Protocol,
    Cancelled,
    Unsupported,
    Configuration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolVerification {
    pub status: ConnectionVerificationStatus,
    pub stage: ConnectionVerificationStage,
    pub code: Option<ConnectionVerificationCode>,
    /// The refused server certificate, with code `certificate`. The user may
    /// trust it by saving its `sha256` as the endpoint's `trustedCertificate`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub certificate: Option<CertificateDetails>,
}

impl ProtocolVerification {
    fn verified() -> Self {
        Self {
            status: ConnectionVerificationStatus::Verified,
            stage: ConnectionVerificationStage::Complete,
            code: None,
            certificate: None,
        }
    }
    fn failed(stage: ConnectionVerificationStage, code: ConnectionVerificationCode) -> Self {
        Self {
            status: ConnectionVerificationStatus::Failed,
            stage,
            code: Some(code),
            certificate: None,
        }
    }
    fn untrusted_certificate(details: CertificateDetails) -> Self {
        Self {
            certificate: Some(details),
            ..Self::failed(
                ConnectionVerificationStage::Tls,
                ConnectionVerificationCode::Certificate,
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountConnectionVerification {
    pub account_id: String,
    pub revision: u32,
    pub imap: ProtocolVerification,
    pub smtp: ProtocolVerification,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ews: Option<ProtocolVerification>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub graph: Option<ProtocolVerification>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DraftConnectionVerification {
    pub verification_id: String,
    pub imap: ProtocolVerification,
    pub smtp: ProtocolVerification,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ews: Option<ProtocolVerification>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub graph: Option<ProtocolVerification>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerificationControl {
    Active,
    Cancelled,
    Invalidated,
    TimedOut,
}

struct Flight {
    id: String,
    identity_id: Option<String>,
    cancel: watch::Sender<VerificationControl>,
}
#[derive(Default)]
struct RegistryState {
    flights: HashMap<String, Flight>,
    // IPC scheduling may deliver cancellation before verification registration.
    // Keep only a bounded, short-lived set of these cancellation tombstones.
    cancelled: VecDeque<(String, String, Instant)>,
}
#[derive(Default)]
pub(super) struct VerificationRegistry(Mutex<RegistryState>);

struct Registration {
    registry: Arc<VerificationRegistry>,
    account: String,
    id: String,
}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut state) = self.registry.0.lock()
            && state
                .flights
                .get(&self.account)
                .is_some_and(|flight| flight.id == self.id)
        {
            state.flights.remove(&self.account);
        }
    }
}
impl VerificationRegistry {
    fn start(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        identity_id: Option<&str>,
    ) -> Result<(Registration, watch::Receiver<VerificationControl>), AppError> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if state.flights.contains_key(account) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        state
            .cancelled
            .retain(|(_, _, at)| at.elapsed() < BUDGET * 2);
        let cancelled = state
            .cancelled
            .iter()
            .position(|(a, i, _)| a == account && i == id)
            .map(|index| {
                state.cancelled.remove(index);
            })
            .is_some();
        let (cancel, receiver) = watch::channel(if cancelled {
            VerificationControl::Cancelled
        } else {
            VerificationControl::Active
        });
        state.flights.insert(
            account.to_owned(),
            Flight {
                id: id.to_owned(),
                identity_id: identity_id.map(str::to_owned),
                cancel,
            },
        );
        Ok((
            Registration {
                registry: self.clone(),
                account: account.to_owned(),
                id: id.to_owned(),
            },
            receiver,
        ))
    }
    fn cancel(&self, account: &str, id: &str) -> Result<(), AppError> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if let Some(flight) = state.flights.get(account).filter(|flight| flight.id == id) {
            // A later view abort must not hide a configuration change.
            flight.cancel.send_if_modified(|control| {
                if *control == VerificationControl::Active {
                    *control = VerificationControl::Cancelled;
                    true
                } else {
                    false
                }
            });
        } else {
            state
                .cancelled
                .retain(|(_, _, at)| at.elapsed() < BUDGET * 2);
            if state.cancelled.len() >= 64 {
                state.cancelled.pop_front();
            }
            state
                .cancelled
                .push_back((account.to_owned(), id.to_owned(), Instant::now()));
        }
        Ok(())
    }
    pub(super) fn invalidate(&self, account: &str) {
        if let Ok(state) = self.0.lock()
            && let Some(flight) = state.flights.get(account)
        {
            flight.cancel.send_replace(VerificationControl::Invalidated);
        }
    }
    pub(super) fn invalidate_identity(&self, identity_id: &str) {
        if let Ok(state) = self.0.lock() {
            for flight in state.flights.values() {
                if flight.identity_id.as_deref() == Some(identity_id) {
                    flight.cancel.send_replace(VerificationControl::Invalidated);
                }
            }
        }
    }
}

enum SavedPlans {
    ImapSmtp(
        Result<crate::accounts::sync_plan::SyncPlan, PlanError>,
        Option<Result<crate::smtp::SmtpPlan, PlanError>>,
    ),
    Ews(Result<Option<crate::accounts::sync_plan::EwsPlan>, PlanError>),
    Graph(Result<Option<crate::accounts::sync_plan::GraphPlan>, PlanError>),
}

impl MailxCore {
    /// Tests only the supplied new-account configuration. It never acquires the
    /// account service, writes durable state, or resolves stored credentials.
    pub async fn verify_draft_connection(
        &self,
        request: VerifyDraftConnection,
    ) -> Result<DraftConnectionVerification, AppError> {
        let deadline = tokio::time::Instant::now() + BUDGET;
        validate_uuid(&request.verification_id, "verificationId")?;
        let (_registration, cancelled) =
            self.draft_verification
                .start(DRAFT_SLOT, &request.verification_id, None)?;
        let result = Box::pin(bounded(deadline, cancelled.clone(), async {
            let prepare_control = cancelled.clone();
            let default_route = if matches!(request.connection.route, crate::RouteInput::Inherit) {
                self.resolve_default_net_route(false)?
            } else {
                crate::net::NetRoute::default()
            };
            let plan = tokio::task::spawn_blocking(move || {
                check_active(&prepare_control, deadline)?;
                let plan = draft_connection::prepare(request.connection, default_route)?;
                check_active(&prepare_control, deadline)?;
                Ok::<_, AppError>(plan)
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
            match plan {
                draft_connection::DraftConnectionPlan::ImapSmtp { route, imap, smtp } => {
                    let (imap, smtp) = tokio::join!(
                        Box::pin(verify_imap(&route, &imap)),
                        Box::pin(verify_smtp(&route, &smtp)),
                    );
                    Ok::<_, AppError>((imap, smtp, None))
                }
                draft_connection::DraftConnectionPlan::Ews {
                    route,
                    endpoint,
                    user,
                    password,
                } => {
                    let outcome = Box::pin(verify_ews(&route, &endpoint, &user, &password)).await;
                    let unused = ProtocolVerification::failed(
                        ConnectionVerificationStage::Configuration,
                        ConnectionVerificationCode::Unsupported,
                    );
                    Ok((unused.clone(), unused, Some(outcome)))
                }
                draft_connection::DraftConnectionPlan::Pop3 { route, pop3, smtp } => {
                    // A receive-only account has no outgoing server to test.
                    let (receive, submit) =
                        tokio::join!(Box::pin(verify_pop3(&route, &pop3)), async {
                            match &smtp {
                                Some(smtp) => verify_smtp(&route, smtp).await,
                                None => ProtocolVerification::failed(
                                    ConnectionVerificationStage::Configuration,
                                    ConnectionVerificationCode::Unsupported,
                                ),
                            }
                        },);
                    Ok::<_, AppError>((receive, submit, None))
                }
            }
        }))
        .await;
        let (imap, smtp, ews) = match result {
            Ok(result) => result?,
            Err(reason) => {
                let (imap, smtp) = interrupted(reason);
                (imap, smtp, None)
            }
        };
        Ok(DraftConnectionVerification {
            verification_id: request.verification_id,
            imap,
            smtp,
            ews,
            graph: None,
        })
    }

    pub fn cancel_draft_verification(
        &self,
        request: CancelDraftVerification,
    ) -> Result<(), AppError> {
        validate_uuid(&request.verification_id, "verificationId")?;
        self.draft_verification
            .cancel(DRAFT_SLOT, &request.verification_id)
    }

    /// Checks a saved version without fetching mail, changing flags, or sending.
    pub async fn verify_account_connection(
        &self,
        request: VerifyAccountConnection,
    ) -> Result<AccountConnectionVerification, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        validate_uuid(&request.verification_id, "verificationId")?;
        let (_registration, cancelled) =
            self.verification
                .start(&request.account_id, &request.verification_id, None)?;
        let deadline = tokio::time::Instant::now() + BUDGET;
        let revision = request.expected_revision;
        // One budget covers store/credential preparation, both network probes,
        // and final version validation. Dropping this future closes its sockets;
        // blocking store work also checks the control signal after taking a lock.
        let result = Box::pin(bounded(deadline, cancelled.clone(), async {
            let service = self.service.clone();
            let account_id = request.account_id.clone();
            let prepare_control = cancelled.clone();
            let plans = tokio::task::spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                check_active(&prepare_control, deadline)?;
                if service.sync_identity(&account_id)?.revision != revision {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                // Secrets are resolved under the store lock, and sockets only
                // open after it is released. Do not resolve another secret after
                // an earlier blocking operation outlived cancellation/deadline.
                check_active(&prepare_control, deadline)?;
                let identity = service.sync_identity(&account_id)?;
                if identity.is_ews() {
                    return Ok::<_, AppError>(SavedPlans::Ews(service.ews_plan(&account_id)));
                }
                if identity.is_graph() {
                    return Ok::<_, AppError>(SavedPlans::Graph(service.graph_plan(&account_id)));
                }
                let imap = service.sync_plan(&account_id);
                check_active(&prepare_control, deadline)?;
                let supports_send = service
                    .storage()
                    .account_capabilities(&account_id)?
                    .supports_send;
                let smtp = if supports_send {
                    Some(service.smtp_plan(&account_id))
                } else {
                    None
                };
                check_active(&prepare_control, deadline)?;
                Ok(SavedPlans::ImapSmtp(imap, smtp))
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
            let (imap, smtp, ews, graph) = match plans {
                SavedPlans::ImapSmtp(imap, smtp) => {
                    let incoming = async {
                        match imap {
                            Err(error) => plan_failure(error),
                            Ok(plan) => Box::pin(verify_imap(&plan.route, &plan.login)).await,
                        }
                    };
                    let outgoing = async {
                        match smtp {
                            None => ProtocolVerification::failed(
                                ConnectionVerificationStage::Configuration,
                                ConnectionVerificationCode::Unsupported,
                            ),
                            Some(Err(error)) => plan_failure(error),
                            Some(Ok(plan)) => Box::pin(verify_smtp(&plan.route, &plan.login)).await,
                        }
                    };
                    let (imap, smtp) = tokio::join!(incoming, outgoing);
                    (imap, smtp, None, None)
                }
                SavedPlans::Ews(plan) => {
                    let outcome = match plan {
                        Err(error) => plan_failure(error),
                        Ok(Some(plan)) => {
                            Box::pin(verify_ews(
                                &plan.route,
                                &plan.endpoint,
                                &plan.user,
                                &plan.password,
                            ))
                            .await
                        }
                        Ok(None) => ProtocolVerification::failed(
                            ConnectionVerificationStage::Configuration,
                            ConnectionVerificationCode::Configuration,
                        ),
                    };
                    let unused = ProtocolVerification::failed(
                        ConnectionVerificationStage::Configuration,
                        ConnectionVerificationCode::Unsupported,
                    );
                    (unused.clone(), unused, Some(outcome), None)
                }
                SavedPlans::Graph(plan) => {
                    let outcome = match plan {
                        Err(error) => plan_failure(error),
                        Ok(Some(plan)) => Box::pin(verify_graph(&plan)).await,
                        Ok(None) => ProtocolVerification::failed(
                            ConnectionVerificationStage::Configuration,
                            ConnectionVerificationCode::Configuration,
                        ),
                    };
                    let unused = ProtocolVerification::failed(
                        ConnectionVerificationStage::Configuration,
                        ConnectionVerificationCode::Unsupported,
                    );
                    (unused.clone(), unused, None, Some(outcome))
                }
            };
            // A report only describes the saved version that was probed. This
            // metadata read never accesses the credential store.
            let service = self.service.clone();
            let account_id = request.account_id.clone();
            let final_control = cancelled.clone();
            tokio::task::spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                check_active(&final_control, deadline)?;
                if service.sync_identity(&account_id)?.revision != revision {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                Ok(())
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
            Ok::<_, AppError>((imap, smtp, ews, graph))
        }))
        .await;
        let (imap, smtp, ews, graph) = match result {
            Ok(result) => result?,
            Err(VerificationControl::Invalidated) => {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            Err(reason) => {
                let (imap, smtp) = interrupted(reason);
                (imap, smtp, None, None)
            }
        };
        let incoming_verified = match (&ews, &graph) {
            (Some(report), _) | (_, Some(report)) => {
                report.status == ConnectionVerificationStatus::Verified
            }
            (None, None) => imap.status == ConnectionVerificationStatus::Verified,
        };
        if incoming_verified {
            let sync = self.sync.clone();
            let account_id = request.account_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                sync.recover_after_verified(&account_id);
            })
            .await;
        }
        Ok(AccountConnectionVerification {
            account_id: request.account_id,
            revision,
            imap,
            smtp,
            ews,
            graph,
        })
    }

    pub fn cancel_account_connection_verification(
        &self,
        request: CancelConnectionVerification,
    ) -> Result<(), AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        validate_uuid(&request.verification_id, "verificationId")?;
        self.verification
            .cancel(&request.account_id, &request.verification_id)
    }

    /// Checks only the saved alias endpoint, sharing the account diagnostic's
    /// cancellation command, budget, certificate details and failure codes.
    pub async fn verify_identity_smtp(
        &self,
        request: VerifyIdentitySmtp,
    ) -> Result<ProtocolVerification, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        validate_uuid(&request.identity_id, "identityId")?;
        validate_uuid(&request.verification_id, "verificationId")?;
        let (_registration, control) = self.verification.start(
            &request.account_id,
            &request.verification_id,
            Some(&request.identity_id),
        )?;
        let deadline = tokio::time::Instant::now() + BUDGET;
        let result = Box::pin(bounded(deadline, control.clone(), async {
            let service = self.service.clone();
            let plan = tokio::task::spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                check_active(&control, deadline)?;
                service.validate_alias_smtp_target(&request.account_id, &request.identity_id)?;
                let plan = service.alias_smtp_plan(&request.account_id, &request.identity_id);
                check_active(&control, deadline)?;
                Ok::<_, AppError>(plan)
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
            match plan {
                Ok(Some(plan)) => Ok(Box::pin(verify_smtp(&plan.route, &plan.login)).await),
                Ok(None) => Err(AppError::new(ErrorCode::NotFound)),
                Err(error) => Ok(plan_failure(error)),
            }
        }))
        .await;
        match result {
            Ok(report) => report,
            Err(VerificationControl::Invalidated) => Err(AppError::new(ErrorCode::Conflict)),
            Err(reason) => Ok(interrupted(reason).1),
        }
    }
}

fn interrupted(reason: VerificationControl) -> (ProtocolVerification, ProtocolVerification) {
    let code = if reason == VerificationControl::TimedOut {
        ConnectionVerificationCode::Timeout
    } else {
        ConnectionVerificationCode::Cancelled
    };
    let failed = ProtocolVerification::failed(ConnectionVerificationStage::Connection, code);
    (failed.clone(), failed)
}

async fn verify_imap(route: &NetRoute, login: &imap::ImapLogin) -> ProtocolVerification {
    // The receive guard bounds unsolicited responses as well as command
    // timeouts. This opens no mailbox and never issues LIST or FETCH.
    let session = match imap::open_body_session(route, login).await {
        Ok(session) => session,
        Err(error) => return imap_failure(error),
    };
    verify_authenticated_imap(session).await
}

async fn verify_authenticated_imap(mut session: imap::Session) -> ProtocolVerification {
    let result = Box::pin(session.verify_noop()).await;
    let _ = Box::pin(session.logout()).await;
    match result {
        Ok(()) => ProtocolVerification::verified(),
        Err(error) => imap_failure(error),
    }
}

async fn verify_smtp(route: &NetRoute, login: &smtp::SmtpLogin) -> ProtocolVerification {
    match smtp::verify_connection(
        route,
        login,
        &smtp::Timeouts::default(),
        &smtp::TlsSource::Platform,
    )
    .await
    {
        Ok(()) => ProtocolVerification::verified(),
        Err(error) => smtp_failure(error),
    }
}

async fn verify_ews(
    route: &NetRoute,
    endpoint: &crate::ews::Endpoint,
    user: &str,
    password: &crate::secrets::SecretValue,
) -> ProtocolVerification {
    // Connecting authenticates with the read-only GetFolder probe and checks
    // its EWS response, so a second probe would only repeat the round trip.
    match EwsClient::connect(route, endpoint, user, password).await {
        Ok(_) => ProtocolVerification::verified(),
        Err(error) => ews_failure(error),
    }
}

async fn verify_graph(plan: &crate::accounts::sync_plan::GraphPlan) -> ProtocolVerification {
    use crate::graph::{GraphClient, GraphError};
    match GraphClient::from_plan(plan).verify_inbox().await {
        Ok(()) => ProtocolVerification::verified(),
        Err(GraphError::SignInRequired | GraphError::Authentication) => {
            ProtocolVerification::failed(
                ConnectionVerificationStage::Authentication,
                ConnectionVerificationCode::Authentication,
            )
        }
        Err(GraphError::Forbidden) => ProtocolVerification::failed(
            ConnectionVerificationStage::Mailbox,
            ConnectionVerificationCode::ProviderPolicy,
        ),
        Err(GraphError::Proxy) => ProtocolVerification::failed(
            ConnectionVerificationStage::Connection,
            ConnectionVerificationCode::Proxy,
        ),
        Err(GraphError::Timeout) => ProtocolVerification::failed(
            ConnectionVerificationStage::Connection,
            ConnectionVerificationCode::Timeout,
        ),
        Err(GraphError::Network | GraphError::RateLimited | GraphError::Server(_)) => {
            ProtocolVerification::failed(
                ConnectionVerificationStage::Connection,
                ConnectionVerificationCode::Network,
            )
        }
        Err(_) => ProtocolVerification::failed(
            ConnectionVerificationStage::Mailbox,
            ConnectionVerificationCode::Protocol,
        ),
    }
}
fn ews_failure(error: EwsError) -> ProtocolVerification {
    use ConnectionVerificationCode as C;
    use ConnectionVerificationStage as S;
    let (stage, code) = match error {
        EwsError::Net(NetError::Certificate(details)) => {
            return ProtocolVerification::untrusted_certificate(*details);
        }
        EwsError::Authentication => (S::Authentication, C::Authentication),
        EwsError::AuthUnsupported => (S::Authentication, C::AuthUnavailable),
        EwsError::Net(NetError::Proxy(_)) => (S::Connection, C::Proxy),
        EwsError::Net(NetError::Tls(_)) => (S::Tls, C::Tls),
        EwsError::Timeout | EwsError::Net(NetError::Timeout) => (S::Connection, C::Timeout),
        EwsError::Net(_) => (S::Connection, C::Network),
        _ => (S::Mailbox, C::Protocol),
    };
    ProtocolVerification::failed(stage, code)
}

async fn verify_pop3(route: &NetRoute, login: &crate::pop3::Pop3Login) -> ProtocolVerification {
    // Connecting runs the greeting, CAPA and login and returns; QUIT ends the
    // session without asking the server to change anything.
    match crate::pop3::connect(route, login).await {
        Ok((session, _)) => {
            // The session is over either way; a refused QUIT changes nothing
            // about whether the login worked.
            let _ = session.quit().await;
            ProtocolVerification::verified()
        }
        Err(error) => pop3_failure(error),
    }
}

fn pop3_failure(error: crate::pop3::Pop3Error) -> ProtocolVerification {
    use crate::pop3::Pop3Error;
    use ConnectionVerificationCode as C;
    use ConnectionVerificationStage as S;
    let (stage, code) = match error {
        Pop3Error::Net(NetError::Certificate(details)) => {
            return ProtocolVerification::untrusted_certificate(*details);
        }
        Pop3Error::Net(NetError::Proxy(_)) => (S::Connection, C::Proxy),
        Pop3Error::Net(NetError::Tls(_)) => (S::Tls, C::Tls),
        Pop3Error::Timeout | Pop3Error::Net(NetError::Timeout) => (S::Connection, C::Timeout),
        Pop3Error::Authentication => (S::Authentication, C::Authentication),
        Pop3Error::CredentialMissing => (S::Configuration, C::CredentialMissing),
        Pop3Error::Net(NetError::Connect(_)) | Pop3Error::Io => (S::Connection, C::Network),
        // A refused greeting or STLS is the server's answer, not a timeout;
        // verification never fetches a message, so it cannot see `TooLarge`.
        Pop3Error::Protocol | Pop3Error::Refused | Pop3Error::TooLarge => {
            (S::Connection, C::Protocol)
        }
    };
    ProtocolVerification::failed(stage, code)
}

fn check_active(
    control: &watch::Receiver<VerificationControl>,
    deadline: tokio::time::Instant,
) -> Result<(), AppError> {
    if *control.borrow() != VerificationControl::Active
        || tokio::time::Instant::now() >= deadline
        || control.has_changed().is_err()
    {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(())
}

async fn bounded<T>(
    deadline: tokio::time::Instant,
    mut control: watch::Receiver<VerificationControl>,
    operation: impl std::future::Future<Output = T>,
) -> Result<T, VerificationControl> {
    tokio::select! {
        biased;
        reason = async {
            loop {
                let current = *control.borrow_and_update();
                if current != VerificationControl::Active {
                    return current;
                }
                if control.changed().await.is_err() {
                    return VerificationControl::Cancelled;
                }
            }
        } => Err(reason),
        _ = tokio::time::sleep_until(deadline) => Err(VerificationControl::TimedOut),
        result = operation => {
            // Edits and cancellation may race a ready probe. Recheck control
            // before exposing a result for a superseded configuration.
            let final_control = *control.borrow();
            if final_control != VerificationControl::Active {
                Err(final_control)
            } else if tokio::time::Instant::now() >= deadline {
                Err(VerificationControl::TimedOut)
            } else {
                Ok(result)
            }
        },
    }
}

fn plan_failure(error: PlanError) -> ProtocolVerification {
    use ConnectionVerificationCode as C;
    let code = match error {
        PlanError::CredentialUntrusted => C::CredentialUntrusted,
        PlanError::CredentialMissing => C::CredentialMissing,
        PlanError::Account(error) => match error.code {
            ErrorCode::SecretStoreLocked | ErrorCode::SecretStoreUnavailable => C::SecretStore,
            _ => C::Configuration,
        },
    };
    ProtocolVerification::failed(ConnectionVerificationStage::Configuration, code)
}
fn imap_failure(error: ImapError) -> ProtocolVerification {
    use ConnectionVerificationCode as C;
    use ConnectionVerificationStage as S;
    let (stage, code) = match error {
        ImapError::Net(NetError::Certificate(details)) => {
            return ProtocolVerification::untrusted_certificate(*details);
        }
        ImapError::Net(NetError::Proxy(_)) => (S::Connection, C::Proxy),
        ImapError::Net(NetError::Tls(_)) => (S::Tls, C::Tls),
        ImapError::Net(NetError::Connect(_)) => (S::Connection, C::Network),
        ImapError::Timeout | ImapError::Net(NetError::Timeout) => (S::Connection, C::Timeout),
        ImapError::Authentication(_) | ImapError::SignInRequired | ImapError::OAuthRejected => {
            (S::Authentication, C::Authentication)
        }
        ImapError::ServerBusy => (S::Authentication, C::ServerBusy),
        ImapError::ProviderPolicy => (S::Authentication, C::ProviderPolicy),
        ImapError::Unsupported(_) => (S::Connection, C::Unsupported),
        _ => (S::Mailbox, C::Protocol),
    };
    ProtocolVerification::failed(stage, code)
}
fn smtp_failure(outcome: SmtpOutcome) -> ProtocolVerification {
    use ConnectionVerificationCode as C;
    use ConnectionVerificationStage as S;
    let (stage, code) = match outcome {
        SmtpOutcome::Transient(failure) | SmtpOutcome::Permanent(failure) => match failure.reason {
            FailureReason::Certificate => match failure.certificate {
                Some(details) => return ProtocolVerification::untrusted_certificate(*details),
                None => (S::Tls, C::Tls),
            },
            FailureReason::CredentialUntrusted => (S::Configuration, C::CredentialUntrusted),
            FailureReason::CredentialMissing => (S::Configuration, C::CredentialMissing),
            FailureReason::SecretStore => (S::Configuration, C::SecretStore),
            FailureReason::Proxy => (S::Connection, C::Proxy),
            FailureReason::TlsVerification | FailureReason::TlsUnavailable => (S::Tls, C::Tls),
            FailureReason::Timeout => (S::Connection, C::Timeout),
            FailureReason::Connect | FailureReason::Network => (S::Connection, C::Network),
            FailureReason::AuthRejected | FailureReason::SignInRequired => {
                (S::Authentication, C::Authentication)
            }
            FailureReason::AuthUnavailable => (S::Authentication, C::AuthUnavailable),
            FailureReason::ProviderPolicy => (S::Authentication, C::ProviderPolicy),
            _ => (S::Connection, C::Protocol),
        },
        _ => (S::Connection, C::Protocol),
    };
    ProtocolVerification::failed(stage, code)
}

#[cfg(test)]
mod draft_tests;
#[cfg(test)]
mod tests;
