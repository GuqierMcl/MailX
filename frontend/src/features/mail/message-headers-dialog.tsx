import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowDown01Icon,
  Clock01Icon,
  Copy01Icon,
  GlobalIcon,
  Search01Icon,
  Shield01Icon,
  SourceCodeIcon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import type {
  AuthCheckResult,
  AuthMechanismStatus,
  EmailHeaderInsights,
  EmailSummary,
} from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { toast } from '@/components/ui/toast'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { formatFullTime } from './format'
import {
  filterRawHeaders,
  formatHopDelta,
  useEmailHeaderInsights,
} from './use-email-header-insights'

export type MessageHeadersDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  client: MailxClient
  summary: EmailSummary | null
  bodyReloadVersion?: number
  downloading?: boolean
  onDownload?: () => void
}

function copyClipboardText(text: string, successMessage: string, onSuccess?: () => void) {
  const clipboard = globalThis.navigator?.clipboard
  if (!clipboard?.writeText) {
    toast.error(t('mail:headersCopyFailed'))
    return
  }
  void clipboard.writeText(text).then(
    () => {
      onSuccess?.()
      toast.success(successMessage)
    },
    () => { toast.error(t('mail:headersCopyFailed')) },
  )
}

function authBadgeClass(status: AuthMechanismStatus): string {
  switch (status) {
    case 'pass':
      return 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
    case 'fail':
    case 'permerror':
      return 'bg-destructive/12 text-destructive'
    case 'softfail':
    case 'temperror':
      return 'bg-amber-500/12 text-amber-700 dark:text-amber-300'
    default:
      return 'bg-muted text-muted-foreground'
  }
}

function AuthBadge({ label, result }: { label: string; result: AuthCheckResult }) {
  const statusText = t(`mail:headersAuthStatus_${result.status}`)
  return (
    <span
      className={cn(
        'inline-flex max-w-full items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium',
        authBadgeClass(result.status),
      )}
      title={result.detail ? `${label}: ${statusText} (${result.detail})` : `${label}: ${statusText}`}
    >
      <span className="shrink-0 font-semibold">{label}</span>
      <span className="shrink-0">{statusText}</span>
      {result.detail && (
        <span className="min-w-0 truncate opacity-80">· {result.detail}</span>
      )}
    </span>
  )
}

