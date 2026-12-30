import { uuid } from "expo";
import type {
  Account,
  AccountSyncState,
  ApiResult,
  AppError,
  BeginOAuthAccount,
  BeginOAuthReauthorization,
  ConfirmOAuthMailbox,
  CreateOAuthAccount,
  Draft,
  DraftChanged,
  E2eeBackupImportOutcome,
  E2eeMergePreview,
  E2eeMergeStrategy,
  E2eeSyncChanged,
  ErrorCode,
  InlineImage,
  OAuthSignInResult,
  OutboxChanged,
  VerificationCodeCopyOutcome,
} from "@mailx/generated/accounts";
import {
  createCoreRpcMethods,
  MailxClientError,
} from "@mailx/frontend-lib/core-rpc-client";

import {
  beginBackgroundDrain,
  cancelWebAuthSession,
  copySensitiveToClipboard,
  copyToClipboard,
  initCore,
  invokeRaw,
  openExternalUrl,
  openWebAuthSession,
  previewFile,
  shareFile,
  shutdownCore,
  subscribeCoreEvents,
  type WebAuthSessionResult,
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

export interface MobileAttachmentFileInput {
  path: string;
  fileName?: string | null;
}

export interface MobileInlineImagesAdded {
  draft: Draft;
  inserted: InlineImage[];
}

export interface MobileInlineImagePreview {
  dataUri: string;
  mediaType: string;
}

export interface MobileOAuthBrowserStart {
  sessionId: string;
  authorizationUrl: string;
}

export interface MobileOAuthDeviceStart {
  sessionId: string;
  verificationUri: string;
  verificationUriComplete: string | null;
  userCode: string;
  expiresInSecs: number;
  intervalSecs: number;
}

export type MobileOAuthPollOutcome =
  | { status: "pending" }
  | { status: "complete"; result: OAuthSignInResult };

export type MobileOAuthReauthPollOutcome =
  | { status: "pending" }
  | { status: "complete"; account: Account };

export type { WebAuthSessionResult };

export type FlagChangeStatus = "unchanged" | "queued" | "localOnly";

export type CoreEventPayload =
  | { type: "sync"; data?: AccountSyncState; state?: AccountSyncState }
  | {
      type: "previews";
      data?: { items: { emailId: string; preview: string }[] };
      items?: { emailId: string; preview: string }[];
    }
  | {
      type: "mailStateChanged";
      data?: {
        accountIds: string[];
        emailIds: string[];
        kind: string;
        changedCount: number;
        undoToken?: string | null;
      };
    }
  | {
      type: "accountRemoved";
      data?: { accountId: string; draftIds: string[] };
      accountId?: string;
      draftIds?: string[];
    }
  | {
      type: "newMail";
      data?: { accountId: string; messages: { emailId: string }[] };
    }
  | { type: "draftChanged"; data?: DraftChanged }
  | { type: "outbox"; data?: OutboxChanged }
  | { type: "sentCopies"; data?: { accountId: string } }
  | { type: "deletions"; data?: { accountId: string } }
  | { type: "moves"; data?: { accountId: string } }
  | { type: "e2eeSync"; data?: E2eeSyncChanged }
  | { type: string; data?: unknown; [key: string]: unknown };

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

export {
  ANDROID_BODY_ORIGIN_PREFIX,
  bodyOriginPrefixForPlatform,
} from "@/lib/body-origin";

export { MailxClientError };

async function rpcCall<T>(
  command: string,
  payload?: Record<string, unknown>,
): Promise<T> {
  const payloadJson = payload === undefined ? "{}" : JSON.stringify(payload);
  const raw = await invokeRaw(command, payloadJson);
  return unwrapApiResult<T>(raw);
}

// Use the native UUID generator on hosts without Web Crypto.
const coreRpc = createCoreRpcMethods(
  { call: rpcCall, subscribe: () => () => undefined },
  () => uuid.v4(),
);

export function generateUuidV4(): string {
  return uuid.v4();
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

  // Mobile-host-specific lifecycle & host commands
  hostStatus: () => rpcCall<MobileHostStatus>("host_status"),

  setActivity: (activity: "foreground" | "background") =>
    rpcCall<{ ok: true }>("app_set_activity", { activity }),

  // Shared domain RPC commands (`mailx-host-rpc` via `createCoreRpcMethods`)
  accountsList: coreRpc.listAccounts,
  accountsGet: coreRpc.getAccount,
  accountsCreate: coreRpc.createAccount,
  accountsUpdateProfile: coreRpc.updateProfile,
  accountsUpdateConnection: coreRpc.updateConnection,
  accountsRemove: coreRpc.removeAccount,
  verifyDraftConnection: coreRpc.verifyDraftConnection,
  verifyAccountConnection: coreRpc.verifyAccountConnection,

  // Mobile OAuth 2.0 (native custom-scheme redirect primary + RFC 8628 device-code fallback)
  oauthBeginMobile: (input: BeginOAuthAccount) =>
    rpcCall<MobileOAuthBrowserStart>("accounts_oauth_begin_mobile", {
      providerId: input.providerId,
      route: input.route,
    }),
  oauthReauthorizeMobile: (input: BeginOAuthReauthorization) =>
    rpcCall<MobileOAuthBrowserStart>("accounts_oauth_reauthorize_mobile", {
      providerId: input.providerId,
      accountId: input.accountId,
      expectedRevision: input.expectedRevision,
    }),
  oauthDeliverCallback: (sessionId: string, callbackUrl: string) =>
    rpcCall<{ ok: true }>("accounts_oauth_deliver_callback", {
      sessionId,
      callbackUrl,
    }),
  oauthFinish: (sessionId: string) =>
    rpcCall<OAuthSignInResult>("accounts_oauth_finish", { sessionId }),
  oauthReauthorizeFinish: (sessionId: string) =>
    rpcCall<Account>("accounts_oauth_reauthorize_finish", { sessionId }),
  oauthBeginDevice: (input: BeginOAuthAccount) =>
    rpcCall<MobileOAuthDeviceStart>("accounts_oauth_begin_device", {
      providerId: input.providerId,
      route: input.route,
    }),
  oauthReauthorizeDevice: (input: BeginOAuthReauthorization) =>
    rpcCall<MobileOAuthDeviceStart>("accounts_oauth_reauthorize_device", {
      providerId: input.providerId,
      accountId: input.accountId,
      expectedRevision: input.expectedRevision,
    }),
  oauthPoll: (sessionId: string) =>
    rpcCall<MobileOAuthPollOutcome>("accounts_oauth_poll", { sessionId }),
  oauthReauthorizePoll: (sessionId: string) =>
    rpcCall<MobileOAuthReauthPollOutcome>("accounts_oauth_reauthorize_poll", {
      sessionId,
    }),
  oauthConfirmMailbox: (input: ConfirmOAuthMailbox) =>
    rpcCall<OAuthSignInResult>("accounts_oauth_confirm_mailbox", {
      sessionId: input.sessionId,
      emailAddress: input.emailAddress,
    }),
  oauthCreate: (input: CreateOAuthAccount) =>
    rpcCall<Account>("accounts_oauth_create", {
      sessionId: input.sessionId,
      requestId: input.requestId,
      profile: input.profile,
    }),
  oauthCancel: (sessionId: string) =>
    rpcCall<{ ok: true }>("accounts_oauth_cancel", { sessionId }),

  accountsRefreshSync: coreRpc.refreshSync,
  syncStates: coreRpc.listSyncStates,

  foldersList: coreRpc.listFolders,
  tagsList: coreRpc.listMailTags,
  tagCreate: coreRpc.createMailTag,
  tagUpdate: coreRpc.updateMailTag,
  tagDelete: coreRpc.deleteMailTag,
  tagsReorder: coreRpc.reorderMailTags,
  emailsList: coreRpc.listEmails,
  emailGet: coreRpc.getEmail,
  mailConversation: coreRpc.getConversation,
  emailFetchBody: coreRpc.fetchBody,
  emailRequestPreviews: coreRpc.requestPreviews,
  avatarGet: coreRpc.getAvatar,

  // Mobile-host-specific isolated body protocol & sandboxed attachment export
  emailPrepareBody: (args: {
    emailId: string;
    loadRemoteImages?: boolean;
    originPrefix?: string;
    darkMode?: boolean;
    inConversation?: boolean;
  }) => rpcCall<PreparedMobileBody>("emails_prepare_body", args),

  emailReleaseBody: (token: string) =>
    rpcCall<{ ok: true }>("emails_release_body", { token }),

  emailResolveLink: (emailId: string, token: string, index: number) =>
    rpcCall<{ url: string }>("emails_resolve_link", { emailId, token, index }),

  attachmentExportToCache: (emailId: string, attachmentId: string) =>
    rpcCall<ExportedAttachment>("attachments_export_to_cache", {
      emailId,
      attachmentId,
    }),

  draftAttachmentExportToCache: (draftId: string, attachmentId: string) =>
    rpcCall<ExportedAttachment>("draft_attachments_export_to_cache", {
      draftId,
      attachmentId,
    }),

  // Shared triage, organize & verification code status
  emailSetFlag: coreRpc.setFlag,
  emailsSetFlag: coreRpc.setFlags,
  emailSetTags: coreRpc.setEmailTags,
  mailMarkScopeRead: coreRpc.markScopeRead,
  emailArchive: coreRpc.archiveEmails,
  emailUnarchive: coreRpc.unarchiveEmails,
  emailUndoArchive: coreRpc.undoArchive,
  emailSnooze: coreRpc.snoozeEmails,
  emailUnsnooze: coreRpc.unsnoozeEmails,
  emailUndoSnooze: coreRpc.undoSnooze,
  emailAcknowledgeSnooze: coreRpc.acknowledgeSnooze,
  emailSetAside: coreRpc.setAsideEmails,
  emailUnsetAside: coreRpc.unsetAsideEmails,
  emailUndoSetAside: coreRpc.undoSetAside,
  emailMove: coreRpc.moveEmails,
  emailUndoMove: coreRpc.undoMove,
  emailDelete: (
    emailIds: string[],
    options?: { confirmedPermanent?: boolean; partial?: boolean },
  ) =>
    coreRpc.deleteEmails(
      emailIds,
      options?.confirmedPermanent ?? false,
      options?.partial ?? false,
    ),
  emailUndoDelete: coreRpc.undoDelete,
  verificationCodeStatus: (emailId: string, allowFetch = true) =>
    coreRpc.getVerificationCode(emailId, allowFetch),

  // Mobile-host-specific OTP copy (returns `{ code, outcome }` for native clipboard)
  verificationCodeCopy: (
    emailId: string,
    recognitionId: string,
    trashAfterCopy: boolean,
    markReadAfterCopy?: boolean,
  ) =>
    rpcCall<MobileVerificationCodeCopy>("emails_copy_verification_code", {
      emailId,
      recognitionId,
      trashAfterCopy,
      ...(markReadAfterCopy !== undefined ? { markReadAfterCopy } : {}),
    }),

  verificationCodeUndoDelete: (batchId: string) =>
    rpcCall<void>("emails_undo_verification_code_delete", { batchId }),

  // Shared compose, drafts, attachments, contacts, identities, signatures & outbox
  draftCreate: coreRpc.createDraft,
  draftCreateFrom: coreRpc.createDraftFrom,
  draftsList: coreRpc.listDrafts,
  draftGet: coreRpc.getDraft,
  draftUpdate: coreRpc.updateDraft,
  draftDelete: coreRpc.deleteDraft,
  attachmentRemove: coreRpc.removeAttachment,
  attachmentPolicy: coreRpc.attachmentPolicy,
  attachmentsAddFiles: (args: {
    draftId: string;
    expectedRevision: number;
    files: MobileAttachmentFileInput[];
  }) => rpcCall<Draft>("attachments_add_files", args),
  inlineImagesAddFiles: (args: {
    draftId: string;
    expectedRevision: number;
    files: MobileAttachmentFileInput[];
  }) => rpcCall<MobileInlineImagesAdded>("inline_images_add_files", args),
  inlineImagePreviewDataUri: (draftId: string, attachmentId: string) =>
    rpcCall<MobileInlineImagePreview>("inline_image_preview_data_uri", {
      draftId,
      attachmentId,
    }),
  contactsSuggest: coreRpc.suggestContacts,
  contactsListCollected: coreRpc.listCollectedContacts,
  identitiesList: coreRpc.listIdentities,
  signaturesList: coreRpc.listSignatures,
  signatureSave: coreRpc.saveSignature,
  signatureDelete: coreRpc.deleteSignature,
  signatureSetDefault: coreRpc.setDefaultSignature,
  signatureSetAccountDefault: coreRpc.setAccountDefaultSignature,
  draftApplySignature: coreRpc.applyDraftSignature,
  outboxQueueSend: coreRpc.queueSend,
  outboxList: coreRpc.listOutbox,
  outboxGet: coreRpc.getOutbox,
  outboxCancel: coreRpc.cancelOutbox,
  outboxDeleteFailed: coreRpc.deleteFailedOutbox,
  outboxDelete: coreRpc.deleteOutbox,
  outboxSendNow: coreRpc.sendOutboxNow,
  outboxRetryNow: coreRpc.retryOutboxNow,
  outboxRetrySentCopy: coreRpc.retrySentCopy,
  outboxResolveUnknown: coreRpc.resolveUnknown,

  // Shared settings & network diagnostics
  settingsGet: coreRpc.getSettings,
  settingsPatch: coreRpc.updateSettings,
  clearImageCache: coreRpc.clearImageCache,
  networkProxyPassword: coreRpc.networkProxyPassword,
  setNetworkProxyPassword: coreRpc.setNetworkProxyPassword,
  removeNetworkProxyPassword: coreRpc.removeNetworkProxyPassword,
  testNetworkRoute: coreRpc.testNetworkRoute,

  // Shared end-to-end encrypted configuration sync
  e2eeSyncStatus: coreRpc.e2eeSyncStatus,
  e2eeSyncSaveConfig: coreRpc.e2eeSyncSaveConfig,
  e2eeSyncTestConnection: coreRpc.e2eeSyncTestConnection,
  e2eeSyncSetupOrUnlock: coreRpc.e2eeSyncSetupOrUnlock,
  e2eeSyncRunNow: coreRpc.e2eeSyncRunNow,
  e2eeSyncRestoreFromRemote: coreRpc.e2eeSyncRestoreFromRemote,
  e2eeSyncLock: coreRpc.e2eeSyncLock,
  e2eeSyncDisconnect: coreRpc.e2eeSyncDisconnect,
  e2eeSyncChangePassphrase: coreRpc.e2eeSyncChangePassphrase,
  e2eeSyncRecoveryKey: coreRpc.e2eeSyncRecoveryKey,
  e2eeSyncResetPassphrase: coreRpc.e2eeSyncResetPassphrase,
  e2eeSyncClearRemoteSecrets: coreRpc.e2eeSyncClearRemoteSecrets,

  // Mobile-host-specific sandboxed `.mailxbak` backup export / preview / import
  e2eeBackupExportToCache: (args: {
    passphrase: string;
    includeSecrets: boolean;
  }) => rpcCall<ExportedAttachment>("e2ee_backup_export_to_cache", args),

  e2eeBackupPreviewFile: (args: {
    path: string;
    passphrase?: string;
    recoveryKey?: string;
  }) => rpcCall<E2eeMergePreview>("e2ee_backup_preview_file", args),

  e2eeBackupImportFile: (args: {
    path: string;
    passphrase?: string;
    recoveryKey?: string;
    strategy: E2eeMergeStrategy;
  }) => rpcCall<E2eeBackupImportOutcome>("e2ee_backup_import_file", args),

  // Native platform helpers
  copyToClipboard,
  copySensitiveToClipboard,
  openExternalUrl,
  openWebAuthSession,
  cancelWebAuthSession,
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
