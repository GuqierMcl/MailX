use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    Validation,
    NotFound,
    Conflict,
    IdempotencyConflict,
    /// The draft belongs to a live send queue item and cannot be changed.
    DraftLocked,
    /// The draft's sending address is no longer one of its account's
    /// addresses (the alias was removed or changed).
    SenderUnavailable,
    /// The caller is not allowed to perform this action.
    Forbidden,
    /// Sending already started; it can no longer be canceled.
    AlreadySending,
    /// Deleting for good needs the user's explicit confirmation first.
    ConfirmationRequired,
    /// Removing an account or switching its mailbox source would destroy
    /// authoritative local-only mail without explicit confirmation.
    AuthoritativeDestroyConfirmationRequired,
    /// The deletion already reached the server; it can no longer be undone.
    AlreadyDeleting,
    /// The move to another folder already reached the server; it can no
    /// longer be undone.
    AlreadyMoving,
    /// The message body is not downloaded yet; fetch it, then retry.
    BodyNotCached,
    /// A network or protocol failure prevented a complete message body fetch.
    BodyFetchFailed,
    /// The draft's attachments would exceed the total size allowed.
    AttachmentTooLarge,
    /// The draft already carries as many attachments as allowed.
    TooManyAttachments,
    UnsupportedImage,
    AttachmentOpenFailed,
    Unsupported,
    Network,
    Proxy,
    Tls,
    Certificate,
    Timeout,
    Authentication,
    SignInRequired,
    ProviderPolicy,
    CredentialUntrusted,
    CredentialMissing,
    Protocol,
    FolderUnavailable,
    /// A folder with the same name already exists under the same parent.
    FolderAlreadyExists,
    /// The mail server refused the requested folder operation.
    FolderRejected,
    #[serde(rename = "oauthNetwork")]
    OAuthNetwork,
    #[serde(rename = "oauthProxy")]
    OAuthProxy,
    #[serde(rename = "oauthTls")]
    OAuthTls,
    #[serde(rename = "oauthRateLimited")]
    OAuthRateLimited,
    #[serde(rename = "oauthServerUnavailable")]
    OAuthServerUnavailable,
    #[serde(rename = "oauthTimeout")]
    OAuthTimeout,
    #[serde(rename = "oauthAuthorizationDenied")]
    OAuthAuthorizationDenied,
    #[serde(rename = "oauthSessionExpired")]
    OAuthSessionExpired,
    #[serde(rename = "oauthInvalidResponse")]
    OAuthInvalidResponse,
    #[serde(rename = "oauthReauthorizationRequired")]
    OAuthReauthorizationRequired,
    /// The mail server would not open the mailbox with the new sign-in.
    #[serde(rename = "oauthMailboxRefused")]
    OAuthMailboxRefused,
    /// Browser sign-in succeeded, but connecting to the mail server failed.
    #[serde(rename = "oauthMailboxNetwork")]
    OAuthMailboxNetwork,
    /// Browser sign-in succeeded, but connecting to the mail server through the proxy failed.
    #[serde(rename = "oauthMailboxProxy")]
    OAuthMailboxProxy,
    /// Browser sign-in succeeded, but the TLS handshake with the mail server failed.
    #[serde(rename = "oauthMailboxTls")]
    OAuthMailboxTls,
    /// Browser sign-in succeeded, but connecting to the mail server timed out.
    #[serde(rename = "oauthMailboxTimeout")]
    OAuthMailboxTimeout,
    /// A personal account was used in the organization entry.
    #[serde(rename = "oauthUsePersonalEntry")]
    OAuthUsePersonalEntry,
    /// An organization account was used in the personal entry.
    #[serde(rename = "oauthUseOrganizationEntry")]
    OAuthUseOrganizationEntry,
    /// No translation service is chosen yet, or its key is missing.
    TranslationNotConfigured,
    /// The user has not agreed to send mail text to the chosen service.
    TranslationConsentRequired,
    TranslationKeyRejected,
    TranslationQuotaExceeded,
    TranslationRateLimited,
    TranslationNetwork,
    TranslationProxy,
    TranslationTimeout,
    TranslationUnavailable,
    TranslationInvalidResponse,
    TranslationLanguageUnsupported,
    TranslationTooLarge,
    TranslationCancelled,
    /// The AI connection does not exist.
    AiNotConfigured,
    /// 401 / 403: the key is wrong or lacks permission.
    AiKeyRejected,
    /// 402: out of credit.
    AiQuotaExceeded,
    /// 404 on a test call: no such model.
    AiModelNotFound,
    /// Input exceeded the model's context window.
    AiContextTooLong,
    /// The selected model rejected tool/function definitions.
    AiToolsUnsupported,
    AiRateLimited,
    /// Any other 3xx / 4xx.
    AiRequestRejected,
    /// 5xx.
    AiUnavailable,
    AiNetwork,
    AiProxy,
    AiTimeout,
    /// The answer cannot be read, or is over the size cap.
    AiInvalidResponse,
    /// The assistant is turned off in the settings.
    AssistantDisabled,
    /// Two assistant runs are already going, or the conversation is busy.
    AssistantBusy,
    /// The conversation is too long for the model; start a new one.
    AssistantContextFull,
    /// E2EE sync backend is not configured yet.
    SyncNotConfigured,
    /// E2EE sync vault is locked and needs its sync passphrase.
    SyncLocked,
    /// Sync passphrase failed to unwrap the vault key.
    SyncPassphraseInvalid,
    /// The recovery phrase is malformed, or belongs to a different vault.
    SyncRecoveryKeyInvalid,
    /// The recovery phrase is for another vault than the one this device holds.
    SyncRecoveryKeyVaultMismatch,
    /// Remote vault or backup uses a newer format version than this build supports.
    SyncVaultIncompatible,
    /// Remote vault or backup failed authenticated decryption or MAC verification.
    SyncCorruptData,
    /// Concurrent remote modification (HTTP 412).
    SyncRemoteConflict,
    /// Sync backend rejected authentication (401/403).
    SyncAuthFailed,
    /// Target sync repository, bucket, or snippet was not found (or token lacks access).
    SyncResourceNotFound,
    /// Target sync parent folder does not exist and server refused automatic creation (e.g. WebDAV MKCOL 409).
    SyncDirectoryMissing,
    /// Network failure reaching the sync backend.
    SyncNetwork,
    /// Proxy failure reaching the sync backend (never falls back to direct).
    SyncProxy,
    /// TLS failure reaching the sync backend.
    SyncTls,
    /// Sync backend presented an untrusted TLS certificate.
    SyncCertificate,
    /// Sync backend request timed out.
    SyncTimeout,
    /// Sync backend is temporarily unavailable or over quota.
    SyncUnavailable,
    /// S/MIME certificate, key, MIME, signature or CMS operation failed.
    SmimeFailed,
    /// The supplied certificate/key password could not unlock a private key.
    SmimeWrongPassword,
    /// A certificate or private key is missing or malformed.
    SmimeCertificateInvalid,
    /// A PKCS#7 file contains no importable public X.509 certificates.
    SmimeNoPublicCertificate,
    /// An outgoing encrypted message lacks a recipient certificate.
    SmimeRecipientCertificateMissing,
    /// No local private key can decrypt the S/MIME message.
    SmimePrivateKeyMissing,
    /// No usable OpenPGP key was found in the data.
    OpenPgpNoKeys,
    /// The key data is larger than the importer accepts.
    OpenPgpKeyTooLarge,
    /// A secret key is protected and no passphrase was given.
    OpenPgpPassphraseRequired,
    /// The passphrase does not unlock the secret key.
    OpenPgpWrongPassphrase,
    /// No stored secret key can decrypt the message.
    OpenPgpNoSecretKey,
    /// The encrypted message is damaged, unsupported or lacks integrity protection.
    OpenPgpDecryptFailed,
    /// The online key lookup could not reach any key directory.
    OpenPgpLookupFailed,
    /// Some recipient has no usable public key, so the message cannot be encrypted.
    OpenPgpRecipientKeyMissing,
    /// The sending address has no usable personal key to sign or encrypt with.
    OpenPgpSenderKeyMissing,
    StorageUnavailable,
    StorageCorrupt,
    StorageIncompatible,
    AlreadyOpen,
    SecretStoreLocked,
    SecretStoreUnavailable,
    SecretMissing,
    CoreNotReady,
    Internal,
}

