import type { MailSettings } from '@/generated/accounts'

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
  markReadOnArchiveOrDelete: false,
  inboxView: 'focused',
  unreadCountsMainListOnly: false,
  subjectChangeThreading: 'keep',
  resurfaceOverdueWatchInInbox: true,
}
