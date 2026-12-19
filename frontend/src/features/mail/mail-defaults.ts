import type { MailSettings } from '@/generated/accounts'

export const DEFAULT_MAIL_SETTINGS: MailSettings = {
  prefetchInboxBodies: false,
  autoCopyVerificationCodes: false,
  trashVerificationMailAfterCopy: false,
  syncWindow: 'days30',
  detectActionItems: true,
  swipeLeft: 'archive',
  swipeRight: 'read',
  autoMarkAsRead: true,
  markReadOnArchiveOrDelete: false,
  inboxView: 'focused',
  unreadCountsMainListOnly: false,
}
