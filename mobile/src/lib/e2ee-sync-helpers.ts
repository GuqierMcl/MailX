import type {
  Account,
  E2eeBackendConfigInput,
  E2eeBackendKind,
  E2eeBackendSummary,
  SecretUpdate,
} from "@mailx/generated/accounts";

import { isMobileOAuthProviderId } from "@/features/accounts/oauth-helpers";

export const DEFAULT_GIST_FILENAME = "mailx-sync.v1.json";
export const DEFAULT_REPO_FILE_PATH = "mailx/mailx-sync.v1.json";

const SHA256_HEX_RE = /^[0-9a-f]{64}$/;

export interface MobileSyncBackendForm {
  kind: E2eeBackendKind;
  allowInsecureHttp: boolean;
  trustedCert: string;
  // WebDAV
  webdavUrl: string;
  webdavRemotePath: string;
  webdavUsername: string;
  webdavPassword: string;
  webdavPasswordDirty: boolean;
  // S3
  s3Endpoint: string;
  s3Region: string;
  s3Bucket: string;
  s3Prefix: string;
  s3AccessKeyId: string;
  s3SecretAccessKey: string;
  s3SecretDirty: boolean;
  s3PathStyle: boolean;
  // GitHub Gist / Gitee
  gistId: string;
  gistFilename: string;
  gistApiUrl: string;
  gistToken: string;
  gistTokenDirty: boolean;
  // Gitea / GitLab / CNB
  repoServerUrl: string;
  repoSlug: string;
  repoFilePath: string;
  repoToken: string;
  repoTokenDirty: boolean;
}

export type BackendInputBuildResult =
  | { ok: true; input: E2eeBackendConfigInput }
  | {
      ok: false;
      errorKey:
        | "webdavUrlRequired"
        | "s3FieldsRequired"
        | "repoFieldsRequired"
        | "credentialRequired"
        | "officialHostRequiresHttps"
        | "insecureHttpConfirmRequired"
        | "invalidCertFingerprint";
    };

export function isOfficialManagedSyncUrl(
  kind: E2eeBackendKind,
  rawUrl: string,
): boolean {
  if (kind === "webdav" || kind === "s3") return false;
  const trimmed = rawUrl.trim();
  if (!trimmed) return true;
  let host: string;
  try {
    host = new URL(trimmed).hostname.toLowerCase().replace(/\.+$/, "");
  } catch {
    return false;
  }
  const matches = (domain: string) =>
    host === domain || host.endsWith(`.${domain}`);
  if (kind === "githubGist") return matches("github.com");
  if (kind === "gitee") return matches("gitee.com");
  if (kind === "gitea") return matches("gitea.com");
  if (kind === "gitlab") return matches("gitlab.com");
  return matches("cnb.cool") || matches("cnb.build");
}

export function defaultManagedSyncUrl(kind: E2eeBackendKind): string {
  switch (kind) {
    case "githubGist":
      return "https://api.github.com";
    case "gitee":
      return "https://gitee.com/api/v5";
    case "gitea":
      return "https://gitea.com";
    case "gitlab":
      return "https://gitlab.com";
    case "cnb":
      return "https://cnb.cool";
    default:
      return "";
  }
}

export function activeBackendEndpointUrl(form: MobileSyncBackendForm): string {
  if (form.kind === "webdav") return form.webdavUrl;
  if (form.kind === "s3") return form.s3Endpoint;
  if (form.kind === "githubGist" || form.kind === "gitee") {
    return form.gistApiUrl;
  }
  const explicit = form.repoServerUrl.trim();
  if (explicit) return explicit;
  const slug = form.repoSlug.trim();
  if (/^https?:\/\//i.test(slug)) {
    try {
      return new URL(slug).origin;
    } catch {
      return slug;
    }
  }
  return "";
}

export function isSameCredentialScope(
  summary: E2eeBackendSummary | null,
  form: MobileSyncBackendForm,
): boolean {
  if (!summary || summary.kind !== form.kind || !summary.credentialConfigured) {
    return false;
  }
  const normUrl = (raw: string) => raw.trim().replace(/\/+$/, "");
  switch (summary.kind) {
    case "webdav":
      return (
        normUrl(summary.url) === normUrl(form.webdavUrl) &&
        summary.username.trim() === form.webdavUsername.trim()
      );
    case "s3":
      return (
        normUrl(summary.endpoint) === normUrl(form.s3Endpoint) &&
        summary.bucket.trim() === form.s3Bucket.trim() &&
        summary.accessKeyId.trim() === form.s3AccessKeyId.trim()
      );
    case "githubGist":
    case "gitee":
      return normUrl(summary.apiUrl) === normUrl(form.gistApiUrl);
    case "gitea":
    case "gitlab":
    case "cnb":
      return (
        normUrl(summary.serverUrl) === normUrl(form.repoServerUrl) &&
        summary.repo.trim() === form.repoSlug.trim()
      );
  }
}

