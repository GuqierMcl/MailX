import { describe, expect, test } from "bun:test";

import {
  accountSupportsSending,
  allowedMailLinkUrl,
  buildSenderOptions,
  canAccountSend,
  classifyAttachmentQuotaTone,
  dedupeRecipients,
  ensureCidImagesPresentInHtml,
  extractCurrentSignatureId,
  extractUserAuthoredLeadHtml,
  formatCollapsedRecipients,
  formatRecipientEditableText,
  formatSignatureSingleLinePreview,
  isDraftUntouchedOrBlank,
  isValidEmailAddress,
  mentionsAttachmentWithoutFiles,
  mergeUserAuthoredLeadIntoSwitchedDraft,
  moveRecipientBetweenBuckets,
  parseRecipientInput,
  recipientsSignatureKey,
  signatureNeedsSourceMode,
  untouchedFingerprintPure,
} from "./compose-helpers";

describe("compose-helpers", () => {
  test("parses single, named, CJK, and multi-separated recipients", () => {
    expect(
      parseRecipientInput('张三 <zhang@example.com>, "Bob, Jr." <bob@test.org>; carol@demo.net'),
    ).toEqual([
      { name: "张三", address: "zhang@example.com" },
      { name: "Bob, Jr.", address: "bob@test.org" },
      { name: null, address: "carol@demo.net" },
    ]);

    expect(parseRecipientInput("alice@example.com，bob@example.com")).toEqual([
      { name: null, address: "alice@example.com" },
      { name: null, address: "bob@example.com" },
    ]);
  });

  test("dedupes recipients case-insensitively", () => {
    expect(
      dedupeRecipients([
        { name: "Alice", address: "Alice@Example.com" },
        { name: null, address: "alice@example.com" },
        { name: null, address: "bob@example.com" },
      ]),
    ).toEqual([
      { name: "Alice", address: "Alice@Example.com" },
      { name: null, address: "bob@example.com" },
    ]);
  });

  test("validates email addresses strictly", () => {
    expect(isValidEmailAddress("user.name+tag@sub.example.com")).toBe(true);
    expect(isValidEmailAddress("bad-address")).toBe(false);
    expect(isValidEmailAddress("user@localhost")).toBe(false);
    expect(isValidEmailAddress("user@@example.com")).toBe(false);
    expect(isValidEmailAddress("user name@example.com")).toBe(false);
    expect(isValidEmailAddress(".user@example.com")).toBe(false);
  });

  test("formats collapsed recipient summary in zh-CN and en", () => {
    const list = [
      { name: "张三", address: "zhang@example.com" },
      { name: "李四", address: "li@example.com" },
      { name: null, address: "wang@example.com" },
    ];
    expect(formatCollapsedRecipients([], "zh-CN")).toBe("");
    expect(formatCollapsedRecipients([list[0]], "zh-CN")).toBe("张三");
    expect(formatCollapsedRecipients(list, "zh-CN")).toBe("张三 等 3 人");
    expect(formatCollapsedRecipients(list, "en")).toBe("张三 & 2 more");
  });

  test("untouchedFingerprintPure ignores whitespace and signature blocks identically to core", () => {
    const base = untouchedFingerprintPure("Subject", "<p>Hello world</p>", 0);
    expect(
      untouchedFingerprintPure(
        " Subject ",
        "<p>Hello&nbsp;world</p>\n<p></p>",
        0,
      ),
    ).toBe(base);
    expect(
      untouchedFingerprintPure(
        "Subject",
        '<p>Hello world</p><div data-mailx-signature="sig-1"><p>Best,<div>Alice</div></p></div>',
        0,
      ),
    ).toBe(base);
    expect(
      untouchedFingerprintPure("Subject", "<p>Hello world!</p>", 0) !== base,
    ).toBe(true);
    expect(
      untouchedFingerprintPure(
        "Subject",
        '<p>Hello world<img src="cid:a@b"></p>',
        0,
      ) !== base,
    ).toBe(true);
  });

  test("detects untouched/blank drafts for new and reply flows", () => {
    const sigHtml =
      '<p></p><div data-mailx-signature="sig-1"><p>Sent from MailX</p></div>';
    const fp = untouchedFingerprintPure("", sigHtml, 0);

    expect(
      isDraftUntouchedOrBlank({
        kind: "new",
        subject: "",
        bodyHtml: sigHtml,
        to: [],
        cc: [],
        bcc: [],
        attachments: [],
        untouchedFingerprint: fp,
      }),
    ).toBe(true);

    // Adding a recipient makes it modified
    expect(
      isDraftUntouchedOrBlank({
        kind: "new",
        subject: "",
        bodyHtml: sigHtml,
        to: [{ name: null, address: "alice@example.com" }],
        cc: [],
        bcc: [],
        attachments: [],
        untouchedFingerprint: fp,
      }),
    ).toBe(false);

    // Untouched reply with unchanged initial recipients is considered untouched
    const replyHtml = "<p></p><blockquote><p>Original</p></blockquote>";
    const replyFp = untouchedFingerprintPure("Re: Hi", replyHtml, 0);
    const to = [{ name: "Bob", address: "bob@example.com" }];
    const initialKey = recipientsSignatureKey(to, [], []);

    expect(
      isDraftUntouchedOrBlank(
        {
          kind: "reply",
          subject: "Re: Hi",
          bodyHtml: replyHtml,
          to,
          cc: [],
          bcc: [],
          attachments: [],
          untouchedFingerprint: replyFp,
        },
        initialKey,
      ),
    ).toBe(true);

    // Typing a word in the reply makes it modified
    expect(
      isDraftUntouchedOrBlank(
        {
          kind: "reply",
          subject: "Re: Hi",
          bodyHtml: "<p>Sure!</p><blockquote><p>Original</p></blockquote>",
          to,
          cc: [],
          bcc: [],
          attachments: [],
          untouchedFingerprint: replyFp,
        },
        initialKey,
      ),
    ).toBe(false);
  });

  test("detects forgotten attachments only in user-authored body outside quotes and signatures", () => {
    expect(
      mentionsAttachmentWithoutFiles("<p>请查收附件中的报告。</p>", 0),
    ).toBe(true);
    expect(
      mentionsAttachmentWithoutFiles("<p>Please see attached report.</p>", 0),
    ).toBe(true);
    expect(
      mentionsAttachmentWithoutFiles("<p>Please see attached report.</p>", 1),
    ).toBe(false);

    // Quoted reply mentioning attachments must NOT trigger false positive
    expect(
      mentionsAttachmentWithoutFiles(
        "<p>收到，谢谢！</p><blockquote><p>Please see attached file.</p></blockquote>",
        0,
      ),
    ).toBe(false);

    // Forwarded body mentioning attachments must NOT trigger false positive
    expect(
      mentionsAttachmentWithoutFiles(
        "<p>转给你看一下。</p><p>---------- Forwarded message ----------</p><p>见附件</p>",
        0,
      ),
    ).toBe(false);

    // Signature mentioning attachments must NOT trigger false positive
    expect(
      mentionsAttachmentWithoutFiles(
        '<p>Hello!</p><div data-mailx-signature="sig-1"><p>See attached disclaimer</p></div>',
        0,
      ),
    ).toBe(false);
  });

  test("validates allowedMailLinkUrl and extracts signature ID", () => {
    expect(allowedMailLinkUrl("https://mailxapp.com/docs")).toBe(true);
    expect(allowedMailLinkUrl("mailto:team@mailxapp.com")).toBe(true);
    expect(allowedMailLinkUrl("javascript:alert(1)")).toBe(false);
    expect(allowedMailLinkUrl("data:text/html,hi")).toBe(false);
    expect(
      extractCurrentSignatureId('<p>Hi</p><div data-mailx-signature="sig-42"><p>Sig</p></div>'),
    ).toBe("sig-42");
    expect(extractCurrentSignatureId("<p>Hi</p>")).toBeNull();
  });

  test("builds sender options filtering non-sendable accounts and hidden aliases", () => {
    const trustedRoute = { kind: "inherit" } as const;
    const imapAccount = {
      id: "acc-1",
      displayName: "Work",
      emailAddress: "me@work.com",
      providerId: null,
      route: trustedRoute,
      authentication: {
        kind: "password",
        mode: "shared",
        imap: { id: "1", generation: 1, passwordConfigured: true, trust: "trusted" },
        smtp: { id: "2", generation: 1, passwordConfigured: true, trust: "trusted" },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const localAccount = {
      id: "acc-local",
      displayName: "Local",
      emailAddress: "local@localhost",
      providerId: null,
      backend: "local",
      route: trustedRoute,
      authentication: { kind: "local" },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const pop3ReceiveOnly = {
      id: "acc-pop3",
      displayName: "POP3",
      emailAddress: "pop@example.com",
      providerId: null,
      backend: "pop3",
      route: trustedRoute,
      authentication: {
        kind: "pop3",
        pop3: { id: "1", generation: 1, credentialConfigured: true, trust: "trusted" },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const pop3WithSmtp = {
      ...pop3ReceiveOnly,
      id: "acc-pop3-smtp",
      smtp: { host: "smtp.example.com", port: 465, tls: "implicit", username: "u" },
      authentication: {
        kind: "pop3",
        pop3: { id: "1", generation: 1, credentialConfigured: true, trust: "trusted" },
        smtp: { id: "2", generation: 1, credentialConfigured: true, trust: "trusted" },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const missingPasswordAccount = {
      ...imapAccount,
      id: "acc-missing-pw",
      authentication: {
        kind: "password",
        mode: "shared",
        imap: { id: "1", generation: 1, passwordConfigured: false, trust: "trusted" },
        smtp: { id: "2", generation: 1, passwordConfigured: false, trust: "trusted" },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const unconfirmedSecurityAccount = {
      ...imapAccount,
      id: "acc-unconfirmed",
      authentication: {
        kind: "password",
        mode: "shared",
        imap: { id: "1", generation: 1, passwordConfigured: true, trust: "trusted" },
        smtp: { id: "2", generation: 1, passwordConfigured: true, trust: "needsConfirmation" },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const proxyMissingPasswordAccount = {
      ...imapAccount,
      id: "acc-proxy-missing",
      route: {
        kind: "custom",
        proxyKind: "socks5",
        host: "127.0.0.1",
        port: 1080,
        dns: "proxy",
        imageProxyDns: false,
        authentication: {
          username: "u",
          passwordConfigured: false,
          trust: "trusted",
        },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const msConnectedOAuth = {
      id: "acc-ms-ok",
      displayName: "Outlook",
      emailAddress: "me@outlook.com",
      providerId: "microsoft-personal",
      backend: "graph",
      route: trustedRoute,
      authentication: {
        kind: "oauth2",
        state: "connected",
        configuration: { providerId: "microsoft-personal" },
        imap: { id: "1", generation: 1, credentialConfigured: true, trust: "trusted" },
        smtp: { id: "2", generation: 1, credentialConfigured: true, trust: "trusted" },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const msNeedsReauthOAuth = {
      ...msConnectedOAuth,
      id: "acc-ms-reauth",
      authentication: {
        ...msConnectedOAuth.authentication,
        state: "needsReauthorization",
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const syncedGmailCustomOAuth = {
      id: "acc-gmail-custom",
      displayName: "Gmail OAuth",
      emailAddress: "me@gmail.com",
      providerId: "gmail",
      route: trustedRoute,
      authentication: {
        kind: "oauth2",
        state: "connected",
        configuration: { providerId: "gmail" },
        imap: { id: "1", generation: 1, credentialConfigured: true, trust: "trusted" },
        smtp: { id: "2", generation: 1, credentialConfigured: true, trust: "trusted" },
      },
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];

    expect(canAccountSend(imapAccount)).toBe(true);
    expect(canAccountSend(localAccount)).toBe(false);
    expect(canAccountSend(pop3ReceiveOnly)).toBe(false);
    expect(canAccountSend(pop3WithSmtp)).toBe(true);
    expect(canAccountSend(missingPasswordAccount)).toBe(false);
    expect(canAccountSend(unconfirmedSecurityAccount)).toBe(false);
    expect(canAccountSend(proxyMissingPasswordAccount)).toBe(false);
    expect(canAccountSend(msConnectedOAuth)).toBe(true);
    expect(canAccountSend(msNeedsReauthOAuth)).toBe(false);
    expect(canAccountSend(syncedGmailCustomOAuth)).toBe(false);

    expect(accountSupportsSending(missingPasswordAccount)).toBe(true);
    expect(accountSupportsSending(msNeedsReauthOAuth)).toBe(true);
    expect(accountSupportsSending(syncedGmailCustomOAuth)).toBe(false);
    expect(accountSupportsSending(localAccount)).toBe(false);
    expect(accountSupportsSending(pop3ReceiveOnly)).toBe(false);

    const options = buildSenderOptions(
      [
        imapAccount,
        localAccount,
        pop3ReceiveOnly,
        missingPasswordAccount,
        msNeedsReauthOAuth,
        syncedGmailCustomOAuth,
      ],
      [
        {
          id: null,
          accountId: "acc-1",
          address: "me@work.com",
          senderName: "Me",
          isWildcard: false,
          hidden: false,
        } as unknown as Parameters<typeof buildSenderOptions>[1][number],
        {
          id: "alias-1",
          accountId: "acc-1",
          address: "sales@work.com",
          senderName: "Sales",
          isWildcard: false,
          hidden: false,
        } as unknown as Parameters<typeof buildSenderOptions>[1][number],
        {
          id: "alias-hidden",
          accountId: "acc-1",
          address: "old@work.com",
          senderName: "Old",
          isWildcard: false,
          hidden: true,
        } as unknown as Parameters<typeof buildSenderOptions>[1][number],
      ],
    );
    expect(options.length).toBe(2);
    expect(options[0].senderAddress).toBeNull();
    expect(options[1].senderAddress).toBe("sales@work.com");
  });

  test("handles out-of-range numeric HTML entities without throwing", () => {
    const fp = untouchedFingerprintPure(
      "Hi",
      "<p>Test &#9999999; &#x110000; &#xD800; ok</p>",
      0,
    );
    expect(fp.length).toBe(16);
    expect(
      mentionsAttachmentWithoutFiles("<p>&#9999999; see attached</p>", 0),
    ).toBe(true);
  });

  test("detects when signatures need HTML source mode and formats preview", () => {
    expect(
      signatureNeedsSourceMode({
        editorMode: "visual",
        bodyHtml: "<p>Best regards,</p><p>Alice</p>",
        images: [],
      }),
    ).toBe(false);
    expect(
      signatureNeedsSourceMode({
        editorMode: "source",
        bodyHtml: "<p>Simple</p>",
        images: [],
      }),
    ).toBe(true);
    expect(
      signatureNeedsSourceMode({
        editorMode: "visual",
        bodyHtml: "<p>Best, <strong>Alice</strong></p>",
        images: [],
      }),
    ).toBe(true);
    expect(
      signatureNeedsSourceMode({
        editorMode: "visual",
        bodyHtml: "<p>Logo</p>",
        images: [
          {
            id: "img-1",
            contentId: "logo@mailx",
            fileName: "logo.png",
            mediaType: "image/png",
            size: 1200,
          },
        ],
      }),
    ).toBe(true);

    expect(
      formatSignatureSingleLinePreview(
        { bodyText: "Best,\n\n  Alice  ", images: [] },
        "[Image signature]",
      ),
    ).toBe("Best, Alice");
    expect(
      formatSignatureSingleLinePreview(
        {
          bodyText: "   ",
          images: [
            {
              id: "img-1",
              contentId: "logo@mailx",
              fileName: "logo.png",
              mediaType: "image/png",
              size: 1200,
            },
          ],
        },
        "[Image signature]",
      ),
    ).toBe("[Image signature]");
  });

  test("preserves user-authored lead HTML when switching reply, replyAll, and forward", () => {
    const untouchedReply =
      '<p></p><div data-mailx-signature="sig-1"><p>Best</p></div><p>On 2026-01-01, Bob wrote:</p><blockquote><p>Hi</p></blockquote>';
    const freshForward =
      '<p></p><div data-mailx-signature="sig-1"><p>Best</p></div><p>---------- Forwarded message ----------</p><p>Hi</p>';

    // Untouched reply preserves fresh forward verbatim
    expect(extractUserAuthoredLeadHtml(untouchedReply, "reply")).toBe("");
    expect(
      mergeUserAuthoredLeadIntoSwitchedDraft(
        untouchedReply,
        "reply",
        freshForward,
      ),
    ).toBe(freshForward);

    // Authored reply carries user paragraphs into forward
    const authoredReply =
      '<p>Hi team,</p><p>Please review.</p><div data-mailx-signature="sig-1"><p>Best</p></div><p>On 2026-01-01, Bob wrote:</p><blockquote><p>Hi</p></blockquote>';
    expect(extractUserAuthoredLeadHtml(authoredReply, "reply")).toBe(
      "<p>Hi team,</p><p>Please review.</p>",
    );
    expect(
      mergeUserAuthoredLeadIntoSwitchedDraft(
        authoredReply,
        "replyAll",
        freshForward,
      ),
    ).toBe(
      '<p>Hi team,</p><p>Please review.</p><p><br></p><div data-mailx-signature="sig-1"><p>Best</p></div><p>---------- Forwarded message ----------</p><p>Hi</p>',
    );

    // Authored forward carries user paragraphs back into reply
    const authoredForward =
      "<p>FYI below</p><p><br></p><p>---------- 转发的邮件 ----------</p><p>原始正文</p>";
    expect(extractUserAuthoredLeadHtml(authoredForward, "forward")).toBe(
      "<p>FYI below</p>",
    );
  });

  test("moves recipients across To/Cc/Bcc buckets and formats editable text", () => {
    const initial = {
      to: [
        { name: "Alice", address: "alice@example.com" },
        { name: null, address: "bob@example.com" },
      ],
      cc: [{ name: "Carol", address: "carol@example.com" }],
      bcc: [],
    };
    const moved = moveRecipientBetweenBuckets(initial, "to", 0, "cc");
    expect(moved).toEqual({
      to: [{ name: null, address: "bob@example.com" }],
      cc: [
        { name: "Carol", address: "carol@example.com" },
        { name: "Alice", address: "alice@example.com" },
      ],
      bcc: [],
    });

    expect(
      formatRecipientEditableText({
        name: "Alice",
        address: "alice@example.com",
      }),
    ).toBe("Alice <alice@example.com>");
    expect(
      formatRecipientEditableText({ name: null, address: "bob@example.com" }),
    ).toBe("bob@example.com");
  });

  test("classifies attachment quota warning and over-limit tones", () => {
    expect(classifyAttachmentQuotaTone(100, 1000)).toBe("normal");
    expect(classifyAttachmentQuotaTone(800, 1000)).toBe("warning");
    expect(classifyAttachmentQuotaTone(1001, 1000)).toBe("destructive");
    expect(classifyAttachmentQuotaTone(500, 0)).toBe("normal");
  });

  test("ensures newly added cid inline images are referenced before signature or quote", () => {
    const withSig =
      '<p>Hello</p><div data-mailx-signature="sig-1"><p>Best</p></div>';
    expect(
      ensureCidImagesPresentInHtml(withSig, [
        { contentId: "img1@mailx", fileName: 'a"b.png' },
      ]),
    ).toBe(
      '<p>Hello</p><p><img src="cid:img1@mailx" alt="a&quot;b.png"></p><div data-mailx-signature="sig-1"><p>Best</p></div>',
    );

    const alreadyPresent = '<p>Hi <img src="cid:img1@mailx" alt="pic.png"></p>';
    expect(
      ensureCidImagesPresentInHtml(alreadyPresent, [
        { contentId: "img1@mailx", fileName: "pic.png" },
      ]),
    ).toBe(alreadyPresent);

    expect(
      ensureCidImagesPresentInHtml("<p></p>", [
        { contentId: "img2@mailx", fileName: null },
      ]),
    ).toBe('<p><img src="cid:img2@mailx"></p>');
  });
});
