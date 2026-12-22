import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { formatSize } from '@/features/mail/format'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { failureText, releaseDate, releaseUrl, restartBlockedText, retry as retryUpdate } from './details'
import { UpdateNotes } from './update-notes'
import { downloadPercent, updateVersion, type InstalledUpdateInfo, type UpdateSnapshot } from './types'

function downloadStatusLabel(snapshot: Extract<UpdateSnapshot, { phase: 'downloading' }>, percent: number | null): string {
  if (percent !== null && snapshot.total && snapshot.total > 0) {
    return t('updater:downloadingProgress', {
      percent,
      downloaded: formatSize(snapshot.downloaded),
      total: formatSize(snapshot.total),
    })
  }
  if (snapshot.downloaded > 0) {
    return t('updater:downloadingBytes', { downloaded: formatSize(snapshot.downloaded) })
  }
  return t('updater:downloading')
}

/**
 * The update modal. It shows the phase the host reports; with `canInstall`
 * false (a notify-only edition) it only explains how to get the release.
 */
export function UpdateDialog({ client, snapshot, open, onOpenChange }: {
  client: MailxClient
  snapshot: UpdateSnapshot
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { i18n } = useTranslation()
  const [restartRefusal, setRestartRefusal] = useState<string | null>(null)
  const version = updateVersion(snapshot)
  if (!version) return null
  const percent = downloadPercent(snapshot)
  const info = 'notes' in snapshot ? snapshot : null
  const date = info ? releaseDate(info.date, i18n.language) : null
  const openLink = (url: string) => void client.openExternalLink(url).catch(() => undefined)
  const failed = snapshot.phase === 'failed' ? snapshot : null
  const downloading = snapshot.canInstall && snapshot.phase === 'downloading' ? snapshot : null
  const activeRefusal = snapshot.phase === 'ready' ? restartRefusal : null
  const showStatusStrip = Boolean(downloading || failed || activeRefusal)

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) setRestartRefusal(null)
    onOpenChange(nextOpen)
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="flex max-h-[min(560px,calc(100dvh-4rem))] flex-col gap-0 p-0 sm:max-w-lg">
        <DialogHeader className="border-b px-5 py-4">
          <DialogTitle>{t('updater:dialogTitle', { version })}</DialogTitle>
          <DialogDescription className="flex flex-wrap items-center gap-x-2 gap-y-1">
            {info && (
              <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-xs text-foreground/80 tabular-nums select-text">
                {t('updater:fromTo', { current: info.current, version })}
              </span>
            )}
            {date && <span>{t('updater:published', { date })}</span>}
          </DialogDescription>
        </DialogHeader>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          {info?.notes
            ? <UpdateNotes notes={info.notes} onOpenLink={openLink} truncatedHint={t('updater:notesTruncated')} />
            : <p className="text-sm text-muted-foreground">{t('updater:noNotes')}</p>}
          {!snapshot.canInstall && (
            <p className="mt-3 text-xs text-muted-foreground">
              {t(supports('inAppUpdate') ? 'updater:installUnavailable' : 'updater:webInstallUnavailable')}
            </p>
          )}
        </div>
        {showStatusStrip && (
          <div className="border-t bg-muted/30 px-5 py-2.5">
            {downloading && (
              <div className="flex flex-col gap-1.5">
                <p className="text-xs text-muted-foreground tabular-nums" aria-live="polite">
                  {downloadStatusLabel(downloading, percent)}
                </p>
                <div
                  role="progressbar"
                  aria-label={t('updater:downloading')}
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={percent ?? undefined}
                  className="h-1.5 overflow-hidden rounded-full bg-muted"
                >
                  {percent === null
                    ? <div className="h-full w-1/3 animate-pulse rounded-full bg-primary/70 motion-reduce:animate-none" />
                    : <div className="h-full rounded-full bg-primary transition-[width] duration-150" style={{ width: `${percent}%` }} />}
                </div>
              </div>
            )}
            {failed && <p className="text-xs text-destructive">{failureText(failed.stage)}</p>}
            {activeRefusal && <p className="text-xs text-destructive">{activeRefusal}</p>}
          </div>
        )}
        <DialogFooter className="flex-row items-center justify-between gap-2 border-t px-5 py-3">
          <Button
            variant="ghost"
            size="sm"
            className="-ml-2 text-muted-foreground hover:text-foreground"
            onClick={() => openLink(releaseUrl(version))}
          >
            {t('updater:viewOnGitHub')}
          </Button>
          <div className="ml-auto flex items-center gap-2">
            <Actions
              client={client}
              snapshot={snapshot}
              onRestartRefusal={setRestartRefusal}
              onClose={() => handleOpenChange(false)}
            />
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function Actions({ client, snapshot, onRestartRefusal, onClose }: {
  client: MailxClient
  snapshot: UpdateSnapshot
  onRestartRefusal: (message: string | null) => void
  onClose: () => void
}) {
  useTranslation()
  const run = (operation: Promise<unknown>) => void operation.catch(() => undefined)
  if (!snapshot.canInstall) return <Button size="sm" onClick={onClose}>{t('updater:close')}</Button>
  switch (snapshot.phase) {
    case 'available':
      return (
        <>
          <Button variant="outline" size="sm" onClick={onClose}>{t('updater:later')}</Button>
          <Button size="sm" onClick={() => run(client.downloadUpdate())}>{t('updater:download')}</Button>
        </>
      )
    case 'downloading':
      return (
        <>
          <Button variant="outline" size="sm" onClick={onClose}>{t('updater:continueInBackground')}</Button>
          <Button variant="outline" size="sm" onClick={() => run(client.cancelUpdate())}>{t('updater:cancelDownload')}</Button>
        </>
      )
    case 'ready':
      // Restarting now ends the app, so a send in flight has to finish first:
      // the host refuses and says so in the status strip, and the update waits for the next quit.
      return (
        <>
          <Button variant="outline" size="sm" onClick={onClose}>{t(snapshot.installOnQuit === false ? 'updater:later' : 'updater:installOnQuit')}</Button>
          <Button size="sm" onClick={() => {
            onRestartRefusal(null)
            client.restartToUpdate().catch((error: unknown) => onRestartRefusal(restartBlockedText(error) ?? t('updater:restartFailed')))
          }}>{t('updater:restartNow')}</Button>
        </>
      )
    case 'failed':
      return (
        <>
          <Button variant="outline" size="sm" onClick={onClose}>{t('updater:later')}</Button>
          <Button size="sm" onClick={() => run(retryUpdate(client, snapshot.stage))}>{t('updater:retry')}</Button>
        </>
      )
    default:
      return <Button variant="outline" size="sm" onClick={onClose}>{t('updater:close')}</Button>
  }
}

/** Offline in-app "What's new" dialog for a version that was just installed. */
export function InstalledNotesDialog({ client, installed, open, onOpenChange }: {
  client: MailxClient
  installed: InstalledUpdateInfo | null
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { i18n } = useTranslation()
  if (!installed) return null
  const date = releaseDate(installed.date, i18n.language)
  const openLink = (url: string) => void client.openExternalLink(url).catch(() => undefined)
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[min(560px,calc(100dvh-4rem))] flex-col gap-0 p-0 sm:max-w-lg">
        <DialogHeader className="border-b px-5 py-4">
          <DialogTitle>{t('updater:installedDialogTitle', { version: installed.version })}</DialogTitle>
          <DialogDescription className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-xs text-foreground/80 tabular-nums select-text">
              {t('updater:fromTo', { current: installed.current, version: installed.version })}
            </span>
            {date && <span>{t('updater:published', { date })}</span>}
          </DialogDescription>
        </DialogHeader>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          {installed.notes
            ? <UpdateNotes notes={installed.notes} onOpenLink={openLink} truncatedHint={t('updater:notesTruncated')} />
            : <p className="text-sm text-muted-foreground">{t('updater:noNotes')}</p>}
        </div>
        <DialogFooter className="flex-row items-center justify-between gap-2 border-t px-5 py-3">
          <Button
            variant="ghost"
            size="sm"
            className="-ml-2 text-muted-foreground hover:text-foreground"
            onClick={() => openLink(releaseUrl(installed.version))}
          >
            {t('updater:viewOnGitHub')}
          </Button>
          <Button size="sm" onClick={() => onOpenChange(false)}>{t('updater:close')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