export function backendSummaryToKeepInput(
  summary: E2eeBackendSummary,
): E2eeBackendConfigInput {
  const keep: SecretUpdate = { action: "keep" };
  switch (summary.kind) {
    case "webdav":
      return {
        kind: "webdav",
        url: summary.url,
        remotePath: summary.remotePath,
        username: summary.username,
        password: keep,
        allowInsecureHttp: summary.allowInsecureHttp,
        trustedCertificate: summary.trustedCertificate ?? null,
      };
    case "s3":
      return {
        kind: "s3",
        endpoint: summary.endpoint,
        region: summary.region,
        bucket: summary.bucket,
        prefix: summary.prefix,
        accessKeyId: summary.accessKeyId,
        secretAccessKey: keep,
        pathStyle: summary.pathStyle,
        allowInsecureHttp: summary.allowInsecureHttp,
        trustedCertificate: summary.trustedCertificate ?? null,
      };
    case "githubGist":
    case "gitee":
      return {
        kind: summary.kind,
        gistId: summary.gistId,
        filename: summary.filename,
        apiUrl: summary.apiUrl,
        token: keep,
        allowInsecureHttp: summary.allowInsecureHttp,
        trustedCertificate: summary.trustedCertificate ?? null,
      };
    case "gitea":
    case "gitlab":
    case "cnb":
      return {
        kind: summary.kind,
        serverUrl: summary.serverUrl,
        repo: summary.repo,
        filePath: summary.filePath,
        token: keep,
        allowInsecureHttp: summary.allowInsecureHttp,
        trustedCertificate: summary.trustedCertificate ?? null,
      };
  }
}

export function backendUsesHttpUrl(
  kind: E2eeBackendKind,
  rawUrl: string,
): boolean {
  if (isOfficialManagedSyncUrl(kind, rawUrl)) return false;
  const trimmed = rawUrl.trim().toLowerCase();
  return trimmed.startsWith("http://");
}

export function createBackendFormFromSummary(
  summary: E2eeBackendSummary | null,
  fallbackKind: E2eeBackendKind = "webdav",
): MobileSyncBackendForm {
  const base: MobileSyncBackendForm = {
    kind: summary?.kind ?? fallbackKind,
    allowInsecureHttp: false,
    trustedCert: "",
    webdavUrl: "",
    webdavRemotePath: DEFAULT_REPO_FILE_PATH,
    webdavUsername: "",
    webdavPassword: "",
    webdavPasswordDirty: false,
    s3Endpoint: "",
    s3Region: "",
    s3Bucket: "",
    s3Prefix: "mailx",
    s3AccessKeyId: "",
    s3SecretAccessKey: "",
    s3SecretDirty: false,
    s3PathStyle: true,
    gistId: "",
    gistFilename: DEFAULT_GIST_FILENAME,
    gistApiUrl: "",
    gistToken: "",
    gistTokenDirty: false,
    repoServerUrl: "",
    repoSlug: "",
    repoFilePath: DEFAULT_REPO_FILE_PATH,
    repoToken: "",
    repoTokenDirty: false,
  };
  if (!summary) return base;
  if (summary.kind === "webdav") {
    return {
      ...base,
      kind: "webdav",
      webdavUrl: summary.url,
      webdavRemotePath: summary.remotePath,
      webdavUsername: summary.username,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCert: summary.trustedCertificate ?? "",
    };
  }
  if (summary.kind === "s3") {
    return {
      ...base,
      kind: "s3",
      s3Endpoint: summary.endpoint,
      s3Region: summary.region,
      s3Bucket: summary.bucket,
      s3Prefix: summary.prefix,
      s3AccessKeyId: summary.accessKeyId,
      s3PathStyle: summary.pathStyle,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCert: summary.trustedCertificate ?? "",
    };
  }
  if (summary.kind === "githubGist" || summary.kind === "gitee") {
    return {
      ...base,
      kind: summary.kind,
      gistId: summary.gistId,
      gistFilename: summary.filename || DEFAULT_GIST_FILENAME,
      gistApiUrl: summary.apiUrl,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCert: summary.trustedCertificate ?? "",
    };
  }
  return {
    ...base,
    kind: summary.kind,
    repoServerUrl: summary.serverUrl,
    repoSlug: summary.repo,
    repoFilePath: summary.filePath || DEFAULT_REPO_FILE_PATH,
    allowInsecureHttp: summary.allowInsecureHttp,
    trustedCert: summary.trustedCertificate ?? "",
  };
}

