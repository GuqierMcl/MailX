import type { BadgeSettings, NotificationScope, NotificationSettings } from '@/generated/accounts'

/** Resolves effective notification scope, preserving legacy `priorityOnly: true` when `scope` is `'all'` or omitted. */
export function effectiveNotificationScope(
  notifications: Pick<NotificationSettings, 'scope' | 'priorityOnly'> | null | undefined,
): NotificationScope {
  if (!notifications) return 'all'
  if (notifications.scope && notifications.scope !== 'all') return notifications.scope
  return notifications.priorityOnly ? 'priorityOnly' : 'all'
}

/** Same as the core's defaults: on, with previews, quiet while MailX is in front, no tray flash. */
export const DEFAULT_NOTIFICATIONS: NotificationSettings = {
  enabled: true,
  showPreview: true,
  whenFocused: false,
  sound: 'system',
  mutedAccounts: [],
  mutedSenders: [],
  trayFlash: false,
  priorityOnly: false,
  scope: 'all',
}

/** Same as the core's defaults: the app icon counts every account. */
export const DEFAULT_BADGE: BadgeSettings = {
  enabled: true,
  excludedAccounts: [],
}
