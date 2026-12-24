import { useContext, useEffect, useRef } from 'react'
import { useQuery } from '@tanstack/react-query'
import type { NotificationSettings } from '@/generated/accounts'
import { loadMailTree } from '@/features/mail/mail-tree'
import { useSettings } from '@/features/settings/settings-queries'
import { resolveWebAppTitle } from '@/features/web-auth/auth-api'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { dispatchWebNotificationOpen, subscribeWebNewMail } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from './defaults'
import {
  browserNotificationPermission,
  computeWebBadgeCount,
  formatWebNewMailNotification,
  formatWebReminderNotification,
  formatWebSnoozeNotification,
  type WebNotificationPayload,
} from './web-notification-model'

function shouldDeliverNow(settings: NotificationSettings): boolean {
  if (browserNotificationPermission() !== 'granted') return false
  if (
    !settings.whenFocused &&
    typeof document !== 'undefined' &&
    document.visibilityState === 'visible' &&
    document.hasFocus()
  ) {
    return false
  }
  return true
}

function showBrowserNotification(payload: WebNotificationPayload, iconUrl: string): void {
  if (typeof window === 'undefined' || !('Notification' in window)) return
  try {
    const notification = new window.Notification(payload.title, {
      body: payload.body,
      icon: iconUrl,
      tag: payload.tag,
    })
    notification.onclick = () => {
      window.focus()
      if (payload.open) dispatchWebNotificationOpen(payload.open)
      notification.close()
    }
  } catch {
    // Browser blocked or revoked notification construction at runtime.
  }
}

/**
 * Keeps the browser tab title unread count (`(N) MailX`) and standard browser
 * `Notification` delivery in sync for the self-hosted Web host.
 */
export function WebNotificationsSync({ client }: { client: MailxClient }) {
  const { data: settingsSnapshot } = useSettings(client)
  const { data: tree } = useQuery({
    queryKey: mailKeys.tree(),
    queryFn: () => loadMailTree(client),
  })
  const { data: reminders } = useQuery({
    queryKey: mailKeys.remindersScoped(null),
    queryFn: () => client.listReminders(null),
  })

  const notificationSettings = settingsSnapshot?.settings.notifications ?? DEFAULT_NOTIFICATIONS
  const badgeSettings = settingsSnapshot?.settings.badge ?? DEFAULT_BADGE
  const notificationsRef = useRef(notificationSettings)
  useEffect(() => {
    notificationsRef.current = notificationSettings
  }, [notificationSettings])

  const branding = useContext(WebInstanceSecurityContext)?.branding
  const baseTitle = resolveWebAppTitle(branding)
  const notificationIcon =
    branding?.appleTouchIconUrl?.trim() ||
    branding?.iconUrl?.trim() ||
    `${import.meta.env.BASE_URL}apple-touch-icon.png`

  const unreadCount = tree ? computeWebBadgeCount(tree.folders, badgeSettings, reminders) : 0
  useEffect(() => {
    document.title = unreadCount > 0 ? `(${unreadCount}) ${baseTitle}` : baseTitle
    return () => {
      document.title = baseTitle
    }
  }, [unreadCount, baseTitle])

  useEffect(() => {
    const stopNewMail = subscribeWebNewMail(client, (mail) => {
      const current = notificationsRef.current
      if (!shouldDeliverNow(current)) return
      const payload = formatWebNewMailNotification(mail, current)
      if (payload) showBrowserNotification(payload, notificationIcon)
    })
    const stopSnooze = client.onSnoozeDue((due) => {
      const current = notificationsRef.current
      if (!shouldDeliverNow(current)) return
      const payload = formatWebSnoozeNotification(due, current)
      if (payload) showBrowserNotification(payload, notificationIcon)
    })
    const stopReminders = client.onRemindersDue((due) => {
      if (browserNotificationPermission() !== 'granted') return
      const current = notificationsRef.current
      const payload = formatWebReminderNotification(due, current)
      if (payload) showBrowserNotification(payload, notificationIcon)
    })
    return () => {
      stopNewMail()
      stopSnooze()
      stopReminders()
    }
  }, [client, notificationIcon])

  return null
}
