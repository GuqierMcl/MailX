import { useTranslation } from 'react-i18next'
import { useState } from 'react'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import type { CloseBehavior, LanguagePreference, StartupView } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { errorText } from '@/i18n/errors'
import { useLifecycle } from '@/features/lifecycle/lifecycle-context'
import { SettingsGroup, SettingsPage, SettingsRow, SettingsSaveError, SettingsSegmentedControl } from './settings-layout'
import { useClearDownloadDirectory, usePickDownloadDirectory, useSettings, useUpdateGeneral } from './settings-queries'
import { AutostartSettings } from './autostart-settings'

export function GeneralPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const update = useUpdateGeneral(client)
  const pickDownloadDirectory = usePickDownloadDirectory(client)
  const clearDownloadDirectory = useClearDownloadDirectory(client)
  const lifecycle = useLifecycle()
  const [quitError, setQuitError] = useState<unknown>(null)
  const [quitPending, setQuitPending] = useState(false)
  const items = { system: t('system'), 'zh-CN': '简体中文', en: 'English' }
  const startupItems: Record<StartupView, string> = { inbox: t('startupInbox'), now: t('startupNow') }
  const downloadDirectory = settings.data?.settings.general.downloadDirectory ?? null
  const askDownloadLocation = settings.data?.settings.general.askDownloadLocation ?? true
  const downloadBusy = !settings.data || update.isPending || pickDownloadDirectory.isPending || clearDownloadDirectory.isPending
  const snapshot = lifecycle?.snapshot
  const closeItems: Record<CloseBehavior, string> = {
    ask: t('ask'),
    background: t(snapshot?.platform === 'macos' ? 'closeBackgroundMac' : 'closeBackgroundTray'),
    quit: t('closeQuit'),
  }
  const quit = async () => {
    if (!lifecycle || quitPending) return
    setQuitPending(true)
    setQuitError(null)
    try { await lifecycle.client.quit() } catch (cause) { setQuitError(cause) } finally { setQuitPending(false) }
  }
  return <SettingsPage>
    <SettingsGroup title={t('general')}>
      <SettingsRow label={t('language')} description={t('languageHint')} htmlFor="general.language">
        <Select value={settings.data?.settings.general.language ?? 'system'} items={items}
          disabled={!settings.data || update.isPending}
          onValueChange={(language: LanguagePreference | null) => { if (language) update.mutate({ language }) }}>
          <SelectTrigger id="general.language" className="w-40"><SelectValue /></SelectTrigger>
          <SelectContent>{Object.entries(items).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
        </Select>
      </SettingsRow>
      <SettingsRow label={t('startupView')} description={t('startupViewHint')}>
        <SettingsSegmentedControl
          ariaLabel={t('startupView')}
          value={settings.data?.settings.general.startupView ?? 'now'}
          options={(Object.keys(startupItems) as StartupView[]).map((value) => ({ value, label: startupItems[value] }))}
          disabled={!settings.data || update.isPending}
          onChange={(startupView) => update.mutate({ startupView })}
        />
      </SettingsRow>
      {settings.isError && <ErrorNotice message={t('readFailed')} detail={errorText(settings.error)} actionLabel={t('retry')}
        onAction={() => void settings.refetch()} actionDisabled={settings.isFetching} />}
      <SettingsSaveError update={update} fields={['language', 'startupView']} />
    </SettingsGroup>
    <SettingsGroup title={t('downloads')}>
      <SettingsRow
        label={t('downloadDirectory')}
        description={downloadDirectory
          ? <span className="break-all" title={downloadDirectory}>{downloadDirectory}</span>
          : t('downloadDirectoryUnset')}
      >
        <div className="flex shrink-0 items-center gap-2">
          {downloadDirectory && (
            <Button variant="ghost" size="sm" disabled={downloadBusy} onClick={() => clearDownloadDirectory.mutate()}>
              {t('clearDownloadDirectory')}
            </Button>
          )}
          <Button variant="outline" size="sm" disabled={downloadBusy} onClick={() => pickDownloadDirectory.mutate()}>
            {t('chooseDownloadDirectory')}
          </Button>
        </div>
      </SettingsRow>
      <SettingsRow
        label={t('askDownloadLocation')}
        description={t('askDownloadLocationHint')}
        htmlFor="general.askDownloadLocation"
      >
        <Switch
          id="general.askDownloadLocation"
          checked={!downloadDirectory || askDownloadLocation}
          disabled={downloadBusy || !downloadDirectory}
          onCheckedChange={(next) => update.mutate({ askDownloadLocation: next })}
        />
      </SettingsRow>
      {pickDownloadDirectory.isError && <ErrorNotice message={errorText(pickDownloadDirectory.error)} />}
      {clearDownloadDirectory.isError && <ErrorNotice message={errorText(clearDownloadDirectory.error)} />}
      <SettingsSaveError update={update} fields={['askDownloadLocation']} />
    </SettingsGroup>
    <AutostartSettings client={client} />
    {snapshot && <SettingsGroup title={t('windowBehavior')}>
      <SettingsRow label={t('closeBehavior')} description={t('closeBehaviorHint')} htmlFor="general.closeBehavior">
        <Select value={settings.data?.settings.general.closeBehavior ?? 'ask'} items={closeItems}
          disabled={!settings.data || update.isPending || snapshot.quitting}
          onValueChange={(closeBehavior: CloseBehavior | null) => { if (closeBehavior) update.mutate({ closeBehavior }) }}>
          <SelectTrigger id="general.closeBehavior" className="w-52"><SelectValue /></SelectTrigger>
          <SelectContent>{Object.entries(closeItems).map(([value, label]) =>
            <SelectItem key={value} value={value} disabled={value === 'background' && !snapshot.backgroundAvailable}>{label}</SelectItem>)}</SelectContent>
        </Select>
      </SettingsRow>
      {!snapshot.backgroundAvailable && <p data-settings-notice="" className="text-xs text-muted-foreground">{t('trayUnavailable')}</p>}
      <SettingsRow label={t('releaseUiInBackground')} description={t('releaseUiInBackgroundHint')} htmlFor="general.releaseUiInBackground">
        <Switch id="general.releaseUiInBackground" checked={settings.data?.settings.general.releaseUiInBackground ?? false}
          disabled={!settings.data || update.isPending || snapshot.quitting || !snapshot.backgroundAvailable || (settings.data.settings.general.closeBehavior === 'quit' && !settings.data.settings.general.silentStart)}
          onCheckedChange={(releaseUiInBackground) => update.mutate({ releaseUiInBackground })} />
      </SettingsRow>
      {snapshot.platform === 'macos' && <SettingsRow label={t('showMenuBarIcon')} description={t('showMenuBarIconHint')} htmlFor="general.showMenuBarIcon">
        <Switch id="general.showMenuBarIcon" checked={settings.data?.settings.general.showMenuBarIcon ?? true}
          disabled={!settings.data || update.isPending || snapshot.quitting}
          onCheckedChange={(showMenuBarIcon) => update.mutate(showMenuBarIcon ? { showMenuBarIcon } : { showMenuBarIcon, hideDockInBackground: false })} />
      </SettingsRow>}
      {snapshot.platform === 'macos' && <SettingsRow label={t('hideDock')} description={t('hideDockHint')} htmlFor="general.hideDockInBackground">
        <Switch id="general.hideDockInBackground" checked={Boolean(settings.data?.settings.general.showMenuBarIcon && settings.data.settings.general.hideDockInBackground)}
          disabled={!settings.data?.settings.general.showMenuBarIcon || update.isPending || snapshot.quitting}
          onCheckedChange={hideDockInBackground => update.mutate({ hideDockInBackground })} />
      </SettingsRow>}
      <SettingsSaveError update={update} fields={['closeBehavior', 'releaseUiInBackground', 'showMenuBarIcon', 'hideDockInBackground']} />
      <SettingsRow label={t('quitMailx')} description={t('quitMailxHint')}>
        <Button variant="outline" size="sm" disabled={quitPending || snapshot.quitting} onClick={() => void quit()}>{t('quitMailx')}</Button>
      </SettingsRow>
      {quitError !== null && <ErrorNotice message={errorText(quitError)} />}
    </SettingsGroup>}
  </SettingsPage>
}