export function buildBackendConfigInput(
  form: MobileSyncBackendForm,
  hasStoredCredential: boolean,
): BackendInputBuildResult {
  const endpointUrl = activeBackendEndpointUrl(form);
  const official = isOfficialManagedSyncUrl(form.kind, endpointUrl);
  const rawUsesHttp = endpointUrl.trim().toLowerCase().startsWith("http://");
  if (official && rawUsesHttp) {
    return { ok: false, errorKey: "officialHostRequiresHttps" };
  }

  const usesHttp = backendUsesHttpUrl(form.kind, endpointUrl);
  if (usesHttp && !form.allowInsecureHttp) {
    return { ok: false, errorKey: "insecureHttpConfirmRequired" };
  }

  const allowInsecureHttp = official ? false : usesHttp && form.allowInsecureHttp;
  const normalizedCert =
    official || allowInsecureHttp
      ? null
      : form.trustedCert.trim().toLowerCase() || null;

  if (normalizedCert && !SHA256_HEX_RE.test(normalizedCert)) {
    return { ok: false, errorKey: "invalidCertFingerprint" };
  }

  const secretOf = (value: string, dirty: boolean): SecretUpdate =>
    dirty ? { action: "replace", value } : { action: "keep" };

  if (form.kind === "webdav") {
    const url = form.webdavUrl.trim();
    if (!url) {
      return { ok: false, errorKey: "webdavUrlRequired" };
    }
    return {
      ok: true,
      input: {
        kind: "webdav",
        url,
        remotePath: form.webdavRemotePath.trim() || DEFAULT_REPO_FILE_PATH,
        username: form.webdavUsername.trim(),
        password: secretOf(form.webdavPassword, form.webdavPasswordDirty),
        allowInsecureHttp,
        trustedCertificate: normalizedCert,
      },
    };
  }

  if (form.kind === "s3") {
    const endpoint = form.s3Endpoint.trim();
    const bucket = form.s3Bucket.trim();
    const region = form.s3Region.trim();
    const accessKeyId = form.s3AccessKeyId.trim();
    if (!endpoint || !bucket || !accessKeyId) {
      return { ok: false, errorKey: "s3FieldsRequired" };
    }
    if (!hasStoredCredential && !form.s3SecretAccessKey.trim()) {
      return { ok: false, errorKey: "credentialRequired" };
    }
    return {
      ok: true,
      input: {
        kind: "s3",
        endpoint,
        region,
        bucket,
        prefix: form.s3Prefix.trim(),
        accessKeyId,
        secretAccessKey: secretOf(form.s3SecretAccessKey, form.s3SecretDirty),
        pathStyle: form.s3PathStyle,
        allowInsecureHttp,
        trustedCertificate: normalizedCert,
      },
    };
  }

  if (form.kind === "githubGist" || form.kind === "gitee") {
    if (!hasStoredCredential && !form.gistToken.trim()) {
      return { ok: false, errorKey: "credentialRequired" };
    }
    return {
      ok: true,
      input: {
        kind: form.kind,
        gistId: form.gistId.trim(),
        filename: form.gistFilename.trim() || DEFAULT_GIST_FILENAME,
        apiUrl: form.gistApiUrl.trim(),
        token: secretOf(form.gistToken, form.gistTokenDirty),
        allowInsecureHttp,
        trustedCertificate: normalizedCert,
      },
    };
  }

  const repo = form.repoSlug.trim();
  if (!repo) {
    return { ok: false, errorKey: "repoFieldsRequired" };
  }
  if (!hasStoredCredential && !form.repoToken.trim()) {
    return { ok: false, errorKey: "credentialRequired" };
  }
  return {
    ok: true,
    input: {
      kind: form.kind,
      serverUrl: form.repoServerUrl.trim(),
      repo,
      filePath: form.repoFilePath.trim() || DEFAULT_REPO_FILE_PATH,
      token: secretOf(form.repoToken, form.repoTokenDirty),
      allowInsecureHttp,
      trustedCertificate: normalizedCert,
    },
  };
}

function hostFromUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  try {
    return new URL(trimmed).host;
  } catch {
    try {
      return new URL(`https://${trimmed}`).host;
    } catch {
      return "";
    }
  }
}

export function formatBackendShortSummary(
  summary: E2eeBackendSummary | null,
): string {
  if (!summary) return "";
  switch (summary.kind) {
    case "webdav": {
      const host = hostFromUrl(summary.url);
      return host ? `WebDAV · ${host}` : "WebDAV";
    }
    case "s3":
      return summary.bucket ? `S3 · ${summary.bucket}` : "S3";
    case "githubGist":
      return summary.gistId
        ? `GitHub Gist · ${summary.gistId.slice(0, 8)}`
        : "GitHub Gist";
    case "gitee":
      return summary.gistId
        ? `Gitee · ${summary.gistId.slice(0, 8)}`
        : "Gitee";
    case "gitea":
      return summary.repo ? `Gitea · ${summary.repo}` : "Gitea";
    case "gitlab":
      return summary.repo ? `GitLab · ${summary.repo}` : "GitLab";
    case "cnb":
      return summary.repo ? `CNB · ${summary.repo}` : "CNB";
  }
}

export function parseRecoveryKeyWords(raw: string): string[] {
  // Strip common numbered list markers (e.g. "1. apple", "12) banana") and
  // split on whitespace, commas, or newlines.
  const cleaned = raw
    .replace(/\b\d+\s*[.)、:：-]\s*/g, " ")
    .replace(/[,，;；\r\n\t]+/g, " ")
    .trim();
  if (!cleaned) return [];
  return cleaned
    .split(/\s+/)
    .map((word) => word.trim().toLowerCase())
    .filter(Boolean);
}

export function normalizeRecoveryKeyInput(raw: string): string {
  return parseRecoveryKeyWords(raw).join(" ");
}

export function formatRecoveryKeyDocument(words: readonly string[]): string {
  return [
    "MailX 同步恢复密钥 / MailX sync recovery key",
    "",
    "用于「设置 → 同步与备份」。忘记同步密码时，输入下面这 24 个词即可设置新密码，已同步的数据不需要重新加密。",
    "Use it in Settings → Sync & Backup. If you forget your sync passphrase, enter these 24 words to set a new one; synced data does not need to be re-encrypted.",
    "",
    "与同步密码同等重要：拿到它就能解开全部同步数据。请离线保存，不要截图、上传或发给他人。",
    "As important as your sync passphrase: it unlocks all synced data. Keep it offline — never screenshot, upload or share it.",
    "",
    words.join(" "),
    "",
  ].join("\n");
}

export type AccountAttentionKind =
  | "ok"
  | "oauthReauth"
  | "unsupportedMobileOauth"
  | "missingPassword"
  | "needsSecurityConfirm"
  | "desktopProtocol";

export interface AccountAttention {
  kind: AccountAttentionKind;
  protocolBadge: string | null;
}

export function classifyAccountAttention(account: Account): AccountAttention {
  let oauthProtocolBadge = "OAuth";
  if ("backend" in account) {
    switch (account.backend) {
      case "ews":
        return { kind: "desktopProtocol", protocolBadge: "EWS" };
      case "pop3":
        return { kind: "desktopProtocol", protocolBadge: "POP3" };
      case "graph":
        if (account.authentication.kind === "oauth2") {
          oauthProtocolBadge = "Graph";
          break;
        }
        return { kind: "desktopProtocol", protocolBadge: "Graph" };
      case "local":
        return { kind: "desktopProtocol", protocolBadge: "Local" };
    }
  }

  const routeNeedsSecurityConfirm =
    account.route.kind === "custom" &&
    account.route.authentication?.trust === "needsConfirmation";
  const routeMissingPassword =
    account.route.kind === "custom" &&
    Boolean(
      account.route.authentication &&
        !account.route.authentication.passwordConfigured,
    );

  if (account.authentication.kind === "oauth2") {
    if (!isMobileOAuthProviderId(account.providerId)) {
      return { kind: "unsupportedMobileOauth", protocolBadge: oauthProtocolBadge };
    }
    if (
      account.authentication.state === "needsReauthorization" ||
      !account.authentication.imap.credentialConfigured ||
      !account.authentication.smtp.credentialConfigured
    ) {
      return { kind: "oauthReauth", protocolBadge: oauthProtocolBadge };
    }
    if (
      account.authentication.imap.trust === "needsConfirmation" ||
      account.authentication.smtp.trust === "needsConfirmation" ||
      routeNeedsSecurityConfirm
    ) {
      return { kind: "needsSecurityConfirm", protocolBadge: oauthProtocolBadge };
    }
    if (routeMissingPassword) {
      return { kind: "missingPassword", protocolBadge: oauthProtocolBadge };
    }
    return { kind: "ok", protocolBadge: oauthProtocolBadge };
  }

  if (account.authentication.kind === "password") {
    if (
      account.authentication.imap.trust === "needsConfirmation" ||
      account.authentication.smtp.trust === "needsConfirmation" ||
      routeNeedsSecurityConfirm
    ) {
      return { kind: "needsSecurityConfirm", protocolBadge: null };
    }
    if (
      !account.authentication.imap.passwordConfigured ||
      !account.authentication.smtp.passwordConfigured ||
      routeMissingPassword
    ) {
      return { kind: "missingPassword", protocolBadge: null };
    }
  }

  return { kind: "ok", protocolBadge: null };
}

