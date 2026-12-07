import type {
  Account,
  AccountConnectionVerification,
  AccountRemoval,
  AccountSyncState,
  ApiResult,
  AppError,
  ArchiveOutcome,
  CancelConnectionVerification,
  CancelDraftVerification,
  ConversationPage,
  CreateAccountRequest,
  DraftConnectionVerification,
  EmailDeletion,
  EmailDetail,
  EmailListQuery,
  EmailMove,
  EmailPage,
  ErrorCode,
  FlagBatchOutcome,
  Folder,
  MarkReadScope,
  MarkScopeReadOutcome,
  RemoveAccountRequest,
  SettingsPatch,
  SettingsSnapshot,
  UpdateConnectionRequest,
  UpdateProfileRequest,
  VerificationCodeCopyOutcome,
  VerificationCodeStatus,
  VerifyAccountConnection,
  VerifyDraftConnection,
} from "@mailx/generated/accounts";

import {
  beginBackgroundDrain,
  copyToClipboard,
  initCore,
  invokeRaw,
  openExternalUrl,
  previewFile,
  shareFile,
  shutdownCore,
  subscribeCoreEvents,
} from "../../modules/mailx-core-bridge";

export interface MobileHostStatus {
  coreVersion: string;
  dataDir: string;
  sqlitePath: string;
  sqliteExists: boolean;
  sqliteSizeBytes: number;
  accountCount: number;
  locale: string;
}

export interface PreparedMobileBody {
  token: string;
  emailId: string;
  bodyUrl: string;
  linkCount: number;
  loadRemoteImages: boolean;
}

export interface ExportedAttachment {
  path: string;
  fileName: string;
  mimeType: string;
  sizeBytes: number;
}

export interface MobileVerificationCodeCopy {
  code: string;
  outcome: VerificationCodeCopyOutcome;
}

export type FlagChangeStatus = "unchanged" | "queued" | "localOnly";

export type CoreEventPayload =
  | { type: "sync"; state: AccountSyncState }
  | { type: "previews"; items: { emailId: string; preview: string }[] }
  | {
      type: "mailStateChanged";
      accountIds: string[];
      emailIds: string[];
      kind: string;
      changedCount: number;
      undoToken?: string | null;
    }
  | { type: "accountRemoved"; accountId: string; draftIds: string[] }
  | { type: "newMail"; accountId: string; messages: { emailId: string }[] }
  | { type: string; [key: string]: unknown };

export type BridgeEventEnvelope = {
  kind: "core";
  event: CoreEventPayload;
};

export class MailxApiError extends Error {
  readonly code: ErrorCode;
  readonly field: string | null;
  readonly requestId: string;

  constructor(error: AppError, requestId: string) {
    super(error.message || error.code);
    this.name = "MailxApiError";
    this.code = error.code;
    this.field = error.field;
    this.requestId = requestId;
  }
}

export function unwrapApiResult<T>(rawJson: string): T {
  let parsed: ApiResult<T>;
  try {
    parsed = JSON.parse(rawJson) as ApiResult<T>;
  } catch {
    throw new MailxApiError(
      { code: "internal", message: "Invalid JSON from native core", field: null },
      "parse-error",
    );
  }
  if (parsed.ok) {
    return parsed.data;
  }
  throw new MailxApiError(parsed.error, parsed.requestId);
}

async function call<T>(command: string, payload?: unknown): Promise<T> {
  const payloadJson = payload === undefined ? "{}" : JSON.stringify(payload);
  const raw = await invokeRaw(command, payloadJson);
  return unwrapApiResult<T>(raw);
}

