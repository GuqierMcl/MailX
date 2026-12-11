import { useEffect, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { CloudSyncIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { requestSettings } from '@/features/settings/settings-requests'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { e2eeSyncKeys, invalidateSyncedCaches } from '@/lib/query-client'
import { cn } from '@/lib/utils'

/**
 * Minimum visible dwell for active sync so quick incremental pushes complete a
 * full smooth fade-in -> steady -> fade-out cycle instead of flashing.
 */
const MIN_VISIBLE_MS = 700

type IndicatorVisual =
  | { kind: 'syncing'; label: string }
  | { kind: 'error'; label: string }
  | { kind: 'locked'; label: string }

/**
 * Quiet title-bar status indicator for end-to-end encrypted configuration sync:
 * - Hidden when idle or healthy (whether auto-sync is enabled or not).
 * - Fades in immediately on active sync (holding >= 700 ms) with an upright
 *   borderless CloudSyncIcon and fades out smoothly when finished.
 * - Stays visible with a 6 px semantic corner dot on sync error (red) or when
 *   auto-sync is enabled while the vault is locked (amber).
 */
export function E2eeSyncTitleIcon({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const queryClient = useQueryClient()
  const { data: status } = useQuery({
    queryKey: e2eeSyncKeys.status(),
    queryFn: () => client.e2eeSyncStatus(),
    retry: false,
  })

  const [holding, setHolding] = useState(false)
  const shownAtRef = useRef<number | null>(null)
  const holdTimerRef = useRef<number | null>(null)
  const prevSyncingRef = useRef(false)

  const isSyncing = status?.phase === 'syncing'
  const isError = status?.phase === 'error'
  const isLockedAutoSync = Boolean(status?.autoSync && status?.backend && status?.phase === 'locked')

  useEffect(() => {
    if (isSyncing && shownAtRef.current === null) {
      shownAtRef.current = Date.now()
    }
    prevSyncingRef.current = isSyncing
  }, [isSyncing])

  useEffect(() => {
    const clearHoldTimer = () => {
      if (holdTimerRef.current !== null) {
        window.clearTimeout(holdTimerRef.current)
        holdTimerRef.current = null
      }
    }

    const unsubscribe = client.onE2eeSync((changed) => {
      const nextSyncing = changed.status.phase === 'syncing'
      if (nextSyncing) {
        clearHoldTimer()
        if (shownAtRef.current === null) {
          shownAtRef.current = Date.now()
        }
        setHolding(false)
      } else if (prevSyncingRef.current && changed.status.phase !== 'error') {
        const elapsed = shownAtRef.current === null ? MIN_VISIBLE_MS : Date.now() - shownAtRef.current
        const remaining = Math.max(0, MIN_VISIBLE_MS - elapsed)
        if (remaining > 0) {
          setHolding(true)
          clearHoldTimer()
          holdTimerRef.current = window.setTimeout(() => {
            holdTimerRef.current = null
            shownAtRef.current = null
            setHolding(false)
          }, remaining)
        } else {
          shownAtRef.current = null
          setHolding(false)
        }
      } else {
        clearHoldTimer()
        shownAtRef.current = null
        setHolding(false)
      }
      prevSyncingRef.current = nextSyncing
      queryClient.setQueryData(e2eeSyncKeys.status(), changed.status)
      if (changed.appliedRecords > 0) {
        invalidateSyncedCaches(queryClient)
      }
    })

    return () => {
      clearHoldTimer()
      unsubscribe()
    }
  }, [client, queryClient])

  const activeSync = isSyncing || holding
  const currentVisual: IndicatorVisual | null = activeSync
    ? { kind: 'syncing', label: t('syncBackup.titlebarSyncingLabel') }
    : isError
      ? {
          kind: 'error',
          label: status?.lastError
            ? t('syncBackup.titlebarErrorWithReason', { reason: errorText(status.lastError) })
            : t('syncBackup.titlebarErrorLabel'),
        }
      : isLockedAutoSync
        ? { kind: 'locked', label: t('syncBackup.titlebarLockedLabel') }
        : null

  // Remember the last active visual while `TitleBarActions` plays its exit transition.
  const [lastVisual, setLastVisual] = useState<IndicatorVisual | null>(currentVisual)
  if (
    currentVisual &&
    (lastVisual?.kind !== currentVisual.kind || lastVisual?.label !== currentVisual.label)
  ) {
    setLastVisual(currentVisual)
  }

  const visible = currentVisual !== null
  const display = currentVisual ?? lastVisual
  if (!display) return null

  const iconTone = display.kind === 'syncing'
    ? 'text-sky-600 animate-pulse motion-reduce:animate-none dark:text-sky-400'
    : display.kind === 'error'
      ? 'text-destructive'
      : 'text-muted-foreground'

  const dot = display.kind === 'error'
    ? 'bg-destructive'
    : display.kind === 'locked'
      ? 'bg-amber-500'
      : null
  const dotSeverity = display.kind === 'error' ? 'error' : display.kind === 'locked' ? 'warning' : undefined

  return (
    <TitleBarActions
      side="trailing"
      order={-4}
      visible={visible}
      overflow={{
        id: 'e2ee-sync',
        priority: 3,
        label: display.label,
        icon: <HugeiconsIcon icon={CloudSyncIcon} strokeWidth={2} className={cn('size-4', iconTone)} />,
        dot,
        dotSeverity,
        onSelect: () => requestSettings({ section: 'syncBackup' }),
      }}
    >
      <Tooltip>
        <TooltipTrigger
          render={
            <Button
              variant="ghost"
              size="icon-sm"
              data-testid="e2ee-sync-title-icon"
              data-sync-state={display.kind}
              aria-label={display.label}
              onClick={() => requestSettings({ section: 'syncBackup' })}
            />
          }
        >
          <span className="relative flex">
            <HugeiconsIcon
              icon={CloudSyncIcon}
              strokeWidth={2}
              className={cn('size-4', iconTone)}
            />
            {dot && (
              <span
                aria-hidden
                data-testid="e2ee-sync-status-dot"
                className={cn('absolute -top-0.5 -right-0.5 size-1.5 rounded-full ring-2 ring-background', dot)}
              />
            )}
          </span>
        </TooltipTrigger>
        <TooltipContent side="bottom">
          <span>{display.label}</span>
        </TooltipContent>
      </Tooltip>
    </TitleBarActions>
  )
}
