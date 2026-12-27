import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import type { UpdateSource } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { useSettings, useUpdateGeneral } from '@/features/settings/settings-queries'
import { SettingsRow, SettingsSaveError, SettingsSegmentedControl } from '@/features/settings/settings-layout'
import { useUpdater } from './updater-context'
import { failureText, restartBlockedText, retry as retryUpdate } from './details'
import { downloadPercent, updateVersion } from './types'

/** What the About page says about the last check, with stage-linked actions. */
export function UpdateStatusRow({ client }: { client: MailxClient }) {
  useTranslation()
  const { snapshot, checked, check, openDialog } = useUpdater()
  const version = updateVersion(snapshot)
  const percent = downloadPercent(snapshot)
  const status = (() => {
    switch (snapshot.phase) {
      case 'checking':
        return <span className="flex items-center gap-2 text-muted-foreground"><Spinner className="size-3" />{t('updater:statusChecking')}</span>
      case 'available':
        return <span className="text-primary">{t('updater:statusAvailable', { version })}</span>
      case 'downloading':
        return (
          <span className="flex items-center gap-2 text-muted-foreground tabular-nums">
            <Spinner className="size-3" />
            {percent === null
              ? t('updater:statusDownloading', { version: snapshot.version })
              : t('updater:statusDownloadingPercent', { version: snapshot.version, percent })}
          </span>
        )
      case 'ready':
        return <span className="text-primary">{t('updater:statusReady', { version: snapshot.version })}</span>
      case 'failed':
        return <span className="text-destructive select-text">{failureText(snapshot.stage)}</span>
      default:
        return checked ? <span className="text-muted-foreground">{t('updater:statusLatest')}</span> : null
    }
  })()
  const busy = snapshot.phase === 'checking' || snapshot.phase === 'downloading'
  return (
    <SettingsRow label={t('updater:statusLabel')} description={status && (version
      ? <button type="button" className="text-left text-xs underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring" onClick={openDialog}>{status}</button>
      : <span role="status">{status}</span>)}>
      {snapshot.phase === 'available' && (
        <Button size="sm" onClick={openDialog}>{t(snapshot.canInstall ? 'updater:updateNow' : 'updater:viewUpdate')}</Button>
      )}
      {snapshot.phase === 'downloading' && (
        <Button variant="outline" size="sm" onClick={openDialog}>{t('updater:viewProgress')}</Button>
      )}
      {snapshot.phase === 'ready' && snapshot.canInstall && (
        <Button size="sm" onClick={() => void client.restartToUpdate().catch((error: unknown) => {
          toast.error(restartBlockedText(error) ?? t('updater:restartFailed'))
        })}>{t('updater:restartNow')}</Button>
      )}
      {snapshot.phase === 'failed' && snapshot.stage === 'check' && (
        <Button variant="outline" size="sm" onClick={() => void check()}>{t('updater:retry')}</Button>
      )}
      {snapshot.phase === 'failed' && snapshot.stage !== 'check' && snapshot.canInstall && (
        <Button size="sm" onClick={() => void retryUpdate(client, snapshot.stage).catch(() => undefined)}>{t('updater:retry')}</Button>
      )}
      <Button variant="outline" size="sm" disabled={busy} onClick={() => void check()}>{t('updater:checkNow')}</Button>
    </SettingsRow>
  )
}

/** Opens the offline localized "What's new" dialog for a recently installed version. */
export function InstalledReleaseNotesButton() {
  useTranslation()
  const { installedUpdate, openInstalledNotes } = useUpdater()
  if (!installedUpdate?.notes) return null
  return (
    <Button variant="outline" size="sm" className="shrink-0" onClick={openInstalledNotes}>
      {t('updater:whatsNew')}
    </Button>
  )
}

/** Checks always run; this switch controls automatic download and installation on quit. */
export function AutoUpdateRow({ client }: { client: MailxClient }) {
  useTranslation()
  const { snapshot } = useUpdater()
  const settings = useSettings(client)
  const update = useUpdateGeneral(client)
  const general = settings.data?.settings.general
  return (
    <SettingsRow label={t('updater:autoUpdate')} description={t(snapshot.canInstall ? 'updater:autoUpdateDescription' : 'updater:installUnavailable')} htmlFor="general.autoUpdate" anchor="about.autoUpdate">
      <Switch id="general.autoUpdate" checked={snapshot.canInstall && (general?.autoUpdate ?? true)}
        disabled={!snapshot.canInstall || !general || update.isPending}
        onCheckedChange={(checked: boolean) => update.mutate({ autoUpdate: checked })} />
    </SettingsRow>
  )
}

/** Preferred mirror for update checks and package downloads; stays enabled for notify-only builds. */
export function UpdateSourceRow({ client }: { client: MailxClient }) {
  useTranslation()
  const settings = useSettings(client)
  const update = useUpdateGeneral(client)
  const general = settings.data?.settings.general
  const source: UpdateSource = general?.updateSource ?? 'github'
  const options: { value: UpdateSource; label: string }[] = [
    { value: 'github', label: t('updater:sourceGithub') },
    { value: 'cnb', label: t('updater:sourceCnb') },
  ]
  return (
    <>
      <SettingsRow label={t('updater:source')} description={t('updater:sourceDescription')} anchor="about.updateSource">
        <SettingsSegmentedControl
          ariaLabel={t('updater:source')}
          value={source}
          options={options}
          disabled={!general || update.isPending}
          onChange={(next) => { if (next !== source) update.mutate({ updateSource: next }) }}
        />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['updateSource']} />
    </>
  )
}
