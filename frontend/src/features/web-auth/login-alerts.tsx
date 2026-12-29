import { useCallback, useContext, useEffect, useEffectEvent, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { subscribeWebInitialOpen, subscribeWebSessionEvents } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'
import { acknowledgeLoginAlert, claimLoginAlert, type LoginAlert } from './auth-api'
import { LoginHistoryDialog } from './login-history'
import { deviceName } from './session-format'
import { canShowAlert, useLoginAlertSurface } from './use-login-alert-surface'
import { HistoryAlertContext, WebSessionContext } from './web-instance-security-context'

// Open history inside the settings dialog tree, so the two focus traps nest.
export function SettingsLoginAlertSlot() {
  const setSettings = useContext(HistoryAlertContext)?.setSettings
  const [history, setHistory] = useState<string | null>(null)
  const slot = useCallback((element: HTMLDivElement | null) => {
    setSettings?.(element && { element, review: setHistory })
  }, [setSettings])
  return <>
    <div ref={slot} className="shrink-0 empty:hidden" />
    {history && <LoginHistoryDialog highlight={history} close={() => setHistory(null)} />}
  </>
}

export function WebLoginAlerts({ client }: { client: MailxClient }) {
  const session = useContext(WebSessionContext)
  return session && <Alerts key={session.sessionGeneration} client={client} />
}

function Alerts({ client }: { client: MailxClient }) {
  const { t, i18n } = useTranslation('settings')
  const slots = useContext(HistoryAlertContext)
  const target = slots?.target ?? slots?.settings
  const available = useLoginAlertSurface(target)
  const canDisplay = useEffectEvent(() => canShowAlert(target))
  const [banner, setBanner] = useState<LoginAlert | null>(null)
  const [pending, setPending] = useState<string | null>(null)
  const [history, setHistory] = useState<string | null>(null)
  const wakeUp = useRef<(() => void) | null>(null)
  // Keep session activity and history current even when another dialog prevents delivery.
  useEffect(() => {
    const changed = () => window.dispatchEvent(new Event('mailx:web-sessions-changed'))
    const reconcile = () => { changed(); wakeUp.current?.() }
    const unsubscribe = subscribeWebSessionEvents(client, reconcile, changed)
    const initial = subscribeWebInitialOpen(client, reconcile)
    const resync = client.onResync(reconcile)
    return () => { unsubscribe(); initial?.(); resync() }
  }, [client])
  useEffect(() => {
    if (!available) return
    const controller = new AbortController()
    const { signal } = controller
    let timer: number | undefined
    let busy = false
    let queued = false
    let backoff = 2000
    function schedule(delay: number) {
      window.clearTimeout(timer)
      timer = window.setTimeout(wake, delay)
    }
    function wake() {
      if (signal.aborted || !canDisplay()) return
      if (busy) {
        queued = true
        return
      }
      window.clearTimeout(timer)
      busy = true
      void run()
    }
    async function run() {
      // Stay well inside the 20-second lease, including after a suspended tab resumes.
      const attempt = new AbortController()
      const cancel = () => attempt.abort()
      signal.addEventListener('abort', cancel, { once: true })
      const started = Date.now()
      const timeout = window.setTimeout(cancel, 10_000)
      try {
        // This effect only sees pending after React has committed the banner.
        // Retry a lost acknowledgement with the same lease before claiming again.
        if (pending) {
          await acknowledgeLoginAlert(pending, attempt.signal)
          if (!signal.aborted) setPending(null)
          return
        }
        const { alert, retryAfter } = await claimLoginAlert(attempt.signal)
        if (signal.aborted) return
        if (attempt.signal.aborted || Date.now() - started >= 10_000) {
          // A different tab may already have taken over and shown this batch.
          schedule(0)
        } else if (alert && canDisplay()) {
          setBanner(alert)
          setPending(alert.claimId)
          return
        } else if (retryAfter) schedule(retryAfter * 1000)
        backoff = 2000
      } catch {
        if (signal.aborted) return
        schedule(backoff)
        backoff = Math.min(backoff * 2, 60000)
      } finally {
        window.clearTimeout(timeout)
        signal.removeEventListener('abort', cancel)
      }
      busy = false
      if (queued) {
        queued = false
        wake()
      }
    }
    wakeUp.current = wake
    window.addEventListener('focus', wake)
    window.addEventListener('online', wake)
    queueMicrotask(wake)
    return () => {
      controller.abort()
      window.clearTimeout(timer)
      wakeUp.current = null
      window.removeEventListener('focus', wake)
      window.removeEventListener('online', wake)
    }
  }, [available, pending])

  const review = () => {
    if (!banner) return
    // Reuse an open dialog, then prefer the account page so its summary stays in sync.
    const reviewHistory = slots?.target?.review ?? slots?.accountReview.current ?? slots?.settings?.review ?? setHistory
    reviewHistory(banner.id)
    setBanner(null)
  }
  const inSettings = !!slots?.settings && !slots.target
  const notice = available && banner && (inSettings ? <aside role="status"
    className="mx-6 mb-3 flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 rounded-lg bg-muted px-3 py-2 text-xs">
    <div className="min-w-0 flex-1 basis-48 wrap-anywhere select-text">
      <strong>{banner.count === 1 ? t('webLoginNew') : t('webLoginMany', { total: banner.count })}</strong>
      <div className="text-muted-foreground">
        {deviceName(banner, t('webNotRecorded'))} · {banner.loginIp || t('webNotRecorded')} · {new Date(banner.at * 1000).toLocaleString(i18n.language)}
      </div>
    </div>
    <div className="ml-auto flex items-center gap-2">
      <Button variant="link" size="sm" className="border-0 px-0" onClick={review}>{t('webLoginReview')}</Button>
      <Button variant="ghost" size="icon-sm" aria-label={t('webLoginDismiss')} onClick={() => setBanner(null)}>
        <HugeiconsIcon icon={Cancel01Icon} aria-hidden />
      </Button>
    </div>
  </aside> : <aside role="status"
      className={target ? 'border-t pt-2 text-xs' : 'fixed right-4 bottom-4 z-[80] w-[min(22rem,calc(100vw-2rem))] rounded-xl border bg-popover p-4 text-sm text-popover-foreground shadow-lg'}>
      <strong>{banner.count === 1 ? t('webLoginNew') : t('webLoginMany', { total: banner.count })}</strong>
      <div className="mt-1.5 select-text [overflow-wrap:anywhere]">
        {deviceName(banner, t('webNotRecorded'))} · {banner.loginMethod === 'oidc' ? 'OIDC' : t('webLocalPassword')}
        <div className="text-xs text-muted-foreground">
          {banner.loginIp || t('webNotRecorded')} · {new Date(banner.at * 1000).toLocaleString(i18n.language)}
        </div>
      </div>
      <div className={target ? 'mt-1 flex flex-wrap justify-end gap-1' : 'mt-3 flex flex-wrap justify-end gap-1'}>
        <Button variant="ghost" size="sm" onClick={() => setBanner(null)}>{t('webLoginDismiss')}</Button>
        <Button size="sm" onClick={review}>{t('webHistoryOpen')}</Button>
      </div>
    </aside>)
  return <>
    {target ? createPortal(notice, target.element) : notice}
    {history && <LoginHistoryDialog highlight={history} close={() => setHistory(null)} />}
  </>
}
