import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Alert02Icon,
  CheckmarkCircle02Icon,
  Globe02Icon,
  Mail01Icon,
  UnavailableIcon,
} from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  SubscriptionCleanupAction,
  SubscriptionSenderTarget,
  SubscriptionSummary,
} from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/toast'
import type { CleanupChoice } from './unsubscribe-button'
import {
  runBatchOneClick,
  subscriptionKey,
  useSubscriptionActions,
  type BatchOneClickResult,
} from './use-subscriptions'

export type BatchUnsubscribeDialogProps = {
  client: MailxClient
  open: boolean
  onOpenChange: (open: boolean) => void
  items: SubscriptionSummary[]
  onMailto?: (mailtoUrl: string, accountId: string) => void
  onBlockSender?: (address: string) => void
  onCleanedUp?: (action: SubscriptionCleanupAction, targets: SubscriptionSenderTarget[]) => void
  onCompleted?: () => void
}

function isOneClickCapable(item: SubscriptionSummary): boolean {
  return Boolean(item.capabilities.oneClick && item.capabilities.webUrl && !item.capabilities.webIsHttp)
}

function senderDisplay(item: SubscriptionSummary): string {
  return item.senderName?.trim() || item.senderAddress
}

/**
 * Coordinates batch unsubscribe truthfully by capability:
 * - RFC 8058 One-Click senders run with bounded concurrency (`<= 3`).
 * - Web / `mailto:` / headerless senders never auto-send or spam browser tabs;
 *   each gets an explicit manual action row in the follow-up list.
 */