function HeadersInspectorContent({
  client,
  summary,
  bodyReloadVersion = 0,
  downloading = false,
  onDownload,
}: {
  client: MailxClient
  summary: EmailSummary
  bodyReloadVersion?: number
  downloading?: boolean
  onDownload?: () => void
}) {
  useTranslation()
  const [filterText, setFilterText] = useState('')
  const [copiedRaw, setCopiedRaw] = useState(false)
  const [hopsOpen, setHopsOpen] = useState<boolean | null>(null)

  useEffect(() => {
    if (!copiedRaw) return
    const timer = window.setTimeout(() => setCopiedRaw(false), 1500)
    return () => window.clearTimeout(timer)
  }, [copiedRaw])

  const query = useEmailHeaderInsights(
    client,
    summary.id,
    summary.bodyState,
    bodyReloadVersion,
    true,
  )

  if (query.isPending) {
    return (
      <div className="flex flex-col gap-3" role="status" aria-label={t('mail:loadingMail')}>
        <Skeleton className="h-24 w-full rounded-lg" />
        <Skeleton className="h-36 w-full rounded-lg" />
      </div>
    )
  }

  if (query.isError) {
    return (
      <ErrorNotice
        message={t('mail:headersLoadFailed')}
        detail={errorText(query.error)}
        actionLabel={t('mail:retry')}
        onAction={() => { void query.refetch() }}
      />
    )
  }

  const insights: EmailHeaderInsights = query.data
  if (!insights.available) {
    return (
      <div className="flex flex-col items-start gap-2.5 rounded-lg bg-muted/40 p-4">
        <div className="text-sm font-medium text-foreground">{t('mail:headersNeedBodyTitle')}</div>
        <p className="text-xs text-muted-foreground">{t('mail:headersNeedBodyDescription')}</p>
        {onDownload && !summary.localOnly && (
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={downloading}
            onClick={onDownload}
          >
            {t(downloading ? 'mail:headersDownloadingBody' : 'mail:headersDownloadBody')}
          </Button>
        )}
      </div>
    )
  }

  const hasAuth = Boolean(insights.auth.spf || insights.auth.dkim || insights.auth.dmarc)
  const showHops = hopsOpen ?? insights.hops.length <= 6
  const filteredRaw = filterRawHeaders(insights.rawHeaders, filterText)

  const handleCopyRaw = () => {
    copyClipboardText(insights.rawHeaders, t('mail:headersRawCopied'), () => setCopiedRaw(true))
  }

  return (
    <div className="flex min-h-0 flex-col gap-3.5 overflow-y-auto pr-0.5">
      {/* Section 1: Source, Sender Timezone & Authentication Summary */}
      <section className="flex flex-col gap-2.5 rounded-lg bg-muted/40 p-3">
        <div className="text-[11px] font-medium tracking-wide text-muted-foreground">
          {t('mail:headersSectionSummary')}
        </div>

        <dl className="grid grid-cols-[max-content_minmax(0,1fr)] items-start gap-x-3 gap-y-2 text-xs">
          {/* Sender local time & timezone */}
          {insights.senderDate && (
            <>
              <dt className="flex items-center gap-1.5 text-muted-foreground">
                <HugeiconsIcon icon={Clock01Icon} className="size-3.5 shrink-0" aria-hidden />
                <span>{t('mail:headersSenderTime')}</span>
              </dt>
              <dd className="min-w-0 text-foreground tabular-nums select-text">
                {insights.senderDate.localZoneKnown ? (
                  <span>
                    {insights.senderDate.senderLocalTime}{' '}
                    <span className="font-medium text-muted-foreground">({insights.senderDate.utcOffsetLabel})</span>
                  </span>
                ) : (
                  <span className="text-muted-foreground">
                    {t('mail:headersSenderTimeUnknownZone', { utc: formatFullTime(insights.senderDate.sentAtUtc) })}
                  </span>
                )}
              </dd>
            </>
          )}

          {/* Origin / Delivery source */}
          <dt className="flex items-center gap-1.5 text-muted-foreground">
            <HugeiconsIcon icon={GlobalIcon} className="size-3.5 shrink-0" aria-hidden />
            <span>{t('mail:headersOrigin')}</span>
          </dt>
          <dd className="flex min-w-0 flex-col gap-1">
            {insights.origin.kind === 'clientIp' && insights.origin.clientIp ? (
              <>
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="font-mono font-medium text-foreground tabular-nums select-text">
                    {t('mail:headersOriginClientIp', { ip: insights.origin.clientIp })}
                  </span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    aria-label={t('mail:headersCopyIp', { ip: insights.origin.clientIp })}
                    onClick={() => copyClipboardText(insights.origin.clientIp!, t('mail:headersIpCopied'))}
                  >
                    <HugeiconsIcon icon={Copy01Icon} className="size-3" />
                  </Button>
                </div>
                <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] text-muted-foreground">
                  {insights.origin.clientIpHeader && (
                    <span>{t('mail:headersOriginClientIpSource', { header: insights.origin.clientIpHeader })}</span>
                  )}
                  {insights.origin.relayProvider && (
                    <span>· {t('mail:headersOriginProvider', { provider: insights.origin.relayProvider })}</span>
                  )}
                </div>
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  {t('mail:headersOriginClientIpHint')}
                </p>
              </>
            ) : insights.origin.kind === 'providerRelay' ? (
              <>
                <div className="font-medium text-foreground select-text">
                  {insights.origin.relayProvider
                    ? t('mail:headersOriginProvider', { provider: insights.origin.relayProvider })
                    : insights.origin.relayHost
                      ? t('mail:headersOriginHost', { host: insights.origin.relayHost })
                      : t('mail:headersOriginUnavailable')}
                </div>
                {insights.origin.relayProvider && insights.origin.relayHost && (
                  <div className="font-mono text-[11px] text-muted-foreground select-text">
                    {insights.origin.relayHost}
                  </div>
                )}
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  {t('mail:headersOriginRelayHint')}
                </p>
              </>
            ) : (
              <span className="text-muted-foreground">{t('mail:headersOriginUnavailable')}</span>
            )}
          </dd>

          {/* SPF / DKIM / DMARC */}
          <dt className="flex items-center gap-1.5 text-muted-foreground">
            <HugeiconsIcon icon={Shield01Icon} className="size-3.5 shrink-0" aria-hidden />
            <span>{t('mail:headersAuth')}</span>
          </dt>
          <dd className="flex min-w-0 flex-col gap-1">
            {hasAuth ? (
              <>
                <div className="flex flex-wrap items-center gap-1.5">
                  {insights.auth.spf && <AuthBadge label="SPF" result={insights.auth.spf} />}
                  {insights.auth.dkim && <AuthBadge label="DKIM" result={insights.auth.dkim} />}
                  {insights.auth.dmarc && <AuthBadge label="DMARC" result={insights.auth.dmarc} />}
                </div>
                {insights.auth.authservId && (
                  <div className="text-[11px] text-muted-foreground select-text">
                    {t('mail:headersAuthVerifiedBy', { server: insights.auth.authservId })}
                  </div>
                )}
              </>
            ) : (
              <span className="text-muted-foreground">{t('mail:headersAuthNoRecords')}</span>
            )}
          </dd>

          {/* Key metadata */}
          {insights.messageId && (
            <>
              <dt className="text-muted-foreground">{t('mail:headersMessageId')}</dt>
              <dd className="flex min-w-0 items-center gap-1">
                <span className="min-w-0 flex-1 truncate font-mono text-[11px] text-foreground/85 select-text" title={insights.messageId}>
                  {insights.messageId}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t('mail:headersCopyMessageId')}
                  onClick={() => copyClipboardText(insights.messageId!, t('mail:headersMessageIdCopied'))}
                >
                  <HugeiconsIcon icon={Copy01Icon} className="size-3" />
                </Button>
              </dd>
            </>
          )}
          {insights.returnPath && (
            <>
              <dt className="text-muted-foreground">{t('mail:headersReturnPath')}</dt>
              <dd className="min-w-0 break-all font-mono text-[11px] text-foreground/85 select-text">
                {insights.returnPath}
              </dd>
            </>
          )}
          {insights.userAgent && (
            <>
              <dt className="text-muted-foreground">{t('mail:headersUserAgent')}</dt>
              <dd className="min-w-0 break-words text-[11px] text-foreground/85 select-text">
                {insights.userAgent}
              </dd>
            </>
          )}
        </dl>
      </section>

      {/* Section 2: Chronological Received Hops */}
      {insights.hops.length > 0 && (
        <section className="flex flex-col gap-2">
          <button
            type="button"
            aria-expanded={showHops}
            onClick={() => setHopsOpen(!showHops)}
            className="flex w-full cursor-pointer items-center justify-between rounded-md px-1 py-0.5 text-left text-xs font-medium text-foreground/90 transition-colors hover:bg-muted/50 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
          >
            <span>{t('mail:headersSectionHops', { count: insights.hops.length })}</span>
            <HugeiconsIcon
              icon={ArrowDown01Icon}
              className={cn('size-3.5 text-muted-foreground transition-transform duration-150', showHops && 'rotate-180')}
              aria-hidden
            />
          </button>
          {showHops && (
            <div className="flex flex-col gap-1.5 rounded-lg bg-muted/35 p-2.5">
              {insights.hopsTruncated && (
                <p className="text-[11px] text-muted-foreground">{t('mail:headersHopsTruncated')}</p>
              )}
              <ol className="flex flex-col gap-1.5">
                {insights.hops.map((hop, index) => {
                  const prev = index > 0 ? insights.hops[index - 1] : null
                  const delta = prev && hop.hop === prev.hop + 1
                    ? formatHopDelta(prev.timestampUtc, hop.timestampUtc)
                    : null
                  const routeLabel = hop.fromHost && hop.byHost
                    ? t('mail:headersHopFromBy', { from: hop.fromHost, by: hop.byHost })
                    : (hop.fromHost ?? hop.byHost ?? '—')
                  return (
                    <li key={`${hop.hop}:${index}`} className="flex flex-col gap-0.5 rounded-md bg-background/70 px-2.5 py-1.5 text-[11px]">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span className="shrink-0 font-mono font-semibold text-muted-foreground tabular-nums">
                            {t('mail:headersHopLabel', { hop: hop.hop })}
                          </span>
                          <span className="min-w-0 break-all font-mono text-foreground select-text">
                            {routeLabel}
                          </span>
                        </div>
                        {delta && (
                          <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground tabular-nums">
                            {delta}
                          </span>
                        )}
                      </div>
                      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-muted-foreground">
                        {hop.ip && (
                          <button
                            type="button"
                            onClick={() => copyClipboardText(hop.ip!, t('mail:headersIpCopied'))}
                            title={t('mail:headersCopyIp', { ip: hop.ip })}
                            className="inline-flex cursor-pointer items-center gap-1 font-mono tabular-nums transition-colors hover:text-foreground"
                          >
                            <span>{hop.ip}</span>
                            <HugeiconsIcon icon={Copy01Icon} className="size-2.5 opacity-70" aria-hidden />
                          </button>
                        )}
                        {hop.withProtocol && (
                          <span className="font-mono uppercase">{hop.withProtocol}</span>
                        )}
                        {hop.timestampUtc && (
                          <span className="tabular-nums select-text">{formatFullTime(hop.timestampUtc)}</span>
                        )}
                      </div>
                    </li>
                  )
                })}
              </ol>
            </div>
          )}
        </section>
      )}

      {/* Section 3: Searchable Raw Headers */}
      <section className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 text-xs font-medium text-foreground/90">
            <HugeiconsIcon icon={SourceCodeIcon} className="size-3.5 text-muted-foreground" aria-hidden />
            <span>{t('mail:headersSectionRaw')}</span>
          </div>
          <Button type="button" variant="outline" size="xs" onClick={handleCopyRaw}>
            <HugeiconsIcon icon={copiedRaw ? Tick02Icon : Copy01Icon} className="size-3" />
            <span>{t('mail:headersCopyRaw')}</span>
          </Button>
        </div>

        <div className="relative">
          <HugeiconsIcon
            icon={Search01Icon}
            className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground"
            aria-hidden
          />
          <Input
            value={filterText}
            onChange={(event) => setFilterText(event.target.value)}
            placeholder={t('mail:headersFilterPlaceholder')}
            aria-label={t('mail:headersFilterPlaceholder')}
            className="h-8 pl-8 text-xs"
          />
        </div>

        {insights.rawHeadersTruncated && (
          <p className="text-[11px] text-amber-700 dark:text-amber-300">{t('mail:headersRawTruncated')}</p>
        )}

        {filteredRaw ? (
          <pre
            data-slot="raw-headers-pre"
            className="max-h-64 overflow-auto rounded-lg bg-muted/40 p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-all text-foreground/90 select-text"
          >
            {filteredRaw}
          </pre>
        ) : (
          <div className="rounded-lg bg-muted/40 px-3 py-4 text-center text-xs text-muted-foreground">
            {t('mail:headersFilterEmpty')}
          </div>
        )}
      </section>
    </div>
  )
}

export function MessageHeadersDialog({
  open,
  onOpenChange,
  client,
  summary,
  bodyReloadVersion = 0,
  downloading = false,
  onDownload,
}: MessageHeadersDialogProps) {
  useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[85vh] flex-col sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t('mail:headersDialogTitle')}</DialogTitle>
          <DialogDescription>{t('mail:headersDialogDescription')}</DialogDescription>
        </DialogHeader>
        {open && summary && (
          <FailureBoundary
            area="readingPane"
            onFailure={reportFailureTo(client)}
            resetKey={summary.id}
            fallback={(retry) => (
              <ErrorNotice
                message={t('mail:headersLoadFailed')}
                actionLabel={t('mail:retry')}
                onAction={retry}
              />
            )}
          >
            <HeadersInspectorContent
              key={summary.id}
              client={client}
              summary={summary}
              bodyReloadVersion={bodyReloadVersion}
              downloading={downloading}
              onDownload={onDownload}
            />
          </FailureBoundary>
        )}
      </DialogContent>
    </Dialog>
  )
}
