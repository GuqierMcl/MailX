import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  EmailUnsubscribe,
  SubscriptionCleanupAction,
  UnsubscribeFailureKind,
} from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { toast } from '@/components/ui/toast'
import { describeUnsubscribe } from './unsubscribe-utils'
import { useSubscriptionActions } from './use-subscriptions'

export type CleanupChoice = 'none' | SubscriptionCleanupAction

export type UnsubscribeButtonProps = {
  client: MailxClient
  accountId: string
  unsubscribe?: EmailUnsubscribe | null
  senderAddress?: string
  senderName?: string | null
  emailId?: string
  localOnly?: boolean
  isOwnSender?: boolean
  onMailto?: (mailtoUrl: string, accountId: string) => void
  onBlockSender?: (address: string) => void
  onCleanedUp?: (action: SubscriptionCleanupAction, accountId: string, senderAddress: string) => void
  onUnsubscribed?: (accountId: string, senderAddress: string) => void
  className?: string
  label?: string
}

type FallbackState = {
  reason: 'requiresBrowserFallback' | 'failed'
  httpStatus: number | null
  failure: UnsubscribeFailureKind | null
}

function failureReasonText(state: FallbackState): string {
  if (state.reason === 'requiresBrowserFallback') {
    return t('mail:unsubscribeFallbackBrowserConfirm')
  }
  switch (state.failure) {
    case 'targetBlocked':
      return t('mail:unsubscribeFailureTargetBlocked')
    case 'dns':
      return t('mail:unsubscribeFailureDns')
    case 'proxy':
      return t('mail:unsubscribeFailureProxy')
    case 'tls':
      return t('mail:unsubscribeFailureTls')
    case 'timeout':
      return t('mail:unsubscribeFailureTimeout')
    case 'tooManyRedirects':
      return t('mail:unsubscribeFailureRedirects')
    case 'httpStatus':
      return t('mail:unsubscribeFailureHttpStatus', { status: state.httpStatus ?? 0 })
    case 'notSupported':
      return t('mail:unsubscribeFailureNotSupported')
    case 'connect':
    case null:
      return t('mail:unsubscribeFailureConnect')
  }
}

/**
 * Lightweight inline unsubscribe trigger shown beside the sender in the reader
 * header, Now cleanup card, and Subscription Manager.
 * When RFC 8058 One-Click (`oneClick === true` over `https://`) is supported and
 * `senderAddress` is known, defaults to sending a credential-free HTTPS POST
 * through the account's route/proxy with optional linked history cleanup.
 */