export function generateUuidV4(): string {
  const bytes = new Uint8Array(16);
  for (let i = 0; i < 16; i += 1) {
    bytes[i] = Math.floor(Math.random() * 256);
  }
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export const mobileClient = {
  async init(dataDir?: string): Promise<MobileHostStatus> {
    const raw = await initCore(dataDir ?? null);
    return unwrapApiResult<MobileHostStatus>(raw);
  },

  async shutdown(): Promise<boolean> {
    const raw = await shutdownCore();
    return unwrapApiResult<boolean>(raw);
  },

  hostStatus: () => call<MobileHostStatus>("host_status"),

  setActivity: (activity: "foreground" | "background") =>
    call<{ ok: true }>("app_set_activity", { activity }),

  // Accounts & connection verification
  accountsList: () => call<Account[]>("accounts_list"),

  accountsGet: (accountId: string) =>
    call<Account>("accounts_get", { accountId }),

  accountsCreate: (request: CreateAccountRequest) =>
    call<Account>("accounts_create", request),

  accountsUpdateProfile: (request: UpdateProfileRequest) =>
    call<Account>("accounts_update_profile", request),

  accountsUpdateConnection: (request: UpdateConnectionRequest) =>
    call<Account>("accounts_update_connection", request),

  accountsRemove: (request: RemoveAccountRequest) =>
    call<AccountRemoval>("accounts_remove", request),

  accountsVerifyDraft: (request: VerifyDraftConnection) =>
    call<DraftConnectionVerification>("accounts_verify_draft", request),

  accountsCancelDraftVerification: (request: CancelDraftVerification) =>
    call<{ ok: true }>("accounts_cancel_draft_verification", request),

  accountsVerifySaved: (request: VerifyAccountConnection) =>
    call<AccountConnectionVerification>("accounts_verify_saved", request),

  accountsCancelSavedVerification: (request: CancelConnectionVerification) =>
    call<{ ok: true }>("accounts_cancel_saved_verification", request),

  // Sync
  accountsRefreshSync: (accountId: string) =>
    call<{ ok: true }>("accounts_refresh_sync", { accountId }),

  syncStates: () => call<AccountSyncState[]>("sync_states"),

  // Folders, mail list/search, reading & attachments
  foldersList: (accountId: string) =>
    call<Folder[]>("folders_list", { accountId }),

  emailsList: (query: EmailListQuery) => call<EmailPage>("emails_list", query),

  emailGet: (emailId: string) => call<EmailDetail>("email_get", { emailId }),

  mailConversation: (emailId: string) =>
    call<ConversationPage>("mail_conversation", { emailId }),

  emailFetchBody: (emailId: string) =>
    call<EmailDetail>("email_fetch_body", { emailId }),

  emailRequestPreviews: (emailIds: string[]) =>
    call<{ ok: true }>("email_request_previews", { emailIds }),

  emailPrepareBody: (args: {
    emailId: string;
    loadRemoteImages?: boolean;
    originPrefix?: string;
    darkMode?: boolean;
  }) => call<PreparedMobileBody>("email_prepare_body", args),

  emailReleaseBody: (token: string) =>
    call<{ ok: true }>("email_release_body", { token }),

  emailResolveLink: (emailId: string, token: string, index: number) =>
    call<{ url: string }>("email_resolve_link", { emailId, token, index }),

  attachmentExportToCache: (emailId: string, attachmentId: string) =>
    call<ExportedAttachment>("attachment_export_to_cache", {
      emailId,
      attachmentId,
    }),

  // Triage & organize
  emailSetFlag: (emailId: string, flag: "read" | "starred", value: boolean) =>
    call<{ status: FlagChangeStatus }>("email_set_flag", {
      emailId,
      flag,
      value,
    }),

  emailsSetFlag: (emailIds: string[], flag: "read" | "starred", value: boolean) =>
    call<FlagBatchOutcome>("emails_set_flag", { emailIds, flag, value }),

  mailMarkScopeRead: (scope: MarkReadScope) =>
    call<MarkScopeReadOutcome>("mail_mark_scope_read", scope),

  emailArchive: (emailIds: string[], partial = false) =>
    call<ArchiveOutcome>("email_archive", { emailIds, partial }),

  emailUnarchive: (emailIds: string[], partial = false) =>
    call<ArchiveOutcome>("email_unarchive", { emailIds, partial }),

  emailUndoArchive: (undoToken: string) =>
    call<{ ok: true }>("email_undo_archive", { undoToken }),

  emailMove: (emailIds: string[], targetFolderId: string, partial = false) =>
    call<EmailMove>("email_move", { emailIds, targetFolderId, partial }),

  emailUndoMove: (batchId: string) =>
    call<{ ok: true }>("email_undo_move", { batchId }),

  emailDelete: (
    emailIds: string[],
    options?: { confirmedPermanent?: boolean; partial?: boolean },
  ) =>
    call<EmailDeletion>("email_delete", {
      emailIds,
      confirmedPermanent: options?.confirmedPermanent ?? false,
      partial: options?.partial ?? false,
    }),

  emailUndoDelete: (batchId: string) =>
    call<{ ok: true }>("email_undo_delete", { batchId }),

  // Verification codes (OTP)
  verificationCodeStatus: (emailId: string, allowFetch = true) =>
    call<VerificationCodeStatus>("verification_code_status", {
      emailId,
      allowFetch,
    }),

  verificationCodeCachedStatus: (emailId: string) =>
    call<VerificationCodeStatus>("verification_code_cached_status", {
      emailId,
    }),

  verificationCodeCopy: (
    emailId: string,
    recognitionId: string,
    trashAfterCopy: boolean,
  ) =>
    call<MobileVerificationCodeCopy>("verification_code_copy", {
      emailId,
      recognitionId,
      trashAfterCopy,
    }),

  // Settings
  settingsGet: () => call<SettingsSnapshot>("settings_get"),

  settingsPatch: (patch: SettingsPatch) =>
    call<SettingsSnapshot>("settings_patch", patch),

  // Native platform helpers
  copyToClipboard,
  openExternalUrl,
  previewFile,
  shareFile,
  beginBackgroundDrain,

  subscribeEvents(listener: (event: CoreEventPayload) => void): () => void {
    const sub = subscribeCoreEvents((rawJson) => {
      try {
        const envelope = JSON.parse(rawJson) as BridgeEventEnvelope;
        if (envelope?.kind === "core" && envelope.event) {
          listener(envelope.event);
        }
      } catch {
        // Ignore malformed event envelopes; events are refresh hints only.
      }
    });
    return () => sub.remove();
  },
};
