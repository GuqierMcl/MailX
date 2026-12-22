import type {
  Account,
  DraftAttachmentSummary,
  DraftKind,
  MailAddress,
  SenderIdentity,
} from "@mailx/generated/accounts";

const FINGERPRINT_IGNORED = /[\s\u0085\u200b\ufeff]/gu;

const EMAIL_LOCAL_RE = /^[a-zA-Z0-9.!#$%&'*+/=?^_`{|}~-]+$/;
const EMAIL_DOMAIN_RE =
  /^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)+$/;

const FORWARD_DIVIDER_RE =
  /(?:-{5,}\s*(?:Forwarded message|Original Message|转发的邮件|原始邮件)|Begin forwarded message)/i;

const ATTACHMENT_MENTION_RE =
  /(随信附上|附上|见附件|详见附件|请查收附件|附件如下|附件中|如附件|\bsee attached\b|\bfind attached\b|\battached (?:is|are|file|files|document|pdf|report|herewith)\b|\bi(?:'ve| have) attached\b|\battachment(?:s)? (?:is|are|below|included)\b)/i;

export interface SenderOption {
  key: string;
  accountId: string;
  /** `null` represents the account's primary address. */
  senderAddress: string | null;
  address: string;
  displayLabel: string;
  accountName: string;
}

export function isValidEmailAddress(address: string): boolean {
  const trimmed = address.trim();
  if (!trimmed || trimmed.length > 320 || /[\s<>]/.test(trimmed)) {
    return false;
  }
  const at = trimmed.indexOf("@");
  if (at <= 0 || at !== trimmed.lastIndexOf("@")) {
    return false;
  }
  const local = trimmed.slice(0, at);
  const domain = trimmed.slice(at + 1);
  if (local.length > 64 || local.startsWith(".") || local.endsWith(".") || local.includes("..")) {
    return false;
  }
  return EMAIL_LOCAL_RE.test(local) && EMAIL_DOMAIN_RE.test(domain);
}

/**
 * Splits a recipient string on commas, semicolons, or newlines outside quotes/angle brackets,
 * parsing `"Display Name <user@example.com>"` and bare `"user@example.com"` forms.
 */
export function parseRecipientInput(raw: string): MailAddress[] {
  const parts: string[] = [];
  let current = "";
  let inQuotes = false;
  let angleDepth = 0;

  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    if (ch === '"' && raw[i - 1] !== "\\") {
      inQuotes = !inQuotes;
      current += ch;
      continue;
    }
    if (!inQuotes) {
      if (ch === "<") angleDepth += 1;
      else if (ch === ">" && angleDepth > 0) angleDepth -= 1;
      else if (angleDepth === 0 && (ch === "," || ch === ";" || ch === "，" || ch === "；" || ch === "\n" || ch === "\r")) {
        if (current.trim()) parts.push(current.trim());
        current = "";
        continue;
      }
    }
    current += ch;
  }
  if (current.trim()) {
    parts.push(current.trim());
  }

  const results: MailAddress[] = [];
  for (const part of parts) {
    const angleMatch = /^(.*?)<([^<>]+)>$/.exec(part);
    if (angleMatch) {
      const rawName = angleMatch[1].trim().replace(/^["']|["']$/g, "").trim();
      const address = angleMatch[2].trim();
      if (address) {
        results.push({ name: rawName || null, address });
      }
      continue;
    }
    const bare = part.replace(/^["']|["']$/g, "").trim();
    if (bare) {
      results.push({ name: null, address: bare });
    }
  }
  return results;
}

export function dedupeRecipients(list: MailAddress[]): MailAddress[] {
  const seen = new Set<string>();
  const out: MailAddress[] = [];
  for (const item of list) {
    const key = item.address.trim().toLowerCase();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    out.push({
      name: item.name?.trim() ? item.name.trim() : null,
      address: item.address.trim(),
    });
  }
  return out;
}

export function formatRecipientChip(addr: MailAddress): string {
  return addr.name?.trim() || addr.address;
}

export function formatCollapsedRecipients(
  list: MailAddress[],
  locale: "zh-CN" | "en",
): string {
  if (list.length === 0) return "";
  const first = formatRecipientChip(list[0]);
  if (list.length === 1) return first;
  if (locale === "zh-CN") {
    return `${first} 等 ${list.length} 人`;
  }
  return `${first} & ${list.length - 1} more`;
}

export function recipientsSignatureKey(
  to: MailAddress[],
  cc: MailAddress[],
  bcc: MailAddress[],
): string {
  const norm = (items: MailAddress[]) =>
    items
      .map((item) => item.address.trim().toLowerCase())
      .filter(Boolean)
      .join(",");
  return `${norm(to)}|${norm(cc)}|${norm(bcc)}`;
}

/** Removes matched `<tag ...>...</tag>` blocks safely including nested same-name tags. */
function stripMatchedBlocks(html: string, openTagRe: RegExp, tagName: string): string {
  const tagLower = tagName.toLowerCase();
  const tokenRe = new RegExp(`<(/?)${tagLower}\\b[^>]*>`, "gi");
  let output = "";
  let cursor = 0;

  while (cursor < html.length) {
    openTagRe.lastIndex = cursor;
    const match = openTagRe.exec(html);
    if (!match) {
      output += html.slice(cursor);
      break;
    }
    output += html.slice(cursor, match.index);
    let depth = 1;
    let scanPos = match.index + match[0].length;
    tokenRe.lastIndex = scanPos;
    while (depth > 0) {
      const nextTag = tokenRe.exec(html);
      if (!nextTag) {
        scanPos = html.length;
        break;
      }
      if (nextTag[1] === "/") {
        depth -= 1;
      } else if (!nextTag[0].endsWith("/>")) {
        depth += 1;
      }
      scanPos = nextTag.index + nextTag[0].length;
    }
    cursor = scanPos;
  }

  return output;
}

function safeFromCodePoint(code: number): string {
  if (
    !Number.isInteger(code) ||
    code <= 0 ||
    code > 0x10ffff ||
    (code >= 0xd800 && code <= 0xdfff)
  ) {
    return "";
  }
  return String.fromCodePoint(code);
}

function decodeBasicEntities(text: string): string {
  return text
    .replace(/&nbsp;/gi, "\u00a0")
    .replace(/&amp;/gi, "&")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .replace(/&quot;/gi, '"')
    .replace(/&#39;|&apos;/gi, "'")
    .replace(/&#(\d+);/g, (_m, dec) => safeFromCodePoint(Number.parseInt(dec, 10)))
    .replace(/&#x([0-9a-f]+);/gi, (_m, hex) =>
      safeFromCodePoint(Number.parseInt(hex, 16)),
    );
}

function stripSignatureBlocks(html: string): string {
  return stripMatchedBlocks(
    html,
    /<div\b[^>]*\bdata-mailx-signature\b[^>]*>/gi,
    "div",
  );
}

function stripHtmlTagsToText(html: string): string {
  return decodeBasicEntities(
    html
      .replace(/<br\s*\/?>/gi, "\n")
      .replace(/<\/(?:p|div|li|h[1-6]|blockquote|tr)>/gi, "\n")
      .replace(/<[^>]+>/g, ""),
  );
}

/**
 * Pure TypeScript mirror of `core/src/drafts/body.rs::untouched_fingerprint`
 * and `frontend/src/features/composer/draft-html.ts::untouchedFingerprint`
 * without requiring browser DOM APIs.
 */
export function untouchedFingerprintPure(
  subject: string,
  html: string,
  templateFiles = 0,
): string {
  let withoutSignatures = stripSignatureBlocks(html);
  // Mirror template variable handling: if `<span data-mailx-var ... data-mailx-value="X">X</span>`
  // or without value attribute, blank out its inner text.
  withoutSignatures = withoutSignatures.replace(
    /<span\b([^>]*\bdata-mailx-var\b[^>]*)>([\s\S]*?)<\/span>/gi,
    (_full, attrs: string, inner: string) => {
      const valueMatch = /\bdata-mailx-value=(?:"([^"]*)"|'([^']*)')/i.exec(attrs);
      const innerText = stripHtmlTagsToText(inner);
      if (!valueMatch) {
        return "";
      }
      const recorded = decodeBasicEntities(valueMatch[1] ?? valueMatch[2] ?? "");
      return innerText === recorded ? "" : inner;
    },
  );

  const cidImages = (
    withoutSignatures.match(/<img\b[^>]*\bsrc\s*=\s*(?:"cid:[^"]*"|'cid:[^']*')[^>]*>/gi) ??
    []
  ).length;
  const text = stripHtmlTagsToText(withoutSignatures);

  const canonical = `${subject.replace(FINGERPRINT_IGNORED, "")}\u001f${text.replace(FINGERPRINT_IGNORED, "")}\u001f${cidImages}${templateFiles > 0 ? `\u001f${templateFiles}` : ""}`;

  let hash = 0xcbf29ce484222325n;
  const encoded = new TextEncoder().encode(canonical);
  for (const byte of encoded) {
    hash ^= BigInt(byte);
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return hash.toString(16).padStart(16, "0");
}

export function stripUserTextOutsideSignature(html: string): string {
  const withoutSignatures = stripSignatureBlocks(html);
  return stripHtmlTagsToText(withoutSignatures).replace(FINGERPRINT_IGNORED, "");
}

export function isDraftUntouchedOrBlank(
  draft: {
    kind: DraftKind;
    subject: string;
    bodyHtml: string;
    to: MailAddress[];
    cc: MailAddress[];
    bcc: MailAddress[];
    attachments: DraftAttachmentSummary[];
    untouchedFingerprint: string | null;
  },
  initialRecipientsKey?: string,
): boolean {
  const hasUserAttachments = draft.attachments.some(
    (att) => !att.inline && !att.fromTemplate,
  );
  if (hasUserAttachments) {
    return false;
  }

  const templateFiles = draft.attachments.filter(
    (att) => !att.inline && att.fromTemplate,
  ).length;
  const matchesFingerprint =
    Boolean(draft.untouchedFingerprint) &&
    untouchedFingerprintPure(draft.subject, draft.bodyHtml, templateFiles) ===
      draft.untouchedFingerprint;

  if (draft.kind === "new") {
    const hasRecipients =
      draft.to.length + draft.cc.length + draft.bcc.length > 0;
    if (hasRecipients) return false;
    if (matchesFingerprint) return true;
    const hasCidImage = /<img\b[^>]*\bsrc\s*=\s*(?:"cid:|'cid:)/i.test(
      stripSignatureBlocks(draft.bodyHtml),
    );
    return (
      draft.subject.trim() === "" &&
      stripUserTextOutsideSignature(draft.bodyHtml) === "" &&
      !hasCidImage
    );
  }

  // Reply / Reply All / Forward: untouched only if recipients haven't changed and fingerprint matches
  if (
    initialRecipientsKey !== undefined &&
    recipientsSignatureKey(draft.to, draft.cc, draft.bcc) !== initialRecipientsKey
  ) {
    return false;
  }
  return matchesFingerprint;
}

/**
 * Checks whether the user's own authored body text (excluding signatures, quoted reply
 * `<blockquote>` blocks, and forwarded message sections) mentions an attachment when
 * no non-inline files are attached.
 */
export function mentionsAttachmentWithoutFiles(
  bodyHtml: string,
  nonInlineAttachmentCount: number,
): boolean {
  if (nonInlineAttachmentCount > 0) return false;
  const withoutSignatures = stripSignatureBlocks(bodyHtml);
  const withoutQuotes = stripMatchedBlocks(
    withoutSignatures,
    /<blockquote\b[^>]*>/gi,
    "blockquote",
  );
  let text = stripHtmlTagsToText(withoutQuotes);
  const forwardMatch = FORWARD_DIVIDER_RE.exec(text);
  if (forwardMatch) {
    text = text.slice(0, forwardMatch.index);
  }
  return ATTACHMENT_MENTION_RE.test(text);
}

export function canAccountSend(account: Account): boolean {
  if (!("backend" in account)) {
    // Standard IMAP/SMTP account
    return true;
  }
  if (account.backend === "local") {
    return false;
  }
  if (account.backend === "pop3") {
    return Boolean(account.smtp);
  }
  return true;
}

export function buildSenderOptions(
  accounts: Account[],
  identities: SenderIdentity[],
  active?: { accountId: string; senderAddress: string | null },
): SenderOption[] {
  const options: SenderOption[] = [];
  const seen = new Set<string>();

  for (const account of accounts) {
    if (!canAccountSend(account)) continue;
    const accountIdentities = identities.filter(
      (id) =>
        id.accountId === account.id &&
        !id.isWildcard &&
        (!id.hidden ||
          (active !== undefined &&
            active.accountId === account.id &&
            ((id.id === null && active.senderAddress === null) ||
              (id.id !== null &&
                active.senderAddress?.toLowerCase() ===
                  id.address.toLowerCase())))),
    );

    if (accountIdentities.length === 0) {
      const key = `${account.id}::primary`;
      seen.add(key);
      options.push({
        key,
        accountId: account.id,
        senderAddress: null,
        address: account.emailAddress,
        displayLabel: account.displayName
          ? `${account.displayName} <${account.emailAddress}>`
          : account.emailAddress,
        accountName: account.displayName,
      });
      continue;
    }

    for (const identity of accountIdentities) {
      const isPrimary = identity.id === null;
      const senderAddress = isPrimary ? null : identity.address;
      const key = `${account.id}::${senderAddress ?? "primary"}`;
      if (seen.has(key)) continue;
      seen.add(key);
      const name = identity.senderName?.trim() || account.displayName?.trim();
      options.push({
        key,
        accountId: account.id,
        senderAddress,
        address: identity.address,
        displayLabel: name ? `${name} <${identity.address}>` : identity.address,
        accountName: account.displayName,
      });
    }
  }

  return options;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function allowedMailLinkUrl(value: string): boolean {
  const trimmed = value.trim();
  if (
    !/^(https?:\/\/|mailto:)/i.test(trimmed) ||
    Array.from(trimmed).some(
      (character) =>
        character.charCodeAt(0) <= 32 || character.charCodeAt(0) === 127,
    )
  ) {
    return false;
  }
  try {
    const url = new URL(trimmed);
    return url.protocol === "mailto:"
      ? url.pathname.length > 0
      : url.hostname.length > 0;
  } catch {
    return false;
  }
}

export function extractCurrentSignatureId(html: string): string | null {
  const match =
    /<div\b[^>]*\bdata-mailx-signature\s*=\s*(?:"([^"]*)"|'([^']*)')/i.exec(html);
  if (!match) return null;
  const id = (match[1] ?? match[2] ?? "").trim();
  return id || null;
}

export function plainTextToHtml(text: string): string {
  const escaped = text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
  const lines = escaped.split(/\r\n?|\n/);
  if (lines.length === 0) return "<p></p>";
  return lines.map((line) => `<p>${line || "<br>"}</p>`).join("");
}

export function htmlToEditablePlainText(html: string): string {
  return stripHtmlTagsToText(html).replace(/\n{3,}/g, "\n\n").trim();
}