export function UnsubscribeButton({
  client,
  accountId,
  unsubscribe,
  senderAddress,
  emailId,
  localOnly = false,
  isOwnSender = false,
  onMailto,
  onBlockSender,
  onCleanedUp,
  onUnsubscribed,
  className,
  label,
}: UnsubscribeButtonProps) {
  useTranslation()
  const actions = useSubscriptionActions(client)
  const [open, setOpen] = useState(false)
  const [busy, setBusy] = useState(false)
  const [modeOverride, setModeOverride] = useState<'web' | 'mailto' | null>(null)
  const [cleanupChoice, setCleanupChoice] = useState<CleanupChoice>('none')
  const [markAfterBrowser, setMarkAfterBrowser] = useState(false)
  const [fallback, setFallback] = useState<FallbackState | null>(null)
  const [blocking, setBlocking] = useState(false)
  const mountedRef = useRef(true)
  const requestGenRef = useRef(0)
  const normalizedSender = senderAddress?.trim().toLowerCase() || ''
  const targetKey = `${accountId}:${emailId ?? ''}:${normalizedSender}`
  const [prevTargetKey, setPrevTargetKey] = useState(targetKey)
  if (prevTargetKey !== targetKey) {
    setPrevTargetKey(targetKey)
    setOpen(false)
    setBusy(false)
    setBlocking(false)
    setModeOverride(null)
    setCleanupChoice('none')
    setMarkAfterBrowser(false)
    setFallback(null)
  }
  const prevTargetKeyRef = useRef(targetKey)

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
      requestGenRef.current += 1
    }
  }, [])

  useEffect(() => {
    if (prevTargetKeyRef.current !== targetKey) {
      prevTargetKeyRef.current = targetKey
      requestGenRef.current += 1
    }
  }, [targetKey])

  if (localOnly || isOwnSender) return null
  const described = describeUnsubscribe(unsubscribe)
  if (!described) return null

  const canMailto = Boolean(described.mailto && onMailto)
  const supportsOneClick = Boolean(
    unsubscribe?.oneClick
    && normalizedSender
    && described.web
    && !described.web.isHttp,
  )

  const defaultPrimary: 'oneClick' | 'web' | 'mailto' | null =
    supportsOneClick
      ? 'oneClick'
      : described.primary === 'web' && described.web
        ? 'web'
        : canMailto
          ? 'mailto'
          : described.web
            ? 'web'
            : null

  const effectivePrimary: 'oneClick' | 'web' | 'mailto' | null =
    modeOverride === 'web' && described.web
      ? 'web'
      : modeOverride === 'mailto' && canMailto
        ? 'mailto'
        : defaultPrimary

  if (!effectivePrimary) return null

  const resetState = () => {
    setModeOverride(null)
    setCleanupChoice('none')
    setMarkAfterBrowser(false)
    setFallback(null)
  }

  const closeDialog = () => {
    setOpen(false)
    resetState()
  }

  const markManualUnsubscribed = () => {
    if (!normalizedSender) return
    void actions
      .setSubscriptionState({
        accountId,
        senderAddress: normalizedSender,
        state: 'unsubscribed',
        method: 'manualMarked',
      })
      .then(
        () => {
          toast.success(t('mail:subscriptionMarkedUnsubscribed'))
          onUnsubscribed?.(accountId, normalizedSender)
        },
        (error: unknown) => {
          toast.error(t('mail:subscriptionStateSaveFailed'), { description: errorText(error) })
        },
      )
  }

  const runOneClick = () => {
    if (!normalizedSender || busy) return
    const gen = ++requestGenRef.current
    const isStale = () => !mountedRef.current || requestGenRef.current !== gen
    const chosenCleanup = cleanupChoice
    setBusy(true)
    setFallback(null)
    void actions
      .unsubscribeOneClick({
        accountId,
        senderAddress: normalizedSender,
        ...(emailId ? { emailId } : {}),
      })
      .then(
        async (outcome) => {
          if (isStale()) return
          if (outcome.status === 'completed') {
            toast.success(t('mail:unsubscribeOneClickSuccess'))
            onUnsubscribed?.(accountId, normalizedSender)
            closeDialog()
            if (chosenCleanup !== 'none') {
              const cleanupResult = await actions.cleanupSubscriptions(
                [{ accountId, senderAddress: normalizedSender }],
                chosenCleanup,
              )
              if (cleanupResult && cleanupResult.changedCount > 0) {
                onCleanedUp?.(chosenCleanup, accountId, normalizedSender)
              }
            }
          } else {
            setFallback({
              reason: outcome.status === 'requiresBrowserFallback' ? 'requiresBrowserFallback' : 'failed',
              httpStatus: outcome.httpStatus,
              failure: outcome.failure,
            })
          }
        },
        (error: unknown) => {
          if (isStale()) return
          toast.error(t('mail:unsubscribeOneClickFailed'), { description: errorText(error) })
          setFallback({
            reason: 'failed',
            httpStatus: null,
            failure: 'connect',
          })
        },
      )
      .finally(() => {
        if (!isStale()) setBusy(false)
      })
  }

  const openWeb = () => {
    const web = described.web
    if (!web || busy) return
    const gen = ++requestGenRef.current
    const isStale = () => !mountedRef.current || requestGenRef.current !== gen
    setBusy(true)
    const shouldMark = Boolean(markAfterBrowser && normalizedSender)
    void client
      .openExternalLink(web.url)
      .then(
        () => {
          if (isStale()) return
          closeDialog()
          if (shouldMark) {
            markManualUnsubscribed()
          } else if (normalizedSender) {
            toast.info(t('mail:unsubscribeBrowserOpenedHint'), {
              action: {
                label: t('mail:subscriptionMarkUnsubscribed'),
                onClick: markManualUnsubscribed,
              },
            })
          }
        },
        (error: unknown) => {
          if (isStale()) return
          toast.error(t('mail:unsubscribeOpenFailed'), { description: errorText(error) })
        },
      )
      .finally(() => {
        if (!isStale()) setBusy(false)
      })
  }

  const openMailto = () => {
    const mailto = described.mailto
    if (!mailto || !onMailto) return
    if (normalizedSender) {
      void actions
        .setSubscriptionState({
          accountId,
          senderAddress: normalizedSender,
          state: 'unsubscribed',
          method: 'mailtoDraft',
        })
        .catch(() => undefined)
      onUnsubscribed?.(accountId, normalizedSender)
    }
    closeDialog()
    onMailto(mailto.url, accountId)
  }

  const blockSender = () => {
    if (!normalizedSender || blocking) return
    if (onBlockSender) {
      closeDialog()
      onBlockSender(normalizedSender)
      return
    }
    const gen = ++requestGenRef.current
    const isStale = () => !mountedRef.current || requestGenRef.current !== gen
    setBlocking(true)
    void client
      .setSenderRule(normalizedSender, false, true)
      .then(
        () => {
          if (isStale()) return
          actions.refreshSubscriptions(true)
          toast.success(t('mail:senderBlockedNotice', { address: normalizedSender }))
          closeDialog()
        },
        (error: unknown) => {
          if (isStale()) return
          toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
        },
      )
      .finally(() => {
        if (!isStale()) setBlocking(false)
      })
  }

  const primaryOneClick = effectivePrimary === 'oneClick' ? described.web : null
  const primaryWeb = effectivePrimary === 'web' ? described.web : null
  const primaryMailto = effectivePrimary === 'mailto' ? described.mailto : null
  const showTargetBlocked = fallback?.failure === 'targetBlocked'

  return (
    <>
      <button
        type="button"
        onClick={(event) => {
          event.stopPropagation()
          resetState()
          setOpen(true)
        }}
        className={cn(
          'shrink-0 rounded px-1.5 py-0.5 text-xs font-normal text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
          className,
        )}
      >
        {label ?? t('mail:unsubscribe')}
      </button>
      <AlertDialog
        open={open}
        onOpenChange={(next) => {
          if (busy || blocking) return
          setOpen(next)
          if (!next) resetState()
        }}
      >
        <AlertDialogContent
          onClick={(event) => event.stopPropagation()}
          onKeyDown={(event) => event.stopPropagation()}
        >
          {primaryOneClick && fallback ? (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  {fallback.reason === 'requiresBrowserFallback'
                    ? t('mail:unsubscribeFallbackBrowserTitle')
                    : t('mail:unsubscribeOneClickFailed')}
                </AlertDialogTitle>
                <AlertDialogDescription className="select-text">
                  {failureReasonText(fallback)}
                </AlertDialogDescription>
              </AlertDialogHeader>
              {!showTargetBlocked && (
                <div
                  className="max-h-24 overflow-y-auto rounded-md bg-muted px-2.5 py-1.5 font-mono text-[11px] break-all text-muted-foreground select-all"
                  title={primaryOneClick.url}
                >
                  {primaryOneClick.url}
                </div>
              )}
              <AlertDialogFooter className="flex-wrap">
                <AlertDialogCancel disabled={busy || blocking}>{t('mail:cancel')}</AlertDialogCancel>
                {normalizedSender && (
                  <Button type="button" variant="outline" disabled={busy || blocking} onClick={blockSender}>
                    {t('mail:blockSender')}
                  </Button>
                )}
                {canMailto && (
                  <Button type="button" variant="outline" disabled={busy || blocking} onClick={openMailto}>
                    {t('mail:unsubscribeUseEmail')}
                  </Button>
                )}
                {!showTargetBlocked && (
                  <AlertDialogAction disabled={busy || blocking} onClick={openWeb}>
                    {t('mail:unsubscribeOpenBrowser')}
                  </AlertDialogAction>
                )}
              </AlertDialogFooter>
            </>
          ) : primaryOneClick ? (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle>{t('mail:unsubscribeOneClickTitle')}</AlertDialogTitle>
                <AlertDialogDescription className="select-text">
                  {t('mail:unsubscribeOneClickDescription', { host: primaryOneClick.host })}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <div className="flex flex-col gap-3">
                <div
                  className="max-h-24 overflow-y-auto rounded-md bg-muted px-2.5 py-1.5 font-mono text-[11px] break-all text-muted-foreground select-all"
                  title={primaryOneClick.url}
                >
                  {primaryOneClick.url}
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
                        disabled={busy}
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
              <AlertDialogFooter className="flex-wrap">
                <AlertDialogCancel disabled={busy}>{t('mail:cancel')}</AlertDialogCancel>
                {canMailto && (
                  <Button type="button" variant="outline" disabled={busy} onClick={openMailto}>
                    {t('mail:unsubscribeUseEmail')}
                  </Button>
                )}
                <Button type="button" variant="outline" disabled={busy} onClick={() => setModeOverride('web')}>
                  {t('mail:unsubscribeOpenBrowserInstead')}
                </Button>
                <AlertDialogAction disabled={busy} onClick={runOneClick}>
                  {busy ? t('mail:unsubscribeSending') : t('mail:unsubscribeOneClickConfirm')}
                </AlertDialogAction>
              </AlertDialogFooter>
            </>
          ) : (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  {primaryWeb
                    ? t('mail:unsubscribeWebTitle')
                    : t('mail:unsubscribeMailtoTitle')}
                </AlertDialogTitle>
                <AlertDialogDescription className="select-text">
                  {primaryWeb
                    ? t('mail:unsubscribeWebDescription', { host: primaryWeb.host })
                    : t('mail:unsubscribeMailtoDescription', { recipient: primaryMailto?.recipient ?? '' })}
                </AlertDialogDescription>
              </AlertDialogHeader>
              {primaryWeb && (
                <div className="flex flex-col gap-2">
                  <div
                    className="max-h-24 overflow-y-auto rounded-md bg-muted px-2.5 py-1.5 font-mono text-[11px] break-all text-muted-foreground select-all"
                    title={primaryWeb.url}
                  >
                    {primaryWeb.url}
                  </div>
                  {primaryWeb.isHttp && (
                    <p className="text-xs text-amber-600 dark:text-amber-400">
                      {t('mail:unsubscribeHttpWarning')}
                    </p>
                  )}
                  {normalizedSender && (
                    <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground select-none">
                      <Checkbox
                        checked={markAfterBrowser}
                        onCheckedChange={(checked) => setMarkAfterBrowser(checked === true)}
                      />
                      <span>{t('mail:unsubscribeMarkAfterBrowser')}</span>
                    </label>
                  )}
                </div>
              )}
              <AlertDialogFooter className="flex-wrap">
                <AlertDialogCancel disabled={busy}>{t('mail:cancel')}</AlertDialogCancel>
                {primaryWeb && canMailto && (
                  <Button type="button" variant="outline" disabled={busy} onClick={openMailto}>
                    {t('mail:unsubscribeUseEmail')}
                  </Button>
                )}
                {primaryMailto && described.web && (
                  <Button
                    type="button"
                    variant="outline"
                    disabled={busy}
                    onClick={() => setModeOverride('web')}
                  >
                    {t('mail:unsubscribeUseWeb')}
                  </Button>
                )}
                <AlertDialogAction
                  disabled={busy}
                  onClick={primaryWeb ? openWeb : openMailto}
                >
                  {primaryWeb ? t('mail:unsubscribeOpenBrowser') : t('mail:unsubscribeOpenDraft')}
                </AlertDialogAction>
              </AlertDialogFooter>
            </>
          )}
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
