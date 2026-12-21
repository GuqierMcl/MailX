import { t } from '@/i18n'
import type { NowData } from './modules/types'

export type NowSuggestion = { key: string; text: string }

export type NowSuggestionsOptions = {
  /** Accounts excluded from AI in settings; never surface their senders/filenames in AI prompts. */
  excludedAiAccounts?: ReadonlySet<string>
  /** Optional resolver applying local Contact display names to a sender address. */
  resolveSenderName?: (from: { name: string | null; address: string }) => string
}

const MAX_SUGGESTIONS = 3
const MAX_CLIP_CHARS = 24

function clip(value: string): string {
  const flat = value.replace(/\s+/g, ' ').trim()
  const chars = Array.from(flat)
  return chars.length > MAX_CLIP_CHARS ? `${chars.slice(0, MAX_CLIP_CHARS).join('')}…` : flat
}

function senderOf(
  from: { name: string | null; address: string },
  resolve?: NowSuggestionsOptions['resolveSenderName'],
): string {
  const raw = resolve ? resolve(from) : (from.name?.trim() || from.address)
  return clip(raw)
}

/**
 * Local, deterministic prompt suggestions for the Now page's AI input, tailored
 * to what is on screen right now while excluding AI-excluded accounts. Nothing
 * is fetched or sent until clicked.
 */
export function nowSuggestions(data: NowData, options: NowSuggestionsOptions = {}): NowSuggestion[] {
  const excluded = options.excludedAiAccounts
  const allowed = (accountId: string) => !excluded?.has(accountId)
  const list: NowSuggestion[] = []

  const awaiting = (data.awaitingReplies ?? []).find((item) => allowed(item.email.accountId))
  const awaitingAddress = awaiting?.email.from.address.toLowerCase() ?? null
  if (awaiting) {
    const sender = senderOf(awaiting.email.from, options.resolveSenderName)
    if (sender) {
      list.push({ key: 'replySender', text: t('now:suggestReplySender', { sender }) })
    }
  }

  const pendingAction = (data.actionItems ?? []).find((entry) => allowed(entry.email.accountId))
  if (pendingAction) {
    list.push({ key: 'actions', text: t('now:suggestActions') })
  }

  const unreadEligible = (mail: { accountId: string; isRead: boolean; from: { address: string } }) =>
    !mail.isRead && allowed(mail.accountId) && mail.from.address.toLowerCase() !== awaitingAddress
  const spotlightMail = (data.snoozes?.awakened ?? []).find(unreadEligible)
    ?? data.inbox.rows.find((mail) => mail.isPriority && unreadEligible(mail))
    ?? data.inbox.rows.find(unreadEligible)
  if (spotlightMail && list.length < MAX_SUGGESTIONS) {
    const sender = senderOf(spotlightMail.from, options.resolveSenderName)
    if (sender) {
      list.push({ key: 'senderUnread', text: t('now:suggestSenderUnread', { sender }) })
    }
  }

  const attachmentEntry = data.attachments.find(
    (entry) => allowed(entry.email.accountId) && (entry.fileNames.length > 0 || (entry.attachments?.length ?? 0) > 0),
  )
  if (attachmentEntry && list.length < MAX_SUGGESTIONS) {
    const file = attachmentEntry.fileNames[0] ?? attachmentEntry.attachments?.find((a) => a.filename)?.filename
    if (file) {
      list.push({ key: 'attachmentFile', text: t('now:suggestAttachmentFile', { fileName: clip(file) }) })
    }
  }

  if ((!excluded || excluded.size === 0) && data.unreadSenders.length > 0 && list.length < MAX_SUGGESTIONS) {
    const top = data.unreadSenders[0]
    const sender = senderOf({ name: top.name, address: top.address }, options.resolveSenderName)
    if (sender) {
      list.push({ key: 'cleanupSender', text: t('now:suggestCleanupSender', { sender }) })
    }
  }

  if (data.inbox.newMail > 0 && list.length < MAX_SUGGESTIONS) {
    list.push({ key: 'newMail', text: t('now:suggestNewMail') })
  }
  if (data.inbox.unread > 0 && list.length < MAX_SUGGESTIONS) {
    list.push({ key: 'needReply', text: t('now:suggestNeedReply') })
  }
  if (data.inbox.starredUnread > 0 && list.length < MAX_SUGGESTIONS) {
    list.push({ key: 'starred', text: t('now:suggestStarred') })
  }
  if (data.unreadSenders.length > 0 && list.length < MAX_SUGGESTIONS && !list.some((item) => item.key === 'cleanupSender')) {
    list.push({ key: 'cleanup', text: t('now:suggestCleanup') })
  }
  const hasVisibleAttachment = data.attachments.some((entry) => allowed(entry.email.accountId))
  if (hasVisibleAttachment && list.length < MAX_SUGGESTIONS && !list.some((item) => item.key === 'attachmentFile')) {
    list.push({ key: 'attachments', text: t('now:suggestAttachments') })
  }
  if (list.length < MAX_SUGGESTIONS) {
    list.push({ key: 'today', text: t('now:suggestToday') })
  }
  if (list.length < MAX_SUGGESTIONS) {
    list.push({ key: 'deadlines', text: t('now:suggestDeadlines') })
  }
  return list.slice(0, MAX_SUGGESTIONS)
}
