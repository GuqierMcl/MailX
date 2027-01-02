import { describe, expect, test } from "bun:test";
import type { Account } from "@mailx/generated/accounts";

import {
  activeBackendEndpointUrl,
  backendSummaryToKeepInput,
  backendUsesHttpUrl,
  buildBackendConfigInput,
  classifyAccountAttention,
  classifyAccountsNeedingOauth,
  createBackendFormFromSummary,
  formatBackendShortSummary,
  formatRecoveryKeyDocument,
  isOfficialManagedSyncUrl,
  isSameCredentialScope,
  normalizeRecoveryKeyInput,
  parseRecoveryKeyWords,
} from "./e2ee-sync-helpers";

describe("e2ee-sync-helpers", () => {
  test("detects official managed URLs vs self-hosted endpoints", () => {
    expect(isOfficialManagedSyncUrl("githubGist", "")).toBe(true);
    expect(
      isOfficialManagedSyncUrl("githubGist", "https://api.github.com"),
    ).toBe(true);
    expect(
      isOfficialManagedSyncUrl("githubGist", "http://api.github.com."),
    ).toBe(true);
    expect(
      isOfficialManagedSyncUrl("gitlab", "https://GITLAB.COM.:443/"),
    ).toBe(true);
    expect(
      isOfficialManagedSyncUrl("gitee", "http://gitee.com.."),
    ).toBe(true);
    expect(
      isOfficialManagedSyncUrl("githubGist", "https://git.corp.local/api/v3"),
    ).toBe(false);
    expect(isOfficialManagedSyncUrl("gitlab", "https://gitlab.com")).toBe(true);
    expect(isOfficialManagedSyncUrl("cnb", "https://cnb.cool")).toBe(true);
    expect(
      isOfficialManagedSyncUrl("webdav", "https://dav.example.com/mailx"),
    ).toBe(false);
    expect(
      isOfficialManagedSyncUrl("s3", "https://s3.amazonaws.com"),
    ).toBe(false);

    // Full URL pasted in repoSlug is inspected when repoServerUrl is empty
    const selfHostedGitlab = createBackendFormFromSummary(null, "gitlab");
    selfHostedGitlab.repoSlug = "http://git.internal.local:8080/alice/mailx-sync";
    expect(activeBackendEndpointUrl(selfHostedGitlab)).toBe(
      "http://git.internal.local:8080",
    );
    expect(
      isOfficialManagedSyncUrl(
        "gitlab",
        activeBackendEndpointUrl(selfHostedGitlab),
      ),
    ).toBe(false);
  });

  test("enforces explicit insecure HTTP confirmation and strips dangerous flags on official hosts", () => {
    const form = createBackendFormFromSummary(null, "webdav");
    form.webdavUrl = "http://nas.local:5005/dav";
    form.webdavUsername = "alice";
    form.webdavPassword = "secret";
    form.webdavPasswordDirty = true;

    // Must fail until user explicitly flips allowInsecureHttp
    expect(buildBackendConfigInput(form, false)).toEqual({
      ok: false,
      errorKey: "insecureHttpConfirmRequired",
    });

    form.allowInsecureHttp = true;
    const built = buildBackendConfigInput(form, false);
    expect(built.ok).toBe(true);
    if (built.ok && built.input.kind === "webdav") {
      expect(built.input.allowInsecureHttp).toBe(true);
      expect(built.input.password).toEqual({
        action: "replace",
        value: "secret",
      });
    }

    // Official GitLab host strips allowInsecureHttp and trustedCertificate even if set in state
    const gitlabForm = createBackendFormFromSummary(null, "gitlab");
    gitlabForm.repoServerUrl = "https://gitlab.com";
    gitlabForm.repoSlug = "alice/mailx-sync";
    gitlabForm.repoToken = "glpat-xxx";
    gitlabForm.repoTokenDirty = true;
    gitlabForm.allowInsecureHttp = true;
    gitlabForm.trustedCert = "a".repeat(64);
    const gitlabBuilt = buildBackendConfigInput(gitlabForm, false);
    expect(gitlabBuilt.ok).toBe(true);
    if (gitlabBuilt.ok) {
      expect(gitlabBuilt.input.allowInsecureHttp).toBe(false);
      expect(gitlabBuilt.input.trustedCertificate).toBeNull();
    }

    // HTTP on official host (even with trailing dot) is explicitly rejected
    const officialHttpForm = createBackendFormFromSummary(null, "githubGist");
    officialHttpForm.gistApiUrl = "http://api.github.com.";
    officialHttpForm.gistToken = "ghp_xxx";
    officialHttpForm.gistTokenDirty = true;
    officialHttpForm.allowInsecureHttp = true;
    expect(buildBackendConfigInput(officialHttpForm, false)).toEqual({
      ok: false,
      errorKey: "officialHostRequiresHttps",
    });

    // Mutually exclusive: HTTP clears trustedCertificate instead of sending both
    form.trustedCert = "b".repeat(64);
    const httpWithCert = buildBackendConfigInput(form, false);
    expect(httpWithCert.ok).toBe(true);
    if (httpWithCert.ok) {
      expect(httpWithCert.input.allowInsecureHttp).toBe(true);
      expect(httpWithCert.input.trustedCertificate).toBeNull();
    }

    expect(backendUsesHttpUrl("webdav", "http://192.168.1.10/dav")).toBe(true);
    expect(backendUsesHttpUrl("webdav", "https://dav.example.com")).toBe(false);
  });

  test("validates certificate fingerprint format, S3 optional region, keep helper, and credential scope", () => {
    const form = createBackendFormFromSummary(null, "webdav");
    form.webdavUrl = "https://dav.local";
    form.trustedCert = "not-a-valid-sha256";
    expect(buildBackendConfigInput(form, true)).toEqual({
      ok: false,
      errorKey: "invalidCertFingerprint",
    });

    form.trustedCert = "A".repeat(64);
    const built = buildBackendConfigInput(form, true);
    expect(built.ok).toBe(true);
    if (built.ok) {
      expect(built.input.trustedCertificate).toBe("a".repeat(64));
    }

    // S3 requires endpoint, bucket, accessKeyId, while allowing empty region (defaults to us-east-1 in core)
    const s3Form = createBackendFormFromSummary(null, "s3");
    expect(buildBackendConfigInput(s3Form, false)).toEqual({
      ok: false,
      errorKey: "s3FieldsRequired",
    });
    s3Form.s3Endpoint = "https://r2.example.com";
    s3Form.s3Bucket = "mailx-sync";
    s3Form.s3AccessKeyId = "ak-123";
    s3Form.s3SecretAccessKey = "sk-456";
    s3Form.s3SecretDirty = true;
    const s3Built = buildBackendConfigInput(s3Form, false);
    expect(s3Built.ok).toBe(true);

    // backendSummaryToKeepInput preserves empty-region S3 unconditionally without wiping backend
    const s3Summary = {
      kind: "s3" as const,
      endpoint: "https://r2.example.com",
      region: "",
      bucket: "mailx-sync",
      prefix: "mailx",
      accessKeyId: "ak-123",
      credentialConfigured: false,
      pathStyle: true,
      allowInsecureHttp: false,
      trustedCertificate: null,
    };
    const keepInput = backendSummaryToKeepInput(s3Summary);
    expect(keepInput.kind).toBe("s3");
    if (keepInput.kind === "s3") {
      expect(keepInput.secretAccessKey).toEqual({ action: "keep" });
    }

    // isSameCredentialScope detects endpoint/username changes
    const webdavSummary = {
      kind: "webdav" as const,
      url: "https://dav.example.com/dav/",
      remotePath: "mailx/mailx-sync.v1.json",
      username: "alice",
      credentialConfigured: true,
      allowInsecureHttp: false,
      trustedCertificate: null,
    };
    const hydrated = createBackendFormFromSummary(webdavSummary);
    expect(isSameCredentialScope(webdavSummary, hydrated)).toBe(true);
    expect(
      isSameCredentialScope(webdavSummary, { ...hydrated, webdavUsername: "bob" }),
    ).toBe(false);
  });

  test("formats backend short summary cleanly", () => {
    expect(formatBackendShortSummary(null)).toBe("");
    expect(
      formatBackendShortSummary({
        kind: "webdav",
        url: "https://dav.jianguoyun.com/dav/",
        remotePath: "mailx/mailx-sync.v1.json",
        username: "u",
        credentialConfigured: true,
        allowInsecureHttp: false,
        trustedCertificate: null,
      }),
    ).toBe("WebDAV · dav.jianguoyun.com");
    expect(
      formatBackendShortSummary({
        kind: "s3",
        endpoint: "https://r2.example.com",
        region: "auto",
        bucket: "mailx-vault",
        prefix: "mailx",
        accessKeyId: "ak",
        credentialConfigured: true,
        pathStyle: true,
        allowInsecureHttp: false,
        trustedCertificate: null,
      }),
    ).toBe("S3 · mailx-vault");
  });

  test("normalizes pasted 24-word recovery phrases with numbers, newlines, and extra spaces", () => {
    const pasted = "1. Abandon\n2. ABILITY,  3) able\t4: about";
    expect(parseRecoveryKeyWords(pasted)).toEqual([
      "abandon",
      "ability",
      "able",
      "about",
    ]);
    expect(normalizeRecoveryKeyInput(pasted)).toBe(
      "abandon ability able about",
    );

    const doc = formatRecoveryKeyDocument(["abandon", "ability"]);
    expect(doc.includes("abandon ability")).toBe(true);
    expect(doc.includes("MailX")).toBe(true);
  });

  test("classifies synced account attention states accurately", () => {
    const base = {
      id: "acc-1",
      revision: 1,
      displayName: "Work",
      color: null,
      senderName: null,
      useProviderIcon: true,
      syncWindow: null,
      syncInterval: null,
      offlineWindow: null,
      emailAddress: "a@example.com",
      providerId: null,
      mailboxSourceId: "src-1",
      route: { kind: "inherit" as const },
      routeRevision: 1,
      defaultRouteRevision: 1,
      connectionStatus: "unverified" as const,
      createdAt: "2026-01-01T00:00:00Z",
      updatedAt: "2026-01-01T00:00:00Z",
    };

    const missingPw = {
      ...base,
      imap: { host: "imap.example.com", port: 993, tls: "implicit", username: "a" },
      smtp: { host: "smtp.example.com", port: 465, tls: "implicit", username: "a" },
      authentication: {
        kind: "password",
        mode: "shared",
        imap: { id: "1", generation: 1, passwordConfigured: false, trust: "trusted" },
        smtp: { id: "2", generation: 1, passwordConfigured: false, trust: "trusted" },
      },
    } as unknown as Account;
    expect(classifyAccountAttention(missingPw)).toEqual({
      kind: "missingPassword",
      protocolBadge: null,
    });

    const needsConfirm = {
      ...missingPw,
      authentication: {
        kind: "password",
        mode: "shared",
        imap: {
          id: "1",
          generation: 1,
          passwordConfigured: true,
          trust: "needsConfirmation",
        },
        smtp: {
          id: "2",
          generation: 1,
          passwordConfigured: true,
          trust: "trusted",
        },
      },
    } as unknown as Account;
    expect(classifyAccountAttention(needsConfirm)).toEqual({
      kind: "needsSecurityConfirm",
      protocolBadge: null,
    });

    const oauthReauth = {
      ...base,
      imap: { host: "imap.gmail.com", port: 993, tls: "implicit", username: "a" },
      smtp: { host: "smtp.gmail.com", port: 465, tls: "implicit", username: "a" },
      authentication: {
        kind: "oauth2",
        state: "needsReauthorization",
        configuration: {
          providerId: "gmail",
          issuer: "https://accounts.google.com",
          clientRegistrationId: "c1",
          authorizationSubject: null,
          targetMailboxResource: null,
        },
        imap: { id: "1", generation: 1, credentialConfigured: false, trust: "trusted" },
        smtp: { id: "2", generation: 1, credentialConfigured: false, trust: "trusted" },
      },
    } as unknown as Account;
    expect(classifyAccountAttention(oauthReauth)).toEqual({
      kind: "unsupportedMobileOauth",
      protocolBadge: "OAuth",
    });

    const ewsAccount = {
      ...base,
      backend: "ews",
      ews: { url: "https://mail.corp.com/EWS/Exchange.asmx", username: "a" },
      authentication: {
        kind: "ewsNtlm",
        credential: { id: "1", generation: 1, passwordConfigured: true, trust: "trusted" },
      },
    } as unknown as Account;
    expect(classifyAccountAttention(ewsAccount)).toEqual({
      kind: "desktopProtocol",
      protocolBadge: "EWS",
    });

    const proxyNeedsConfirm = {
      ...missingPw,
      authentication: {
        kind: "password",
        mode: "shared",
        imap: { id: "1", generation: 1, passwordConfigured: true, trust: "trusted" },
        smtp: { id: "2", generation: 1, passwordConfigured: true, trust: "trusted" },
      },
      route: {
        kind: "custom",
        proxyKind: "socks5",
        host: "127.0.0.1",
        port: 1080,
        dns: "proxy",
        imageProxyDns: false,
        authentication: {
          username: "u",
          passwordConfigured: true,
          trust: "needsConfirmation",
        },
      },
    } as unknown as Account;
    expect(classifyAccountAttention(proxyNeedsConfirm)).toEqual({
      kind: "needsSecurityConfirm",
      protocolBadge: null,
    });

    const graphConnected = {
      ...base,
      providerId: "microsoft-personal",
      backend: "graph",
      authentication: {
        kind: "oauth2",
        state: "connected",
        configuration: {
          providerId: "microsoft-personal",
          issuer: "https://login.microsoftonline.com/consumers/v2.0",
          clientRegistrationId: "ms-graph",
          authorizationSubject: "sub-1",
          targetMailboxResource: null,
        },
        imap: { id: "1", generation: 1, credentialConfigured: true, trust: "trusted" },
        smtp: { id: "2", generation: 1, credentialConfigured: true, trust: "trusted" },
      },
    } as unknown as Account;
    expect(classifyAccountAttention(graphConnected)).toEqual({
      kind: "ok",
      protocolBadge: "Graph",
    });

    const graphNeedsReauth = {
      ...graphConnected,
      authentication: {
        ...graphConnected.authentication,
        state: "needsReauthorization",
      },
    } as unknown as Account;
    expect(classifyAccountAttention(graphNeedsReauth)).toEqual({
      kind: "oauthReauth",
      protocolBadge: "Graph",
    });
  });

  test("classifies accounts needing OAuth by account ID with display-label fallback", () => {
    const accounts = [
      {
        id: "acc-ms",
        providerId: "microsoft-personal",
        emailAddress: "alice@outlook.com",
        displayName: "Personal",
      },
      {
        id: "acc-gmail",
        providerId: "gmail",
        emailAddress: "alice@gmail.com",
        displayName: "Work",
      },
    ];

    expect(
      classifyAccountsNeedingOauth(
        accounts,
        ["Personal (alice@outlook.com)", "Work (alice@gmail.com)"],
        ["acc-ms", "acc-gmail"],
      ),
    ).toEqual({
      reauthMobileOauthCount: 1,
      unsupportedCustomOauthCount: 1,
    });

    // Legacy fallback when accountsNeedingOauthIds is omitted or empty (matches displayName, email, or formatted label)
    expect(
      classifyAccountsNeedingOauth(
        accounts,
        ["Personal", "Work"],
        [],
      ),
    ).toEqual({
      reauthMobileOauthCount: 1,
      unsupportedCustomOauthCount: 1,
    });

    expect(
      classifyAccountsNeedingOauth(
        accounts,
        ["Personal (alice@outlook.com)", "alice@gmail.com"],
        [],
      ),
    ).toEqual({
      reauthMobileOauthCount: 1,
      unsupportedCustomOauthCount: 1,
    });

    // Empty lists produce zero counts
    expect(classifyAccountsNeedingOauth(accounts, [], [])).toEqual({
      reauthMobileOauthCount: 0,
      unsupportedCustomOauthCount: 0,
    });

    // Unmatched account IDs and stale legacy labels are ignored instead of
    // falsely reporting synced Microsoft accounts.
    expect(
      classifyAccountsNeedingOauth(
        accounts,
        ["Unknown", "stale@example.com"],
        ["acc-missing", "acc-stale"],
      ),
    ).toEqual({
      reauthMobileOauthCount: 0,
      unsupportedCustomOauthCount: 0,
    });

    expect(
      classifyAccountsNeedingOauth(
        accounts,
        ["Personal", "Unknown", "Work"],
        ["acc-ms", "acc-missing", "acc-gmail"],
      ),
    ).toEqual({
      reauthMobileOauthCount: 1,
      unsupportedCustomOauthCount: 1,
    });

    expect(
      classifyAccountsNeedingOauth(
        accounts,
        ["Outlook", "missing@example.com", ""],
        [],
      ),
    ).toEqual({
      reauthMobileOauthCount: 0,
      unsupportedCustomOauthCount: 0,
    });
  });
});
