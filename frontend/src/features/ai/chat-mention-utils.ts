import type { Account, Contact, DraftSummary, EmailSummary, Folder, MailRule, MailTag } from '@/generated/accounts'
import { folderLabel } from '@/features/mail/mailbox'

export type MentionKind = 'contact' | 'email' | 'folder' | 'draft' | 'tag' | 'rule'

export type ActiveMention = {
  /** Index of the leading `@` character in the input string. */
  start: number
  /** Exclusive end index (current caret position). */
  end: number
  /** Text typed after `@` up to the caret. */
  query: string
}

export type MentionCandidate = {
  id: string
  kind: MentionKind
  label: string
  detail?: string
  color?: string | null
  /** Exact text inserted in place of `@query` (includes a trailing space). */
  insertText: string
}

export type ChatMentionSources = {
  contacts?: readonly Contact[]
  emails?: readonly EmailSummary[]
  folders?: readonly Folder[]
  drafts?: readonly DraftSummary[]
  tags?: readonly MailTag[]
  rules?: readonly MailRule[]
  /** Optional account map for disambiguating same-named folders across accounts. */
  accountsById?: ReadonlyMap<string, Account>
  /** Account IDs excluded from AI in settings; their emails, folders, drafts, and single-account rules are never suggested. */
  excludedAccountIds?: ReadonlySet<string>
}

export function mentionOptionId(listboxId: string, index: number): string {
  return `${listboxId}-opt-${index}`
}

