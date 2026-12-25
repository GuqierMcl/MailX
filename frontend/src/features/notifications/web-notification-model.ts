import type {
  BadgeSettings,
  Folder,
  NewMail,
  NotificationSettings,
  RemindersDue,
  RemindersSnapshot,
  SnoozeDue,
} from '@/generated/accounts'
import { t } from '@/i18n'
import type { NotificationOpen } from '@/lib/mailx-client'
import { effectiveNotificationScope } from './defaults'

const NEW_MAIL_DETAILS = 3

export type BrowserNotificationPermission = NotificationPermission | 'unsupported' | 'insecure'

export function browserNotificationPermission(): BrowserNotificationPermission {
  if (typeof window === 'undefined') return 'unsupported'
  // Chromium may report denied even before the user has had a chance to choose.
  if (window.isSecureContext === false) return 'insecure'
  if (typeof window.Notification?.requestPermission !== 'function') return 'unsupported'
  return window.Notification.permission
}

export async function requestBrowserNotificationPermission(): Promise<BrowserNotificationPermission> {
  const permission = browserNotificationPermission()
  if (permission !== 'default') return permission
  try {
    return await window.Notification.requestPermission()
  } catch {
    return 'unsupported'
  }
}

export function browserNotificationHint(permission: BrowserNotificationPermission): string {
  switch (permission) {
    case 'insecure': return t('settings:webNotificationInsecureHint')
    case 'unsupported': return t('settings:webNotificationUnsupportedHint')
    case 'denied': return t('settings:webNotificationDeniedHint')
    case 'granted': return t('settings:webNotificationGrantedHint')
    case 'default': return t('settings:webNotificationDefaultHint')
  }
}

function isSenderMuted(settings: NotificationSettings, address: string): boolean {
  const normalized = address.trim().toLowerCase()
  if (!normalized) return false
  return settings.mutedSenders.some((entry) => entry.trim().toLowerCase() === normalized)
}

/**
 * Mirrors `core/src/app/badge.rs` (`count_unread`): sums unread counts across
 * selectable inboxes with known counts whose accounts are not excluded.
 */
export function computeWebBadgeCount(
  folders: readonly Folder[],
  badge: BadgeSettings,
  reminders?: RemindersSnapshot | null,
): number {
  if (!badge.enabled) return 0
  const excluded = new Set(badge.excludedAccounts)
  let total = 0
  for (const folder of folders) {
    if (
      folder.selectable &&
      folder.role === 'inbox' &&
      folder.countsKnown &&
      !excluded.has(folder.accountId)
    ) {
      total += Math.max(0, folder.unreadCount)
    }
  }
  if (badge.includeReminders !== false && reminders) {
    for (const item of reminders.due) {
      if (excluded.has(item.accountId)) continue
      // Unread awakened snoozes are already counted in `folder.unreadCount`.
      if (item.kind === 'snooze' && item.isRead !== true) continue
      total += 1
    }
  }
  return total
}

export interface WebNotificationPayload {
  title: string
  body: string
  tag: string
  open: NotificationOpen | null
}

/**
 * Mirrors `core/src/events.rs` (`NewMail::for_delivery` + `summary_localized`)
 * for browser `Notification` delivery.
 */
