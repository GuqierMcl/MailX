import { toast } from '@/components/ui/toast'
import { instanceRpc } from '@/features/web-auth/auth-api'
import { t } from '@/i18n'
import { dispatchWebNotificationOpen, subscribeWebNotice } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'
import { PUSH_SCRIPT, pushServiceWorker } from './browser-push'
import { handlePushCopy } from './web-push-copy'
import type { WebNotificationPayload } from './web-notification-model'

const displayIdPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const pushPrefix = '#mailx-push='
const copyPrefix = 'copy.'
const pendingInboxKey = 'mailx.web-push.pending-inbox'
const inbox = { accountId: '', emailId: null }

function validDisplayId(id: unknown): id is string {
  return typeof id === 'string' && displayIdPattern.test(id)
}

function takePushFragment() {
  if (location.pathname !== '/' || !location.hash.startsWith(pushPrefix)) return
  const target = location.hash.slice(pushPrefix.length)
  history.replaceState(history.state, '', location.pathname + location.search)
  if (target === 'inbox') return { displayId: null, copy: false }
  const copy = target.startsWith(copyPrefix)
  const displayId = copy ? target.slice(copyPrefix.length) : target
  if (validDisplayId(displayId)) return { displayId, copy }
}

// The external login flow must never receive a display ID. Carry only the
// fallback destination through the redirect, scoped to the originating tab.
export function rememberPushInboxForOidc() {
  try {
    if (takePushFragment()) sessionStorage.setItem(pendingInboxKey, '1')
  } catch {
    // Restricted storage must not prevent sign-in.
  }
}

function takePendingInbox() {
  try {
    const pending = sessionStorage.getItem(pendingInboxKey)
    if (pending !== null) sessionStorage.removeItem(pendingInboxKey)
    return pending === '1'
  } catch {
    return false
  }
}

export function watchWebNotices(client: MailxClient, token: string, focusedQuietly: () => boolean,
  canDeliver: () => boolean, show: (payload: WebNotificationPayload) => void) {
  const controller = new AbortController()
  const { signal } = controller
  const seen = new Set<string>()
  async function receive(frame: unknown) {
    if (!frame || typeof frame !== 'object') return
    const { version, decision, displayId } = frame as Record<string, unknown>
    if (version !== 1 || (decision !== 'push' && decision !== 'countOnly') ||
        !validDisplayId(displayId) || seen.has(displayId)) return
    if (seen.size >= 512) seen.delete(seen.values().next().value!)
    seen.add(displayId)
    const input = { displayId }
    if (focusedQuietly()) {
      await instanceRpc(token, { command: 'instance_ack_web_push_focus', input }, signal)
      return
    }
    if (decision !== 'countOnly' || !canDeliver()) return
    const { count } = await instanceRpc<{ count: number | null }>(token, { command: 'instance_claim_web_notice', input }, signal)
    if (signal.aborted || !canDeliver() || count == null || !Number.isSafeInteger(count) || count < 1 || count > 500) return
    show({ title: 'MailX', body: t('notifications:newMail', { count }), tag: `mailx-push-${displayId}`, open: inbox })
  }
  const stop = subscribeWebNotice(client, frame => { void receive(frame).catch(() => {}) })
  return () => {
    controller.abort()
    stop?.()
  }
}

type ClickTarget = { emailId: string | null; accountId: string | null }

export function watchPushClicks(client: MailxClient, token: string) {
  let active = true
  let lastClick: AbortController | undefined
  async function open(displayId: string | null, action: 'open' | 'copy' | 'offer' = 'open') {
    lastClick?.abort()
    if (displayId === null) {
      dispatchWebNotificationOpen(inbox)
      return
    }
    lastClick = new AbortController()
    const { signal } = lastClick
    // Safari can focus a tab before restoring its layout. Opening the reader
    // while hidden can immediately fold it back up. Revalidate once visible.
    if (document.visibilityState === 'hidden') {
      document.addEventListener('visibilitychange', () => {
        void open(displayId, action === 'open' ? 'open' : 'offer')
      }, { once: true, signal })
      return
    }
    if (action !== 'open') {
      handlePushCopy(client, token, { displayId, controller: lastClick, action, openMail: () => void open(displayId) })
      return
    }
    try {
      const { accountId, emailId } = await instanceRpc<ClickTarget>(token, {
        command: 'instance_resolve_web_push_click', input: { displayId },
      }, signal)
      if (signal.aborted) return
      dispatchWebNotificationOpen(accountId && emailId ? { accountId, emailId } : inbox)
    } catch {
      if (!signal.aborted) toast.error(t('settings:webPush.reconnect'))
    }
  }
  const onMessage = (event: MessageEvent) => {
    const source = event.source
    if (event.origin !== location.origin || !source || !('scriptURL' in source) ||
        source.scriptURL !== new URL(PUSH_SCRIPT, location.origin).href) return
    const { type, displayId } = event.data ?? {}
    if (type === 'mailx-push-probe' || type === 'mailx-push-inbox-probe' || type === 'mailx-push-copy-probe') {
      event.ports[0]?.postMessage('ready')
    }
    if (type === 'mailx-push-copy' && event.isTrusted && validDisplayId(displayId)) void open(displayId, 'copy')
    if (type === 'mailx-push-click' && (displayId === null || validDisplayId(displayId))) void open(displayId)
  }
  const worker = pushServiceWorker()
  worker?.addEventListener('message', onMessage)
  // Leave the fragment available until the authenticated workbench is mounted.
  queueMicrotask(() => {
    if (!active || location.pathname !== '/') return
    const pendingInbox = takePendingInbox()
    const target = takePushFragment()
    if (target) void open(target.displayId, target.copy ? 'offer' : 'open')
    else if (pendingInbox) void open(null)
  })
  return () => {
    active = false
    lastClick?.abort()
    worker?.removeEventListener('message', onMessage)
  }
}