const MAX_MENTION_QUERY_LEN = 40
const MAX_MENTION_RESULTS = 9
const ALLOWED_BEFORE_AT = /[\s([{'"“‘（【「『《，。、：；？！]/

/**
 * Detects an active `@query` mention token ending at `caret`. Triggers only
 * when `@` sits at index 0 or immediately after whitespace or opening
 * punctuation, so ordinary email addresses like `alice@example.com` never open
 * the picker.
 */
export function detectActiveMention(text: string, caret: number): ActiveMention | null {
  if (caret <= 0 || caret > text.length) return null
  const prefix = text.slice(0, caret)
  const atIndex = prefix.lastIndexOf('@')
  if (atIndex < 0) return null
  if (atIndex > 0 && !ALLOWED_BEFORE_AT.test(prefix[atIndex - 1])) return null
  const query = prefix.slice(atIndex + 1)
  if (query.length > MAX_MENTION_QUERY_LEN) return null
  if (/[\s\r\n]/.test(query)) return null
  return { start: atIndex, end: caret, query }
}

/** Replaces the active `@query` slice with `replacement` and returns the updated text and caret. */
export function applyMention(
  text: string,
  range: Pick<ActiveMention, 'start' | 'end'>,
  replacement: string,
): { text: string; caret: number } {
  const before = text.slice(0, range.start)
  const after = text.slice(range.end)
  const nextText = `${before}${replacement}${after}`
  return { text: nextText, caret: before.length + replacement.length }
}

function sanitizeBracketLabel(raw: string): string {
  return raw.replace(/[\r\n[\]\\]+/g, ' ').replace(/\s+/g, ' ').trim()
}

function matches(needle: string, ...fields: (string | null | undefined)[]): boolean {
  if (!needle) return true
  return fields.some((field) => field && field.toLowerCase().includes(needle))
}

/**
 * Builds up to 9 local mention candidates across Contacts, Emails, Folders,
 * Drafts, Tags, and Incoming Mail Rules, strictly excluding emails, folders,
 * drafts, and single-account rules belonging to AI-excluded accounts.
 */
export function buildMentionCandidates(query: string, sources: ChatMentionSources): MentionCandidate[] {
  const needle = query.trim().toLowerCase()
  const excluded = sources.excludedAccountIds
  const results: MentionCandidate[] = []

  // 1. Contacts (up to 2 when query is empty, up to 4 when searching)
  const contactCap = needle ? 4 : 2
  let contactCount = 0
  for (const contact of sources.contacts ?? []) {
    if (contactCount >= contactCap || results.length >= MAX_MENTION_RESULTS) break
    const primaryEmail = contact.emails.find((e) => e.isPrimary)?.address ?? contact.emails[0]?.address ?? ''
    const cleanEmail = sanitizeBracketLabel(primaryEmail)
    const cleanName = sanitizeBracketLabel(contact.displayName)
    const display = cleanName || cleanEmail
    if (!display) continue
    if (!matches(needle, contact.displayName, ...contact.emails.map((e) => e.address))) continue
    const mentionLabel = cleanEmail && cleanName
      ? `${cleanName} <${cleanEmail}>`
      : display
    const insertText = `[${mentionLabel}](mailx://contact/${contact.id}) `
    results.push({
      id: `contact:${contact.id}`,
      kind: 'contact',
      label: display,
      detail: cleanEmail && cleanEmail !== display ? cleanEmail : undefined,
      insertText,
    })
    contactCount += 1
  }

  // 2. Emails (deduplicated by id, strictly excluding AI-excluded accounts)
  const seenEmails = new Set<string>()
  const emailCap = needle ? 4 : 2
  let emailCount = 0
  for (const email of sources.emails ?? []) {
    if (emailCount >= emailCap || results.length >= MAX_MENTION_RESULTS) break
    if (excluded?.has(email.accountId)) continue
    if (seenEmails.has(email.id)) continue
    seenEmails.add(email.id)
    const subject = sanitizeBracketLabel(email.subject) || email.from.address
    const sender = email.from.name?.trim() || email.from.address
    if (!matches(needle, email.subject, email.from.name, email.from.address)) continue
    results.push({
      id: `email:${email.id}`,
      kind: 'email',
      label: subject,
      detail: sender,
      insertText: `[${subject}](mailx://email/${email.id}) `,
    })
    emailCount += 1
  }

  // 3. Folders (selectable only, strictly excluding AI-excluded accounts)
  const folderCap = needle ? 3 : 2
  let folderCount = 0
  const multiAccount = (sources.accountsById?.size ?? 0) > 1
  for (const folder of sources.folders ?? []) {
    if (folderCount >= folderCap || results.length >= MAX_MENTION_RESULTS) break
    if (!folder.selectable || excluded?.has(folder.accountId)) continue
    const localized = sanitizeBracketLabel(folderLabel(folder))
    const rawName = sanitizeBracketLabel(folder.name)
    const display = localized || rawName
    if (!display) continue
    const owner = multiAccount ? sources.accountsById?.get(folder.accountId) : undefined
    const ownerName = owner ? (owner.displayName || owner.emailAddress) : undefined
    if (!matches(needle, display, rawName, ownerName)) continue
    results.push({
      id: `folder:${folder.id}`,
      kind: 'folder',
      label: display,
      detail: ownerName,
      insertText: `[${display}](mailx://folder/${folder.id}) `,
    })
    folderCount += 1
  }

  // 4. Drafts (strictly excluding AI-excluded accounts)
  const draftCap = needle ? 3 : 1
  let draftCount = 0
  for (const draft of sources.drafts ?? []) {
    if (draftCount >= draftCap || results.length >= MAX_MENTION_RESULTS) break
    if (excluded?.has(draft.accountId)) continue
    const recipientText = draft.to.map((to) => to.name?.trim() || to.address).join(', ')
    const subjectLabel = sanitizeBracketLabel(draft.subject) || sanitizeBracketLabel(recipientText)
    if (!subjectLabel) continue
    if (!matches(needle, draft.subject, ...draft.to.flatMap((to) => [to.name, to.address]))) continue
    results.push({
      id: `draft:${draft.id}`,
      kind: 'draft',
      label: subjectLabel,
      detail: recipientText && recipientText !== subjectLabel ? recipientText : undefined,
      insertText: `[${subjectLabel}](mailx://draft/${draft.id}) `,
    })
    draftCount += 1
  }

  // 5. Local Mail Tags
  const tagCap = needle ? 3 : 1
  let tagCount = 0
  for (const tag of sources.tags ?? []) {
    if (tagCount >= tagCap || results.length >= MAX_MENTION_RESULTS) break
    if (!matches(needle, tag.name)) continue
    results.push({
      id: `tag:${tag.id}`,
      kind: 'tag',
      label: tag.name,
      color: tag.color,
      insertText: `#${tag.name} `,
    })
    tagCount += 1
  }

  // 6. Incoming Mail Rules (strictly excluding rules tied to AI-excluded accounts)
  const ruleCap = needle ? 3 : 1
  let ruleCount = 0
  for (const rule of sources.rules ?? []) {
    if (ruleCount >= ruleCap || results.length >= MAX_MENTION_RESULTS) break
    if (rule.accountId && excluded?.has(rule.accountId)) continue
    const label = sanitizeBracketLabel(rule.name)
    if (!label) continue
    const owner = rule.accountId ? sources.accountsById?.get(rule.accountId) : undefined
    const detail = owner ? (owner.displayName || owner.emailAddress) : undefined
    if (!matches(needle, label, detail)) continue
    results.push({
      id: `rule:${rule.id}`,
      kind: 'rule',
      label,
      detail,
      insertText: `[${label}](mailx://rule/${rule.id}) `,
    })
    ruleCount += 1
  }

  return results.slice(0, MAX_MENTION_RESULTS)
}
