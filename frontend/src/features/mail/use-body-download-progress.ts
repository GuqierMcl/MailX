import { useEffect, useState } from 'react'
import type { MailxClient } from '@/lib/mailx-client'

/**
 * Tracks a quiet, monotonic integer percentage (`1..99`) while an on-demand
 * body/attachment download is active for `emailId`. Returns `null` when idle,
 * already cached locally, or total size is unknown so cached operations never
 * flash `0%` or `100%`.
 */
export function useBodyDownloadPercent(
  client: MailxClient,
  emailId: string,
  active: boolean,
): number | null {
  const [progress, setProgress] = useState<{ emailId: string; percent: number } | null>(null)

  useEffect(() => {
    if (!active || !client.onBodyDownloadProgress) return
    const stop = client.onBodyDownloadProgress((event) => {
      if (event.emailId !== emailId) return
      if (event.done) {
        setProgress(null)
        return
      }
      if (!event.totalBytes || event.totalBytes <= 0 || event.downloadedBytes <= 0) return
      const next = Math.min(99, Math.max(1, Math.floor((event.downloadedBytes * 100) / event.totalBytes)))
      setProgress((current) => {
        const previous = current?.emailId === emailId ? current.percent : 0
        return { emailId, percent: Math.max(previous, next) }
      })
    })
    // This percentage is transient. A missed completion has no snapshot.
    const stopResync = client.onResync(() => setProgress(null))
    return () => {
      stopResync()
      stop()
    }
  }, [active, client, emailId])

  if (!active || progress?.emailId !== emailId) return null
  return progress.percent
}