export interface MobileOAuthAttentionCounts {
  reauthMobileOauthCount: number;
  unsupportedCustomOauthCount: number;
}

/**
 * Classifies synced accounts needing OAuth re-authorization into mobile-supported
 * OAuth accounts (e.g. Microsoft) vs custom/unsupported OAuth providers.
 *
 * Prefers exact account IDs (`accountsNeedingOauthIds`) and falls back to matching
 * legacy display labels (`accountsNeedingOauth`) by ID, email address, or
 * `"DisplayName (email)"` when older backends do not populate the ID list.
 * IDs or labels that do not match any loaded local account are ignored so
 * transient list refreshes or stale entries never misreport Microsoft accounts.
 */
export function classifyAccountsNeedingOauth(
  accounts: readonly Pick<Account, "id" | "providerId" | "emailAddress" | "displayName">[],
  accountsNeedingOauth: readonly string[],
  accountsNeedingOauthIds?: readonly string[],
): MobileOAuthAttentionCounts {
  const ids =
    accountsNeedingOauthIds && accountsNeedingOauthIds.length > 0
      ? accountsNeedingOauthIds
      : null;
  if (!ids && accountsNeedingOauth.length === 0) {
    return { reauthMobileOauthCount: 0, unsupportedCustomOauthCount: 0 };
  }

  const byId = new Map(accounts.map((acc) => [acc.id, acc]));
  let reauthMobileOauthCount = 0;
  let unsupportedCustomOauthCount = 0;

  if (ids) {
    for (const accountId of ids) {
      const matched = byId.get(accountId);
      if (!matched) {
        continue;
      }
      if (isMobileOAuthProviderId(matched.providerId)) {
        reauthMobileOauthCount += 1;
      } else {
        unsupportedCustomOauthCount += 1;
      }
    }
    return { reauthMobileOauthCount, unsupportedCustomOauthCount };
  }

  const byEmailLower = new Map(
    accounts.map((acc) => [acc.emailAddress.trim().toLowerCase(), acc]),
  );
  const byFormattedLabel = new Map(
    accounts.map((acc) => [
      `${acc.displayName} (${acc.emailAddress})`.trim().toLowerCase(),
      acc,
    ]),
  );
  // Core populates `accountsNeedingOauth` with `displayName` (when non-empty) or `emailAddress`.
  // Only use `displayName` matching when unambiguous (1:1) across local accounts.
  const displayNameCounts = new Map<string, number>();
  for (const acc of accounts) {
    const key = acc.displayName.trim().toLowerCase();
    if (key) {
      displayNameCounts.set(key, (displayNameCounts.get(key) ?? 0) + 1);
    }
  }
  const byDisplayNameLower = new Map(
    accounts
      .filter((acc) => {
        const key = acc.displayName.trim().toLowerCase();
        return Boolean(key) && displayNameCounts.get(key) === 1;
      })
      .map((acc) => [acc.displayName.trim().toLowerCase(), acc]),
  );
  for (const label of accountsNeedingOauth) {
    const normalized = label.trim().toLowerCase();
    const matched =
      byId.get(label) ??
      byEmailLower.get(normalized) ??
      byFormattedLabel.get(normalized) ??
      byDisplayNameLower.get(normalized);
    if (!matched) {
      continue;
    }
    if (isMobileOAuthProviderId(matched.providerId)) {
      reauthMobileOauthCount += 1;
    } else {
      unsupportedCustomOauthCount += 1;
    }
  }
  return { reauthMobileOauthCount, unsupportedCustomOauthCount };
}
