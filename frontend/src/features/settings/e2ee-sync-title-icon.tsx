import { useEffect, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { RefreshIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { requestSettings } from '@/features/settings/settings-requests'
import type { MailxClient } from '@/lib/mailx-client'
import { e2eeSyncKeys, invalidateSyncedCaches } from '@/lib/query-client'

const MIN_VISIBLE_MS = 400

/**
 * Dynamic highlighted titlebar indicator for end-to-end encrypted configuration sync.
 * Visible ONLY while an active sync round is running (with a 400 ms minimum hold to
 * prevent jarring flashes on quick incremental pushes). Clicking opens Settings -> Sync & Backup.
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
      } else if (prevSyncingRef.current) {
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

  if (!isSyncing && !holding) return null

  const label = t('syncBackup.titlebarSyncingLabel')

  return (
    <TitleBarActions side="trailing" order={-4}>
      <Tooltip>
        <TooltipTrigger
          render={
            <Button
              variant="ghost"
              size="icon-sm"
              data-testid="e2ee-sync-title-icon"
              aria-label={label}
              onClick={() => requestSettings({ section: 'syncBackup' })}
              className="rounded-full bg-cyan-500/15 text-cyan-600 hover:bg-cyan-500/25 hover:text-cyan-700 focus-visible:ring-cyan-500/40 dark:bg-cyan-400/15 dark:text-cyan-400 dark:hover:bg-cyan-400/25 dark:hover:text-cyan-300"
            />
          }
        >
          <HugeiconsIcon
            icon={RefreshIcon}
            strokeWidth={2.2}
            className="size-4 animate-spin motion-reduce:animate-none"
          />
        </TooltipTrigger>
        <TooltipContent side="bottom">
          <span>{label}</span>
        </TooltipContent>
      </Tooltip>
    </TitleBarActions>
  )
}
