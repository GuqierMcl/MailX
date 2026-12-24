import type { MailSettings } from '@/generated/accounts'

export const AUTO_MARK_AS_READ_DELAY_SECONDS = [0, 1, 2, 3, 5] as const
export type AutoMarkAsReadDelaySeconds = (typeof AUTO_MARK_AS_READ_DELAY_SECONDS)[number]

export function normalizeAutoMarkAsReadDelay(seconds: number | null | undefined): AutoMarkAsReadDelaySeconds {
  return typeof seconds === 'number' && (AUTO_MARK_AS_READ_DELAY_SECONDS as readonly number[]).includes(seconds)
    ? (seconds as AutoMarkAsReadDelaySeconds)
    : 0
}

export const DEFAULT_MAIL_SETTINGS: MailSettings = {
  offlineWindow: 'off',
  autoCopyVerificationCodes: false,
  markVerificationMailReadAfterCopy: false,
  trashVerificationMailAfterCopy: false,
  syncWindow: 'days30',
  syncInterval: 'minute1',
  detectActionItems: true,
  quickReplyBar: true,
  swipeLeft: 'archive',
  swipeRight: 'read',
  autoMarkAsRead: true,
  autoMarkAsReadDelaySeconds: 0,
  markReadOnArchiveOrDelete: false,
  inboxView: 'focused',
  unreadCountsMainListOnly: false,
  subjectChangeThreading: 'keep',
  conversationDeleteSent: 'ask',
  resurfaceOverdueWatchInInbox: true,
  autoGroupSenders: false,
  mirrorDraftsToServer: false,
}
