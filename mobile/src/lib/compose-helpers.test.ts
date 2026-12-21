import { describe, expect, test } from "bun:test";

import {
  allowedMailLinkUrl,
  buildSenderOptions,
  canAccountSend,
  dedupeRecipients,
  extractCurrentSignatureId,
  formatCollapsedRecipients,
  isDraftUntouchedOrBlank,
  isValidEmailAddress,
  mentionsAttachmentWithoutFiles,
  parseRecipientInput,
  recipientsSignatureKey,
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
    const imapAccount = {
      id: "acc-1",
      displayName: "Work",
      emailAddress: "me@work.com",
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const localAccount = {
      id: "acc-local",
      displayName: "Local",
      emailAddress: "local@localhost",
      backend: "local",
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];
    const pop3ReceiveOnly = {
      id: "acc-pop3",
      displayName: "POP3",
      emailAddress: "pop@example.com",
      backend: "pop3",
    } as unknown as Parameters<typeof buildSenderOptions>[0][number];

    expect(canAccountSend(imapAccount)).toBe(true);
    expect(canAccountSend(localAccount)).toBe(false);
    expect(canAccountSend(pop3ReceiveOnly)).toBe(false);

    const options = buildSenderOptions(
      [imapAccount, localAccount, pop3ReceiveOnly],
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
});
