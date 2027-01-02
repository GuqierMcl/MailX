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
import { activePushWorker } from './browser-push'
import { watchPushClicks, watchWebNotices } from './web-push-notices'
import { useWatchWebPush } from './web-push-status'
import {
  browserNotificationPermission,
  computeWebBadgeCount,
  formatWebNewMailNotification,
  formatWebReminderNotification,
  formatWebSnoozeNotification,
  type WebNotificationPayload,
} from './web-notification-model'

function focusedQuietly(settings: NotificationSettings): boolean {
  return !settings.whenFocused && typeof document !== 'undefined' &&
    document.visibilityState === 'visible' && document.hasFocus()
}

function shouldDeliverNow(settings: NotificationSettings): boolean {
  return browserNotificationPermission() === 'granted' && !focusedQuietly(settings)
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
    // Mobile browsers may support only persistent notifications. Only the
    // server-claimed, count-only fallback can go through the push worker.
    if (payload.open?.accountId === '' && payload.tag.startsWith('mailx-push-')) {
      void activePushWorker().then(worker => worker?.showNotification(payload.title, {
        body: payload.body, tag: payload.tag,
      })).catch(() => {})
    }
  }
}

/**
 * Keeps the browser tab title unread count (`(N) MailX`) and standard browser
 * `Notification` delivery in sync for the self-hosted Web host.
 */
export function WebNotificationsSync({ client }: { client: MailxClient }) {
  const { token, query: push } = useWatchWebPush()
  const { refetch } = push
  const { data: settingsSnapshot, isError: settingsFailed } = useSettings(client)
  const checked = settingsSnapshot && !settingsFailed && !push.isError && !push.isFetching &&
    push.data?.available && !push.data.browser.failed ? push.data : null
  const pushRef = useRef(checked)
  // The last known binding. Unlike `checked` it survives a failed or pending read.
  const bindingRef = useRef(push.data?.current)
  const settingsReady = !!settingsSnapshot
  const settingsReadyRef = useRef(settingsReady)
  useEffect(() => {
    pushRef.current = checked
    bindingRef.current = push.data?.current
    settingsReadyRef.current = settingsReady
  }, [checked, push.data, settingsReady])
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
    if (!token) return
    const stopNotices = watchWebNotices(client, token,
      () => focusedQuietly(notificationsRef.current),
      () => {
        const status = pushRef.current
        return !!status?.current && status.current.endpointHash === status.browser.hash &&
          notificationsRef.current.enabled && shouldDeliverNow(notificationsRef.current)
      },
      payload => showBrowserNotification(payload, notificationIcon))
    const stopClicks = watchPushClicks(client, token)
    return () => {
      stopNotices()
      stopClicks()
    }
  }, [client, token, notificationIcon])

  useEffect(() => {
    let active = true
    const stopNewMail = subscribeWebNewMail(client, async mail => {
      // The server selected the page path for this session, so a push status that
      // cannot be read must not hide the notice. Never guess the preview choice.
      if (!settingsReadyRef.current) return
      if (bindingRef.current?.sources.some(source => source.accountId === mail.accountId)) {
        // A different device or a 410 may have revoked the cached binding while
        // this tab stayed open.
        const latest = await refetch({ cancelRefetch: false })
        if (!active || latest.isError || !latest.data?.available || latest.data.browser.failed ||
            latest.data.current?.sources.some(source => source.accountId === mail.accountId)) return
      }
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
      active = false
      stopNewMail()
      stopSnooze()
      stopReminders()
    }
  }, [client, notificationIcon, refetch, token])

  return null
}
