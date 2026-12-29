import { type ComponentProps, useCallback, useContext, useEffect, useImperativeHandle, useLayoutEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { SettingsGroup, SettingsRow } from '@/features/settings/settings-layout'
import { loginHistory, type LoginPage } from './auth-api'
import { HistoryEvents } from './history-events'
import { HistoryAlertContext } from './web-instance-security-context'

type Filters = { days: string; kind: string; method: string }
const defaultFilters: Filters = { days: '90', kind: 'all', method: 'all' }
const failedLastWeek: Filters = { ...defaultFilters, days: '7', kind: 'failure' }
const historyLink = 'gap-1 border-0 px-0 text-muted-foreground hover:text-foreground focus-visible:text-foreground focus-visible:underline focus-visible:ring-0'

function HistoryFilter(props: ComponentProps<'select'>) {
  return <div className="relative min-w-0">
    <select {...props} className="block h-[35px] w-full appearance-none rounded-md border bg-background pl-2.5 pr-8 text-xs max-[22rem]:pl-1.5 max-[22rem]:pr-6" />
    <HugeiconsIcon icon={ArrowDown01Icon} aria-hidden
      className="pointer-events-none absolute top-1/2 right-2.5 size-3.5 -translate-y-1/2 text-muted-foreground max-[22rem]:right-1.5" />
  </div>
}

type PublishSummary = (result: LoginPage, unfiltered: boolean) => void

// Failed attempts and expirations don't always produce a session event.
function watchHistory(check: () => void) {
  const visible = () => { if (!document.hidden) check() }
  const timer = window.setInterval(visible, 60_000)
  window.addEventListener('mailx:web-sessions-changed', visible)
  window.addEventListener('focus', visible)
  window.addEventListener('online', visible)
  document.addEventListener('visibilitychange', visible)
  return () => {
    window.clearInterval(timer)
    window.removeEventListener('mailx:web-sessions-changed', visible)
    window.removeEventListener('focus', visible)
    window.removeEventListener('online', visible)
    document.removeEventListener('visibilitychange', visible)
  }
}

function hasFilters(filters: Filters) {
  return filters.days !== defaultFilters.days || filters.kind !== defaultFilters.kind || filters.method !== defaultFilters.method
}

function useHistoryPages(initialFilters: Filters, onSummary?: PublishSummary) {
  const [filters, setFilters] = useState(initialFilters)
  const [page, setPage] = useState<LoginPage | null>(null)
  const [preview, setPreview] = useState<LoginPage | null>(null)
  const [request, setRequest] = useState<{ cursor: string } | null>({ cursor: '' })
  const [failed, setFailed] = useState(false)
  const list = useRef<HTMLDivElement>(null)
  // Only a newer first page can supersede a preview. Pagination updates the
  // summary too, but says nothing about changes at the top of the list.
  const sequence = useRef(0)
  const firstPage = useRef(0)
  const published = useRef(0)
  const publish = useCallback((id: number, result: LoginPage, source: 'first' | 'more' | 'preview') => {
    if (source !== 'more' && id > firstPage.current) {
      firstPage.current = id
      setPreview(source === 'preview' ? result : null)
    }
    if (id < published.current) return
    published.current = id
    onSummary?.(result, source !== 'more' && !hasFilters(filters))
  }, [filters, onSummary])
  useEffect(() => {
    if (!request) return
    const id = ++sequence.current
    const controller = new AbortController()
    const query = request.cursor ? { ...filters, cursor: request.cursor } : filters
    void loginHistory(query, controller.signal).then(result => {
      if (controller.signal.aborted) return
      publish(id, result, request.cursor ? 'more' : 'first')
      setPage(previous => {
        if (!previous || !request.cursor) return result
        const byId = new Map(previous.events.map(item => [item.id, item]))
        result.events.forEach(item => byId.set(item.id, item))
        return { ...result, events: [...byId.values()] }
      })
      setRequest(null)
    }).catch(() => { if (!controller.signal.aborted) setFailed(true) })
    return () => controller.abort()
  }, [filters, request, publish])

  // Session notifications include renames and reconnects. Check the filtered first
  // page without replacing the reader's rows, scroll position or pagination cursor.
  useEffect(() => {
    let controller: AbortController | undefined
    const stop = watchHistory(() => {
      const id = ++sequence.current
      controller?.abort()
      controller = new AbortController()
      const { signal } = controller
      void loginHistory(filters, signal).then(result => {
        if (signal.aborted) return
        publish(id, result, 'preview')
      }).catch(() => { /* Keep the current list and retry on the next check. */ })
    })
    return () => {
      controller?.abort()
      stop()
    }
  }, [filters, publish])

  const load = useCallback((cursor: string) => {
    setFailed(false)
    setRequest({ cursor })
  }, [])
  const change = useCallback((next: Filters) => {
    setFilters(next)
    setPage(null)
    setPreview(null)
    if (list.current) list.current.scrollTop = 0
    load('')
  }, [load])
  function refresh() {
    if (!preview) return
    setRequest(null)
    setFailed(false)
    setPage(preview)
    setPreview(null)
    if (list.current) list.current.scrollTop = 0
  }
  const hasUpdates = page && preview?.events.some(item =>
    !page.events.some(old => old.id === item.id && old.count >= item.count))
  return { filters, change, page, list, request, failed, load, hasUpdates, refresh }
}

export function LoginHistoryDialog({ close, highlight, initialFilters = defaultFilters, onSummary }: {
  close: () => void; highlight?: string; initialFilters?: Filters; onSummary?: PublishSummary
}) {
  const { t } = useTranslation('settings')
  const { filters, change: applyFilters, page, list, request, failed, load, hasUpdates, refresh } = useHistoryPages(
    highlight ? { ...defaultFilters, kind: 'success' } : initialFilters,
    onSummary,
  )
  const range = useRef<HTMLSelectElement>(null)
  const pendingFocus = useRef<number | null>(null)
  const [highlighted, setHighlighted] = useState(highlight)
  const setTarget = useContext(HistoryAlertContext)?.setTarget
  const change = useCallback((next: Filters) => {
    pendingFocus.current = null
    applyFilters(next)
  }, [applyFilters])
  // Keep the alert inside the modal focus trap and out of the scrolling list.
  const alertSlot = useCallback((element: HTMLDivElement | null) => {
    setTarget?.(element && { element, review(id) {
      setHighlighted(id)
      change({ ...defaultFilters, kind: 'success' })
      range.current?.focus()
    } })
  }, [change, setTarget])
  const filtered = hasFilters(filters)
  function reset() {
    change(defaultFilters)
    range.current?.focus()
  }
  const events = page?.events ?? []
  const next = page?.nextCursor
  const loading = !!request && !failed
  const footer = useRef<HTMLDivElement>(null)
  function loadFromFooter(cursor: string) {
    if (loading) return
    pendingFocus.current = events.length
    list.current?.focus({ preventScroll: true })
    load(cursor)
  }
  useLayoutEffect(() => {
    if (loading || pendingFocus.current === null) return
    const index = pendingFocus.current
    pendingFocus.current = null
    // A slow page must not take focus back from a filter or another control.
    if (!list.current || document.activeElement !== list.current) return
    const firstNew = list.current.querySelectorAll('li')[index]
    const target = firstNew ?? footer.current?.querySelector('button') ?? footer.current
    target?.focus({ preventScroll: true })
  }, [loading, list])
  return <Dialog open onOpenChange={open => { if (!open) close() }}>
    <DialogContent className="flex h-[calc(100dvh-2rem)] max-h-[896px] flex-col gap-3 overflow-y-auto p-4 sm:max-w-xl sm:p-6">
      <DialogHeader className="shrink-0 pr-7">
        <div className="flex min-h-6 flex-wrap items-center gap-x-3">
          <DialogTitle>{t('webHistoryTitle')}</DialogTitle>
          <div aria-live="polite">
            {hasUpdates && <Button variant="link" size="sm" className={historyLink} onClick={() => {
              pendingFocus.current = null
              refresh()
              list.current?.focus({ preventScroll: true })
            }}>{t('webHistoryRefresh')}</Button>}
          </div>
        </div>
        <DialogDescription>{t('webHistoryHelp')}</DialogDescription>
      </DialogHeader>
      <div className="grid shrink-0 grid-cols-2 items-center gap-2 sm:grid-cols-[repeat(3,minmax(0,1fr))_3rem]">
        <HistoryFilter ref={range} aria-label={t('webHistoryRange')} value={filters.days} onChange={e => change({ ...filters, days: e.target.value })}>
          <option value="1">{t('webHistoryDay')}</option>
          <option value="7">{t('webHistoryWeek')}</option>
          <option value="30">{t('webHistoryMonth')}</option>
          <option value="90">{t('webHistoryQuarter')}</option>
        </HistoryFilter>
        <HistoryFilter aria-label={t('webHistoryKind')} value={filters.kind} onChange={e => change({ ...filters, kind: e.target.value })}>
          <option value="all">{t('webHistoryAll')}</option>
          <option value="success">{t('webHistorySuccess')}</option>
          <option value="failure">{t('webHistoryFailure')}</option>
          <option value="limited">{t('webHistoryLimitedFilter')}</option>
          <option value="ended">{t('webHistoryEnd')}</option>
        </HistoryFilter>
        <HistoryFilter aria-label={t('webHistoryMethod')} value={filters.method} onChange={e => change({ ...filters, method: e.target.value })}>
          <option value="all">{t('webHistoryAllMethods')}</option>
          <option value="local">{t('webLocalPassword')}</option>
          <option value="oidc">OIDC</option>
        </HistoryFilter>
        {filtered && <Button variant="link" className={historyLink + ' justify-self-end'} onClick={reset}>{t('webHistoryResetFilters')}</Button>}
      </div>
      <div ref={list} role="region" tabIndex={0} aria-label={t('webHistoryTitle')} aria-busy={loading}
        className="min-h-28 flex-1 overflow-y-auto overscroll-contain scroll-pt-8 focus-visible:outline-ring">
        <HistoryEvents events={events} hasMore={!!next} highlight={highlighted} />
        <div ref={footer} tabIndex={-1} className="flex min-h-21 flex-col items-center gap-1 py-3 text-xs text-muted-foreground" role="status">
          {!!events.length && <span>{t(next ? 'webHistoryLoaded' : 'webHistoryComplete', { count: events.length })}</span>}
          {request && !failed && <Delayed>{t('webHistoryLoading')}</Delayed>}
          {request && failed && <>
            <ErrorNotice message={t('webHistoryError')} />
            <Button variant="link" className={historyLink} onClick={() => loadFromFooter(request.cursor)}>{t('webHistoryRetry')}</Button>
          </>}
          {!request && !events.length && <>
            {t('webHistoryEmpty')}
            {filtered && <Button variant="link" className={historyLink} onClick={reset}>{t('webHistoryClearFilters')}</Button>}
          </>}
          {!request && next && <Button variant="link" className={historyLink + ' h-10 w-full'} onClick={() => loadFromFooter(next)}>
            <HugeiconsIcon icon={ArrowDown01Icon} aria-hidden />{t('webHistoryMore')}
          </Button>}
        </div>
      </div>
      <div ref={alertSlot} className="shrink-0 empty:hidden" />
    </DialogContent>
  </Dialog>
}

export function LoginHistory({ revision }: { revision: number }) {
  const { t, i18n } = useTranslation('settings')
  const alerts = useContext(HistoryAlertContext)
  const [open, setOpen] = useState<{ initialFilters?: Filters; highlight?: string } | null>(null)
  useImperativeHandle(alerts?.accountReview, () => (id: string) => setOpen({ highlight: id }), [])
  const paused = !!alerts?.target || !!open
  const [page, setPage] = useState<(Pick<LoginPage, 'lastLoginAt' | 'failedLastWeek'> & { hasRecords: boolean }) | null>(null)
  const [error, setError] = useState(false)
  const [reload, setReload] = useState(0)
  const publish = useCallback<PublishSummary>(({ lastLoginAt, failedLastWeek, events }, unfiltered) => {
    setPage(previous => ({
      lastLoginAt, failedLastWeek,
      // An empty filtered page cannot establish that the entire history is empty.
      hasRecords: !!events.length || !!failedLastWeek || (!unfiltered && !!previous?.hasRecords),
    }))
    setError(false)
  }, [])
  useEffect(() => {
    if (paused) return
    let controller: AbortController | undefined
    function refresh() {
      controller?.abort()
      controller = new AbortController()
      const { signal } = controller
      void loginHistory({}, signal).then(result => {
        if (!signal.aborted) publish(result, true)
      }).catch(() => { if (!signal.aborted) setError(true) })
    }
    if (!document.hidden) refresh()
    const stop = watchHistory(refresh)
    return () => {
      controller?.abort()
      stop()
    }
  }, [reload, revision, paused, publish])
  const latest = !page
    ? (error
      ? <span role="alert">{t('webHistoryError')}</span>
      : <div className="min-h-5"><Delayed>{t('webHistoryLoading')}</Delayed></div>)
    : page.lastLoginAt != null ? t('webHistoryLatest', { time: new Date(page.lastLoginAt * 1000).toLocaleString(i18n.language) })
    : t(page.hasRecords ? 'webHistoryNoSuccess' : 'webHistoryNoRecords')
  return <SettingsGroup title={t('webHistoryTitle')} anchor="webAccount.history">
    <SettingsRow label={latest}
      description={(page || error) && <>
        {page && (page.failedLastWeek > 0
          ? <Button variant="link" size="sm" className="-my-0.5 border-0 px-0 text-destructive focus-visible:underline focus-visible:ring-0"
              onClick={() => setOpen({ initialFilters: failedLastWeek })}>{t('webHistoryFailures', { count: page.failedLastWeek })}</Button>
          : t('webHistoryNoFailures'))}
        {error && <span role={page ? 'alert' : undefined} className="block">
          {page && <>{t('webHistoryError')} </>}
          <Button variant="link" size="sm" className={historyLink} onClick={() => setReload(n => n + 1)}>{t('webHistoryRetry')}</Button>
        </span>}
      </>}>
      <Button variant="link" className={historyLink} onClick={() => setOpen({ initialFilters: defaultFilters })}>
        {t('webHistoryViewAll')}<HugeiconsIcon icon={ArrowRight01Icon} aria-hidden />
      </Button>
    </SettingsRow>
    {open && <LoginHistoryDialog {...open} onSummary={publish} close={() => setOpen(null)} />}
  </SettingsGroup>
}