export function BatchUnsubscribeDialog({
  client,
  open,
  onOpenChange,
  items,
  onMailto,
  onBlockSender,
  onCleanedUp,
  onCompleted,
}: BatchUnsubscribeDialogProps) {
  useTranslation()
  const actions = useSubscriptionActions(client)
  const unmountedRef = useRef(false)
  useEffect(() => {
    unmountedRef.current = false
    return () => {
      unmountedRef.current = true
    }
  }, [])
  const [phase, setPhase] = useState<'confirm' | 'running' | 'results'>('confirm')
  const [snapshotItems, setSnapshotItems] = useState<SubscriptionSummary[] | null>(null)
  const [cleanupChoice, setCleanupChoice] = useState<CleanupChoice>('none')
  const [progress, setProgress] = useState({ done: 0, total: 0 })
  const [oneClickResults, setOneClickResults] = useState<BatchOneClickResult[]>([])
  const [markedKeys, setMarkedKeys] = useState<ReadonlySet<string>>(new Set())
  const [blockedAddresses, setBlockedAddresses] = useState<ReadonlySet<string>>(new Set())
  const [cleanupSummary, setCleanupSummary] = useState<{ action: SubscriptionCleanupAction; count: number; skipped: number } | null>(null)

  const activeItems = snapshotItems ?? items
  const oneClickItems = activeItems.filter(isOneClickCapable)
  const manualItems = activeItems.filter((item) => !isOneClickCapable(item))

  const reset = () => {
    setPhase('confirm')
    setSnapshotItems(null)
    setCleanupChoice('none')
    setProgress({ done: 0, total: 0 })
    setOneClickResults([])
    setMarkedKeys(new Set())
    setBlockedAddresses(new Set())
    setCleanupSummary(null)
  }

  const handleOpenChange = (next: boolean) => {
    if (phase === 'running') return
    onOpenChange(next)
    if (!next) reset()
  }

  const runBatch = () => {
    if (items.length === 0) return
    const batch = [...items]
    const batchOneClick = batch.filter(isOneClickCapable)
    const selectedCleanup = cleanupChoice
    setSnapshotItems(batch)
    setPhase('running')
    setProgress({ done: 0, total: batchOneClick.length })
    setOneClickResults([])
    setCleanupSummary(null)

    void (async () => {
      const results = batchOneClick.length > 0
        ? await runBatchOneClick(
            batchOneClick,
            (request) => actions.unsubscribeOneClick(request),
            (_entry, done, total) => {
              if (!unmountedRef.current) setProgress({ done, total })
            },
            undefined,
            () => unmountedRef.current,
          )
        : []
      if (unmountedRef.current) return
      setOneClickResults(results)

      if (selectedCleanup !== 'none') {
        const targets = batch.map((item) => ({
          accountId: item.accountId,
          senderAddress: item.senderAddress,
        }))
        const cleanup = await actions.cleanupSubscriptions(targets, selectedCleanup)
        if (unmountedRef.current) return
        if (cleanup) {
          setCleanupSummary({
            action: selectedCleanup,
            count: cleanup.changedCount,
            skipped: cleanup.skippedNoTrashCount,
          })
          if (cleanup.changedCount > 0) {
            onCleanedUp?.(selectedCleanup, targets)
          }
        }
      }

      if (results.some((entry) => entry.outcome?.status === 'completed')) {
        actions.refreshSubscriptions(selectedCleanup !== 'none')
      }
      if (unmountedRef.current) return
      setPhase('results')
      onCompleted?.()
    })()
  }

  const handleMarkManual = (item: SubscriptionSummary, method: 'manualMarked' | 'mailtoDraft' = 'manualMarked') => {
    const key = subscriptionKey(item)
    void actions
      .setSubscriptionState({
        accountId: item.accountId,
        senderAddress: item.senderAddress,
        state: 'unsubscribed',
        method,
      })
      .then(
        () => {
          setMarkedKeys((prev) => new Set(prev).add(key))
          toast.success(t('mail:subscriptionMarkedUnsubscribed'))
        },
        (error: unknown) => {
          toast.error(t('mail:subscriptionStateSaveFailed'), { description: errorText(error) })
        },
      )
  }

  const handleOpenWeb = (url: string) => {
    void client.openExternalLink(url).catch((error: unknown) => {
      toast.error(t('mail:unsubscribeOpenFailed'), { description: errorText(error) })
    })
  }

  const handleBlock = (address: string) => {
    const normalized = address.trim().toLowerCase()
    if (onBlockSender) {
      onBlockSender(normalized)
      setBlockedAddresses((prev) => new Set(prev).add(normalized))
      return
    }
    void client
      .setSenderRule(normalized, false, true)
      .then(
        () => {
          setBlockedAddresses((prev) => new Set(prev).add(normalized))
          actions.refreshSubscriptions(true)
          toast.success(t('mail:senderBlockedNotice', { address: normalized }))
        },
        (error: unknown) => {
          toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
        },
      )
  }

  const succeededCount = oneClickResults.filter((entry) => entry.outcome?.status === 'completed').length
  const failedResults = oneClickResults.filter((entry) => entry.outcome?.status !== 'completed')

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="max-w-lg">
        {phase === 'confirm' && (
          <>
            <DialogHeader>
              <DialogTitle>{t('mail:batchUnsubscribeTitle', { count: items.length })}</DialogTitle>
              <DialogDescription>{t('mail:batchUnsubscribeDescription')}</DialogDescription>
            </DialogHeader>
            <div className="flex flex-col gap-3">
              <div className="flex flex-col gap-2 rounded-lg bg-muted/60 p-3 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-medium text-foreground">{t('mail:batchUnsubscribeOneClickGroup')}</span>
                  <span className="rounded-full bg-primary/12 px-2 py-0.5 font-medium text-primary tabular-nums">
                    {oneClickItems.length}
                  </span>
                </div>
                <p className="text-muted-foreground">{t('mail:batchUnsubscribeOneClickHint')}</p>
                {manualItems.length > 0 && (
                  <div className="mt-1 flex flex-col gap-1 pt-1">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-medium text-foreground">{t('mail:batchUnsubscribeManualGroup')}</span>
                      <span className="rounded-full bg-foreground/10 px-2 py-0.5 font-medium text-foreground/80 tabular-nums">
                        {manualItems.length}
                      </span>
                    </div>
                    <p className="text-muted-foreground">{t('mail:batchUnsubscribeManualHint')}</p>
                  </div>
                )}
              </div>

              <fieldset className="flex flex-col gap-1.5">
                <legend className="text-xs font-medium text-foreground">
                  {t('mail:unsubscribeHistoryCleanupLabel')}
                </legend>
                <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label={t('mail:unsubscribeHistoryCleanupLabel')}>
                  {([
                    ['none', t('mail:unsubscribeCleanupNone')],
                    ['archive', t('mail:unsubscribeCleanupArchive')],
                    ['trash', t('mail:unsubscribeCleanupTrash')],
                  ] as const).map(([value, text]) => (
                    <button
                      key={value}
                      type="button"
                      role="radio"
                      aria-checked={cleanupChoice === value}
                      onClick={() => setCleanupChoice(value)}
                      className={cn(
                        'rounded-md px-2.5 py-1 text-xs font-medium transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                        cleanupChoice === value
                          ? 'bg-primary text-primary-foreground'
                          : 'bg-muted text-muted-foreground hover:text-foreground',
                      )}
                    >
                      {text}
                    </button>
                  ))}
                </div>
              </fieldset>
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => handleOpenChange(false)}>
                {t('mail:cancel')}
              </Button>
              <Button type="button" onClick={runBatch}>
                {oneClickItems.length > 0
                  ? t('mail:batchUnsubscribeStart', { count: oneClickItems.length })
                  : t('mail:batchUnsubscribeShowManual')}
              </Button>
            </DialogFooter>
          </>
        )}

        {phase === 'running' && (
          <>
            <DialogHeader>
              <DialogTitle>{t('mail:batchUnsubscribeRunningTitle')}</DialogTitle>
              <DialogDescription>
                {t('mail:batchUnsubscribeProgress', { done: progress.done, total: progress.total })}
              </DialogDescription>
            </DialogHeader>
            <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
              <div
                className="h-full rounded-full bg-primary transition-[width] duration-200"
                style={{
                  width: `${progress.total > 0 ? Math.round((progress.done / progress.total) * 100) : 100}%`,
                }}
              />
            </div>
          </>
        )}

        {phase === 'results' && (
          <>
            <DialogHeader>
              <DialogTitle>{t('mail:batchUnsubscribeResultsTitle')}</DialogTitle>
              <DialogDescription>
                {t('mail:batchUnsubscribeResultsSummary', {
                  succeeded: succeededCount,
                  failed: failedResults.length,
                  manual: manualItems.length,
                })}
              </DialogDescription>
            </DialogHeader>
            <div className="flex max-h-80 flex-col gap-3 overflow-y-auto pr-1 text-xs">
              {cleanupSummary && (
                <div className="rounded-lg bg-muted/60 px-3 py-2 text-muted-foreground">
                  {cleanupSummary.action === 'archive'
                    ? t('mail:batchArchived', { count: cleanupSummary.count })
                    : cleanupSummary.skipped > 0
                      ? t('mail:subscriptionCleanupTrashedWithSkipped', { count: cleanupSummary.count, skipped: cleanupSummary.skipped })
                      : t('mail:subscriptionCleanupTrashed', { count: cleanupSummary.count })}
                </div>
              )}

              {succeededCount > 0 && (
                <div className="flex items-center gap-2 rounded-lg bg-emerald-500/10 px-3 py-2 text-emerald-700 dark:text-emerald-300">
                  <HugeiconsIcon icon={CheckmarkCircle02Icon} className="size-4 shrink-0" aria-hidden="true" />
                  <span>{t('mail:batchUnsubscribeCompletedCount', { count: succeededCount })}</span>
                </div>
              )}

              {failedResults.length > 0 && (
                <div className="flex flex-col gap-1.5">
                  <p className="font-medium text-foreground">{t('mail:batchUnsubscribeFallbackHeading')}</p>
                  {failedResults.map(({ item, outcome }) => {
                    const blocked = blockedAddresses.has(item.senderAddress.trim().toLowerCase())
                    const canOpenWeb = Boolean(item.capabilities.webUrl && outcome?.failure !== 'targetBlocked')
                    return (
                      <div key={subscriptionKey(item)} className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted/50 px-3 py-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5 font-medium text-foreground">
                            <HugeiconsIcon icon={Alert02Icon} className="size-3.5 shrink-0 text-amber-500" aria-hidden="true" />
                            <span className="truncate select-text">{senderDisplay(item)}</span>
                          </div>
                          <div className="truncate text-[11px] text-muted-foreground select-text">{item.senderAddress}</div>
                        </div>
                        <div className="flex shrink-0 items-center gap-1">
                          {canOpenWeb && item.capabilities.webUrl && (
                            <Button type="button" variant="outline" size="xs" onClick={() => handleOpenWeb(item.capabilities.webUrl!)}>
                              {t('mail:unsubscribeOpenBrowser')}
                            </Button>
                          )}
                          <Button
                            type="button"
                            variant="ghost"
                            size="xs"
                            disabled={blocked}
                            onClick={() => handleBlock(item.senderAddress)}
                          >
                            {blocked ? t('mail:senderBlockedShort') : t('mail:blockSender')}
                          </Button>
                        </div>
                      </div>
                    )
                  })}
                </div>
              )}

              {manualItems.length > 0 && (
                <div className="flex flex-col gap-1.5">
                  <p className="font-medium text-foreground">{t('mail:batchUnsubscribeManualHeading')}</p>
                  {manualItems.map((item) => {
                    const key = subscriptionKey(item)
                    const marked = markedKeys.has(key)
                    const blocked = blockedAddresses.has(item.senderAddress.trim().toLowerCase())
                    return (
                      <div key={key} className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted/50 px-3 py-2">
                        <div className="min-w-0 flex-1">
                          <div className="truncate font-medium text-foreground select-text">{senderDisplay(item)}</div>
                          <div className="truncate text-[11px] text-muted-foreground select-text">{item.senderAddress}</div>
                        </div>
                        <div className="flex shrink-0 flex-wrap items-center gap-1">
                          {item.capabilities.webUrl && (
                            <Button type="button" variant="outline" size="xs" onClick={() => handleOpenWeb(item.capabilities.webUrl!)}>
                              <HugeiconsIcon icon={Globe02Icon} className="size-3" aria-hidden="true" />
                              <span>{t('mail:subscriptionCapabilityWeb')}</span>
                            </Button>
                          )}
                          {item.capabilities.mailtoUrl && onMailto && (
                            <Button
                              type="button"
                              variant="outline"
                              size="xs"
                              onClick={() => {
                                handleMarkManual(item, 'mailtoDraft')
                                onMailto(item.capabilities.mailtoUrl!, item.accountId)
                              }}
                            >
                              <HugeiconsIcon icon={Mail01Icon} className="size-3" aria-hidden="true" />
                              <span>{t('mail:subscriptionCapabilityMailto')}</span>
                            </Button>
                          )}
                          <Button
                            type="button"
                            variant="ghost"
                            size="xs"
                            disabled={marked}
                            onClick={() => handleMarkManual(item)}
                          >
                            {marked ? t('mail:subscriptionStatusUnsubscribed') : t('mail:subscriptionMarkUnsubscribed')}
                          </Button>
                          {!item.capabilities.webUrl && !item.capabilities.mailtoUrl && (
                            <Button
                              type="button"
                              variant="ghost"
                              size="xs"
                              disabled={blocked}
                              onClick={() => handleBlock(item.senderAddress)}
                            >
                              <HugeiconsIcon icon={UnavailableIcon} className="size-3" aria-hidden="true" />
                              <span>{blocked ? t('mail:senderBlockedShort') : t('mail:blockSender')}</span>
                            </Button>
                          )}
                        </div>
                      </div>
                    )
                  })}
                </div>
              )}
            </div>
            <DialogFooter>
              <Button type="button" onClick={() => handleOpenChange(false)}>
                {t('mail:subscriptionClose')}
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  )
}
