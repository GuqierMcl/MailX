import type { BadgeSettings, NotificationAction, NotificationScope, NotificationSettings } from '@/generated/accounts'

export const DEFAULT_NOTIFICATION_ACTIONS: NotificationAction[] = ['star', 'read', 'archive']
export const ALL_NOTIFICATION_ACTIONS: NotificationAction[] = ['star', 'read', 'archive', 'delete']

/** Resolves effective notification scope, preserving legacy `priorityOnly: true` when `scope` is `'all'` or omitted. */
export function effectiveNotificationScope(
  notifications: Pick<NotificationSettings, 'scope' | 'priorityOnly'> | null | undefined,
): NotificationScope {
  if (!notifications) return 'all'
  if (notifications.scope && notifications.scope !== 'all') return notifications.scope
  return notifications.priorityOnly ? 'priorityOnly' : 'all'
}

/** Resolves configured Windows quick-action buttons, keeping defaults when omitted by legacy fixtures. */
export function effectiveNotificationActions(
  notifications: Pick<NotificationSettings, 'actions'> | null | undefined,
): NotificationAction[] {
  const actions = notifications?.actions
  if (!actions) return DEFAULT_NOTIFICATION_ACTIONS
  return ALL_NOTIFICATION_ACTIONS.filter((action) => actions.includes(action))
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
  actions: DEFAULT_NOTIFICATION_ACTIONS,
  remindersEnabled: true,
  remindersInAppBanner: true,
  remindersTrayFlash: true,
}

/** Same as the core's defaults: the app icon counts every account. */
export const DEFAULT_BADGE: BadgeSettings = {
  enabled: true,
  excludedAccounts: [],
  includeReminders: true,
}