export function formatWebNewMailNotification(
  mail: NewMail,
  settings: NotificationSettings,
): WebNotificationPayload | null {
  if (!settings.enabled || mail.count <= 0 || settings.mutedAccounts.includes(mail.accountId)) {
    return null
  }
  const scope = effectiveNotificationScope(settings)
  const scoped = scope !== 'all'
  let count = mail.count
  let messages = [...mail.messages]

  if ((settings.mutedSenders.length > 0 || scoped) && messages.length > 0) {
    const before = messages.length
    messages = messages.filter((message) => {
      const scopeOk =
        scope === 'all'
          ? true
          : scope === 'mainList'
            ? message.inMainList === true
            : message.isPriority === true
      return !isSenderMuted(settings, message.from.address) && scopeOk
    })
    const filtered = before - messages.length
    count = Math.max(0, count - filtered)
    if (count === 0 || messages.length === 0) return null
  } else if (scoped && messages.length === 0) {
    return null
  }

  const single = count === 1 && messages.length === 1 ? messages[0] : null
  const tag = single
    ? `mailx-mail-${single.emailId}`
    : `mailx-batch-${mail.accountId}-${messages[0]?.emailId ?? count}`
  const open: NotificationOpen = {
    accountId: mail.accountId,
    emailId: single ? single.emailId : null,
  }

  if (!settings.showPreview) {
    return {
      title: mail.accountName || 'MailX',
      body: t('notifications:newMail', { count }),
      tag,
      open,
    }
  }

  if (single) {
    const from = single.from.name?.trim() || single.from.address.trim()
    const account = mail.accountName.trim()
    const title = !from
      ? account || 'MailX'
      : !account || from.toLowerCase() === account.toLowerCase()
        ? from
        : `${from} · ${account}`
    const subject = single.subject.trim()
    return {
      title,
      body: subject || t('notifications:noSubject'),
      tag,
      open,
    }
  }

  if (messages.length === 0) {
    return {
      title: mail.accountName || 'MailX',
      body: t('notifications:newMail', { count }),
      tag,
      open,
    }
  }

  const senders: string[] = []
  for (const message of messages.slice(0, NEW_MAIL_DETAILS)) {
    const sender = message.from.name?.trim() || message.from.address.trim()
    if (sender && !senders.includes(sender)) {
      senders.push(sender)
    }
  }
  const body =
    senders.length === 0
      ? t('notifications:newMail', { count })
      : t('notifications:newMailFrom', {
          count,
          senders: senders.join('、'),
          more: count > senders.length ? t('notifications:moreSenders') : '',
        })
  return {
    title: mail.accountName || 'MailX',
    body,
    tag,
    open,
  }
}

/**
 * Mirrors `core/src/events.rs` (`SnoozeDue::for_delivery`) for browser notifications.
 */
export function formatWebSnoozeNotification(
  due: SnoozeDue,
  settings: NotificationSettings,
): WebNotificationPayload | null {
  if (!settings.enabled || due.count <= 0) return null
  const priorityOnly = effectiveNotificationScope(settings) === 'priorityOnly'
  const items = due.items.filter(
    (item) =>
      !settings.mutedAccounts.includes(item.accountId) &&
      !isSenderMuted(settings, item.from.address) &&
      (!priorityOnly || item.isPriority === true),
  )
  if (items.length === 0) return null
  const count = items.length
  const single = count === 1 ? items[0] : null
  const title = t('notifications:snoozeDueTitle')
  const tag = single ? `mailx-snooze-${single.emailId}` : `mailx-snooze-batch-${items[0]!.emailId}`
  const open: NotificationOpen | null = single
    ? { accountId: single.accountId, emailId: single.emailId }
    : { accountId: items[0]!.accountId, emailId: null }

  if (!settings.showPreview || !single) {
    return {
      title,
      body: t('notifications:snoozeDueCount', { count }),
      tag,
      open,
    }
  }

  const sender = single.from.name?.trim() || single.from.address.trim()
  const subject = single.subject.trim() || t('notifications:noSubject')
  const body = sender ? t('notifications:snoozeDueSingle', { sender, subject }) : subject
  return { title, body, tag, open }
}

/**
 * Mirrors `core/src/events.rs` (`RemindersDue::for_delivery`) for browser notifications.
 * Unlike passive new-mail notifications, user reminders bypass `priorityOnly`,
 * `mutedSenders`, `mutedAccounts`, and foreground suppression.
 */
export function formatWebReminderNotification(
  due: RemindersDue,
  settings: NotificationSettings,
): WebNotificationPayload | null {
  if (settings.remindersEnabled === false || due.count <= 0 || due.items.length === 0) return null
  const count = due.items.length
  const single = count === 1 ? due.items[0] : null
  const tag = single ? `mailx-reminder-${single.id}` : `mailx-reminder-batch-${due.items[0]!.id}`
  const open: NotificationOpen | null = single
    ? { accountId: single.accountId, emailId: single.emailId || null }
    : { accountId: due.items[0]!.accountId, emailId: null }

  if (!settings.showPreview || !single) {
    return {
      title: t('notifications:remindersDueTitle'),
      body: t('notifications:remindersDueCount', { count }),
      tag,
      open,
    }
  }

  const counterpart = single.counterpart.name?.trim() || single.counterpart.address.trim()
  const subject = single.subject.trim() || t('notifications:noSubject')
  if (single.kind === 'watchReply') {
    return {
      title: t('notifications:watchReplyDueTitle'),
      body: counterpart ? t('notifications:watchReplyDueSingle', { recipient: counterpart, subject }) : subject,
      tag,
      open,
    }
  }
  return {
    title: t('notifications:snoozeDueTitle'),
    body: counterpart ? t('notifications:snoozeDueSingle', { sender: counterpart, subject }) : subject,
    tag,
    open,
  }
}