/// Public errors use fixed text and field names, never lower-level error strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: ErrorCode,
    pub message: String,
    pub field: Option<String>,
    /// Affected item count for confirmation guards (such as authoritative mail count).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub affected_count: Option<u32>,
}

impl AppError {
    pub fn new(code: ErrorCode) -> Self {
        let message = match code {
            ErrorCode::Validation => "配置参数无效，请检查标记的字段。",
            ErrorCode::NotFound => "账号不存在。",
            ErrorCode::Conflict => "配置已被修改，请重新加载后重试。",
            ErrorCode::IdempotencyConflict => "请求标识已用于其他内容，请重新提交。",
            ErrorCode::DraftLocked => "这封邮件已在发送队列中，不能修改。",
            ErrorCode::SenderUnavailable => "这个发件地址已不可用，请重新选择发件人。",
            ErrorCode::Forbidden => "当前调用方无权执行此操作。",
            ErrorCode::AlreadySending => "已开始发送，无法撤销。",
            ErrorCode::ConfirmationRequired => "永久删除前需要确认。",
            ErrorCode::AuthoritativeDestroyConfirmationRequired => {
                "此操作将永久删除仅保存在本机的邮件副本，请先迁移到本机文件夹或明确确认。"
            }
            ErrorCode::AlreadyDeleting => "已开始删除，无法撤销。",
            ErrorCode::AlreadyMoving => "已开始移动，无法撤销。",
            ErrorCode::BodyNotCached => "邮件正文尚未下载，请先打开这封邮件。",
            ErrorCode::BodyFetchFailed => "无法下载完整邮件正文，请检查网络后重试。",
            ErrorCode::AttachmentTooLarge => "附件总大小超过上限。",
            ErrorCode::TooManyAttachments => "附件数量已达上限。",
            ErrorCode::UnsupportedImage => {
                "不支持该图片，仅支持 PNG（含 APNG）、JPEG、GIF、WebP、AVIF、BMP 和 ICO 图片。"
            }
            ErrorCode::AttachmentOpenFailed => "无法用系统默认程序打开这个附件。",
            ErrorCode::Unsupported => "当前版本尚不支持此认证方式。",
            ErrorCode::Network => "网络连接失败，请稍后重试。",
            ErrorCode::Proxy => "代理连接失败，请检查代理设置。",
            ErrorCode::Tls => "无法建立安全连接，请检查网络、代理或服务器加密配置。",
            ErrorCode::Certificate => {
                "邮件服务器的证书无法验证，请到账号设置里验证连接，查看证书后决定是否信任。"
            }
            ErrorCode::Timeout => "连接超时，请稍后重试。",
            ErrorCode::Authentication => "邮箱服务器拒绝了账号登录，请检查密码或授权码。",
            ErrorCode::SignInRequired => "邮箱登录已过期，请在账号设置中重新登录。",
            ErrorCode::ProviderPolicy => {
                "邮箱服务商的安全策略阻止了连接。请先查看官网安全提示，处理后手动重试。"
            }
            ErrorCode::CredentialUntrusted => "账号凭证需要重新确认，请在账号设置中处理。",
            ErrorCode::CredentialMissing => "没有找到账号凭证，请在账号设置中重新输入。",
            ErrorCode::Protocol => "邮箱服务器返回了无法识别的回复。",
            ErrorCode::FolderUnavailable => "邮箱服务器拒绝访问此文件夹。",
            ErrorCode::FolderAlreadyExists => "同一位置已有同名文件夹。",
            ErrorCode::FolderRejected => "邮箱服务器拒绝了这次文件夹操作。",
            ErrorCode::OAuthProxy => "无法通过你设置的代理连接邮箱服务商，请检查代理设置。",
            ErrorCode::OAuthTls => "无法与邮箱服务商建立安全连接，请检查网络后重试。",
            ErrorCode::OAuthRateLimited => "尝试次数过多，请稍等几分钟再试。",
            ErrorCode::OAuthServerUnavailable => "邮箱服务商暂时无法登录，请稍后重试。",
            ErrorCode::OAuthNetwork => "暂时连不上邮箱服务商，请检查网络后重试。",
            ErrorCode::OAuthTimeout => "邮箱服务商响应太慢，请稍后重试。",
            ErrorCode::OAuthAuthorizationDenied => {
                "登录时没有允许 MailX 访问邮箱。如需继续，请重新登录并选择允许。"
            }
            ErrorCode::OAuthSessionExpired => "这次登录已超时，请重新登录。",
            ErrorCode::OAuthInvalidResponse => "登录没有完成，请重新登录。",
            ErrorCode::OAuthReauthorizationRequired => "邮箱登录已过期，请重新登录。",
            ErrorCode::OAuthMailboxRefused => {
                "无法用这个微软账号打开该邮箱。请检查邮箱地址（非微软后缀注册的账号请填写其 @outlook.com / @hotmail.com / @live.com 别名）。Outlook.com 请确认已在网页版开启 IMAP，并在 account.live.com/activity 确认登录未被拦截；使用代理时请确认节点放行 993 端口；工作或学校邮箱可能需要管理员允许 IMAP。"
            }
            ErrorCode::OAuthMailboxNetwork => {
                "浏览器授权已完成，但无法连接邮件服务器。若使用代理或防火墙，请确认已放行邮件协议端口（如 993 / 465），或在高级设置中调整连接方式。"
            }
            ErrorCode::OAuthMailboxProxy => {
                "浏览器授权已完成，但无法通过所设代理连接邮件服务器。代理节点可能只放行了网页端口（443）而阻断了邮件端口（如 993 / 465），请更换节点或在高级设置中调整连接方式。"
            }
            ErrorCode::OAuthMailboxTls => {
                "浏览器授权已完成，但与邮件服务器建立安全连接失败（TLS 握手中断）。若使用代理，节点可能阻断了邮件端口（如 993 / 465）或分流异常，请更换节点或在高级设置中调整连接方式。"
            }
            ErrorCode::OAuthMailboxTimeout => {
                "浏览器授权已完成，但连接邮件服务器超时。若使用代理，节点可能未放行邮件端口（如 993 / 465），请更换节点或在高级设置中调整连接方式。"
            }
            ErrorCode::OAuthUsePersonalEntry => "这是个人微软账号，请改用“Outlook”入口添加。",
            ErrorCode::OAuthUseOrganizationEntry => {
                "这是工作或学校账号，请改用“Microsoft 365 / Exchange”入口添加。"
            }
            ErrorCode::TranslationNotConfigured => "还没有设置翻译服务，请先在设置中选择并填写。",
            ErrorCode::TranslationConsentRequired => {
                "使用翻译前，需要先同意把邮件文字发送给所选的翻译服务。"
            }
            ErrorCode::TranslationKeyRejected => "翻译服务没有接受这个密钥，请检查后重新填写。",
            ErrorCode::TranslationQuotaExceeded => {
                "翻译服务的可用额度已用完，请到服务商处查看或更换密钥。"
            }
            ErrorCode::TranslationRateLimited => "翻译请求太频繁，请稍等一会儿再试。",
            ErrorCode::TranslationNetwork => "暂时连不上翻译服务，请检查网络后重试。",
            ErrorCode::TranslationProxy => "无法通过你设置的代理连接翻译服务，请检查代理设置。",
            ErrorCode::TranslationTimeout => "翻译服务响应太慢，请稍后重试。",
            ErrorCode::TranslationUnavailable => "翻译服务暂时不可用，请稍后重试。",
            ErrorCode::TranslationInvalidResponse => "翻译服务返回的内容无法使用，请稍后重试。",
            ErrorCode::TranslationLanguageUnsupported => "所选的翻译服务不支持这种目标语言。",
            ErrorCode::TranslationTooLarge => "这封邮件太大，无法翻译。",
            ErrorCode::TranslationCancelled => "翻译已取消。",
            ErrorCode::AiNotConfigured => "这个 AI 服务已不存在，请重新选择。",
            ErrorCode::AiKeyRejected => "服务商没有接受这个密钥，请检查后重新填写。",
            ErrorCode::AiQuotaExceeded => "服务商的余额或额度不足。",
            ErrorCode::AiModelNotFound => "服务商找不到这个模型，请换一个。",
            ErrorCode::AiContextTooLong => "内容超出当前模型的上下文上限。",
            ErrorCode::AiToolsUnsupported => "当前模型不支持工具调用，请在设置中更换模型。",
            ErrorCode::AiRateLimited => "请求太频繁，请稍等一会儿再试。",
            ErrorCode::AiRequestRejected => "服务商拒绝了这个请求，请检查接口地址和模型。",
            ErrorCode::AiUnavailable => "服务商暂时不可用，请稍后重试。",
            ErrorCode::AiNetwork => "连不上服务商，请检查网络和接口地址。",
            ErrorCode::AiProxy => "无法通过你设置的代理连接服务商，请检查代理设置。",
            ErrorCode::AiTimeout => "服务商响应太慢，请稍后重试。",
            ErrorCode::AiInvalidResponse => "服务商返回的内容无法使用，请检查接口地址和协议。",
            ErrorCode::AssistantDisabled => "助手已关闭，可以在设置里重新打开。",
            ErrorCode::AssistantBusy => "助手正忙，请等当前任务结束后再试。",
            ErrorCode::AssistantContextFull => "这段对话已超出模型上下文上限，请新开一个对话。",
            ErrorCode::SyncNotConfigured => "还没有配置同步后端，请先在同步与备份设置中填写。",
            ErrorCode::SyncLocked => "同步保险库尚未解锁，请输入同步口令。",
            ErrorCode::SyncPassphraseInvalid => "同步口令不正确，无法解密远端或备份数据。",
            ErrorCode::SyncRecoveryKeyInvalid => {
                "恢复密钥不正确，请核对这 24 个词；它只能用于生成时对应的那个同步库。"
            }
            ErrorCode::SyncRecoveryKeyVaultMismatch => {
                "这段恢复密钥属于另一个同步库。本机已绑定其他同步库或已有本地数据，请先断开同步，再用同步密码加入该库后重设密码。"
            }
            ErrorCode::SyncVaultIncompatible => {
                "远端同步或备份格式版本高于当前 MailX，请升级后再试。"
            }
            ErrorCode::SyncCorruptData => {
                "同步或备份数据校验失败，内容可能已损坏或被篡改，本地数据已保留。"
            }
            ErrorCode::SyncRemoteConflict => "远端同步文件同时被其他设备修改，请稍后重试。",
            ErrorCode::SyncAuthFailed => "同步后端拒绝了认证，请检查账号、密钥或访问令牌。",
            ErrorCode::SyncResourceNotFound => {
                "未找到远端同步资源，请检查仓库名、存储桶、代码片段 ID 或令牌访问权限。"
            }
            ErrorCode::SyncDirectoryMissing => {
                "远端父目录不存在且服务端不允许自动创建，请先在网盘网页或客户端中手动创建该文件夹。"
            }
            ErrorCode::SyncNetwork => "暂时连不上同步后端，请检查网络和地址。",
            ErrorCode::SyncProxy => "无法通过同步路由设置的代理连接后端，请检查代理设置。",
            ErrorCode::SyncTls => "无法与同步后端建立安全连接，请检查证书或加密设置。",
            ErrorCode::SyncCertificate => {
                "同步后端的证书不受系统信任，请测试连接并核对指纹后再决定是否信任。"
            }
            ErrorCode::SyncTimeout => "同步后端响应超时，请稍后重试。",
            ErrorCode::SyncUnavailable => "同步后端暂时不可用或配额不足，请稍后重试。",
            ErrorCode::SmimeFailed => "请检查 S/MIME 证书、密钥或邮件格式。",
            ErrorCode::SmimeWrongPassword => "证书密码错误，无法解锁私钥。",
            ErrorCode::SmimeCertificateInvalid => "证书或私钥格式无效，或者二者不匹配。",
            ErrorCode::SmimeNoPublicCertificate => {
                "此文件不包含可导入的公开证书。加密的 P7M 邮件没有附带公钥，请导入发件人签名邮件的 P7S 附件或证书文件。"
            }
            ErrorCode::SmimeRecipientCertificateMissing => "缺少接收者证书，邮件未发送。",
            ErrorCode::SmimePrivateKeyMissing => "没有能解密这封 S/MIME 邮件的私钥。",
            ErrorCode::OpenPgpNoKeys => "没有找到可用的 OpenPGP 密钥。",
            ErrorCode::OpenPgpKeyTooLarge => "密钥文件太大，无法导入。",
            ErrorCode::OpenPgpPassphraseRequired => "这个私钥受密码保护，请输入密码。",
            ErrorCode::OpenPgpWrongPassphrase => "密码不正确，无法解锁私钥。",
            ErrorCode::OpenPgpNoSecretKey => "没有能解密这封邮件的私钥。",
            ErrorCode::OpenPgpDecryptFailed => {
                "无法解密这封邮件，它可能已损坏或使用了不支持的格式。"
            }
            ErrorCode::OpenPgpLookupFailed => "暂时无法在线查找公钥，请检查网络或代理设置。",
            ErrorCode::OpenPgpRecipientKeyMissing => "有收件人没有可用的公钥，无法加密发送。",
            ErrorCode::OpenPgpSenderKeyMissing => "发件地址没有可用的个人密钥，无法签名或加密。",
            ErrorCode::StorageUnavailable => "无法读写本地数据，请检查可用空间与访问权限。",
            ErrorCode::StorageCorrupt => {
                "本地数据库或索引文件已损坏。服务器上的邮件与本地正文缓存均完好，可尝试自动修复本地数据或重新选择数据目录。"
            }
            ErrorCode::StorageIncompatible => {
                "本地数据版本高于或与当前程序不兼容，原有数据已保留。若刚完成更新，请确认打开的是最新版 MailX（而非指向旧安装目录的快捷方式）。"
            }
            ErrorCode::AlreadyOpen => "此数据目录已由另一个 MailX 实例打开。",
            ErrorCode::SecretStoreLocked => "系统凭据库已锁定，请解锁后重试。",
            ErrorCode::SecretStoreUnavailable => "系统凭据库暂不可用，请稍后重试。",
            ErrorCode::SecretMissing => "所需凭证不存在，请重新输入。",
            ErrorCode::CoreNotReady => "本地核心尚未就绪，请稍候重试。",
            ErrorCode::Internal => "操作未完成，请重试。",
        };
        Self {
            code,
            message: message.to_owned(),
            field: None,
            affected_count: None,
        }
    }
    pub fn validation(field: &str) -> Self {
        Self {
            field: Some(field.to_owned()),
            ..Self::new(ErrorCode::Validation)
        }
    }
    pub fn authoritative_destroy_confirmation_required(count: u32) -> Self {
        Self {
            affected_count: Some(count),
            ..Self::new(ErrorCode::AuthoritativeDestroyConfirmationRequired)
        }
    }
}
impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for AppError {}
impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
                Self::new(ErrorCode::StorageCorrupt)
            }
            _ => Self::new(ErrorCode::StorageUnavailable),
        }
    }
}
impl From<crate::secrets::SecretStoreError> for AppError {
    fn from(value: crate::secrets::SecretStoreError) -> Self {
        Self::new(match value {
            crate::secrets::SecretStoreError::Locked => ErrorCode::SecretStoreLocked,
            _ => ErrorCode::SecretStoreUnavailable,
        })
    }
}

/// Transport envelope; the host creates the request ID, never the client principal.
#[derive(Debug, Serialize, TS)]
#[serde(untagged)]
pub enum ApiResult<T> {
    Success(ApiSuccess<T>),
    Failure(ApiFailure),
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApiSuccess<T> {
    #[ts(type = "true")]
    ok: bool,
    data: T,
    request_id: String,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApiFailure {
    #[ts(type = "false")]
    ok: bool,
    error: AppError,
    request_id: String,
}

impl<T> ApiResult<T> {
    pub fn from_result(result: Result<T, AppError>, request_id: String) -> Self {
        match result {
            Ok(data) => Self::Success(ApiSuccess {
                ok: true,
                data,
                request_id,
            }),
            Err(error) => Self::Failure(ApiFailure {
                ok: false,
                error,
                request_id,
            }),
        }
    }
}
