import { useTranslation } from 'react-i18next'
import { useState } from 'react'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import type { CloseBehavior, LanguagePreference, StartupView } from '@/generated/accounts'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { errorText } from '@/i18n/errors'
import { LOCALE_LABELS } from '@/i18n/locale'
import { useLifecycle } from '@/features/lifecycle/lifecycle-context'
import { SettingsGroup, SettingsPage, SettingsRow, SettingsSaveError, SettingsSegmentedControl } from './settings-layout'
import { useSettings, useUpdateGeneral } from './settings-queries'
import { AutostartSettings } from './autostart-settings'
import { DefaultMailSettings } from './default-mail-settings'

export function GeneralPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const update = useUpdateGeneral(client)
  const lifecycle = useLifecycle()
  const [quitError, setQuitError] = useState<unknown>(null)
  const [quitPending, setQuitPending] = useState(false)
  const items: Record<LanguagePreference, string> = { system: t('system'), ...LOCALE_LABELS }
  const startupItems: Record<StartupView, string> = { inbox: t('startupInbox'), now: t('startupNow') }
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
      <SettingsRow label={t('language')} description={t('languageHint')} htmlFor="general.language" anchor="general.language">
        <Select value={settings.data?.settings.general.language ?? 'system'} items={items}
          disabled={!settings.data}
          onValueChange={(language: LanguagePreference | null) => { if (language) update.mutate({ language }) }}>
          <SelectTrigger id="general.language" className="w-40"><SelectValue /></SelectTrigger>
          <SelectContent>{Object.entries(items).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
        </Select>
      </SettingsRow>
      <SettingsRow label={t('startupView')} description={t('startupViewHint')} anchor="general.startupView">
        <SettingsSegmentedControl
          ariaLabel={t('startupView')}
          value={settings.data?.settings.general.startupView ?? 'now'}
          options={(Object.keys(startupItems) as StartupView[]).map((value) => ({ value, label: startupItems[value] }))}
          disabled={!settings.data}
          onChange={(startupView) => update.mutate({ startupView })}
        />
      </SettingsRow>
      {settings.isError && <ErrorNotice message={t('readFailed')} detail={errorText(settings.error)} actionLabel={t('retry')}
        onAction={() => void settings.refetch()} actionDisabled={settings.isFetching} />}
      <SettingsSaveError update={update} fields={['language', 'startupView']} />
    </SettingsGroup>
    {supports('autostart') && <AutostartSettings client={client} />}
    {supports('defaultMailClient') && <DefaultMailSettings client={client} />}
    {snapshot && <SettingsGroup title={t('windowBehavior')}>
      <SettingsRow label={t('closeBehavior')} description={t('closeBehaviorHint')} htmlFor="general.closeBehavior" anchor="general.closeBehavior">
        <Select value={settings.data?.settings.general.closeBehavior ?? 'ask'} items={closeItems}
          disabled={!settings.data || snapshot.quitting}
          onValueChange={(closeBehavior: CloseBehavior | null) => { if (closeBehavior) update.mutate({ closeBehavior }) }}>
          <SelectTrigger id="general.closeBehavior" className="w-52"><SelectValue /></SelectTrigger>
          <SelectContent>{Object.entries(closeItems).map(([value, label]) =>
            <SelectItem key={value} value={value} disabled={value === 'background' && !snapshot.backgroundAvailable}>{label}</SelectItem>)}</SelectContent>
        </Select>
      </SettingsRow>
      {!snapshot.backgroundAvailable && <p data-settings-notice="" className="text-xs text-muted-foreground">{t('trayUnavailable')}</p>}
      <SettingsRow label={t('releaseUiInBackground')} description={t('releaseUiInBackgroundHint')} htmlFor="general.releaseUiInBackground" anchor="general.releaseUiInBackground">
        <Switch id="general.releaseUiInBackground" checked={settings.data?.settings.general.releaseUiInBackground ?? false}
          disabled={!settings.data || snapshot.quitting || !snapshot.backgroundAvailable || (settings.data.settings.general.closeBehavior === 'quit' && !settings.data.settings.general.silentStart)}
          onCheckedChange={(releaseUiInBackground) => update.mutate({ releaseUiInBackground })} />
      </SettingsRow>
      {snapshot.platform === 'linux' && supports('linuxGraphicsCompatibility') && <SettingsRow label={t('linuxGraphicsCompatibility')} description={t('linuxGraphicsCompatibilityHint')} htmlFor="general.linuxGraphicsCompatibility" anchor="general.linuxGraphicsCompatibility">
        <Switch id="general.linuxGraphicsCompatibility" checked={settings.data?.settings.general.linuxGraphicsCompatibility ?? false}
          disabled={!settings.data || snapshot.quitting}
          onCheckedChange={linuxGraphicsCompatibility => update.mutate({ linuxGraphicsCompatibility })} />
      </SettingsRow>}
      {snapshot.platform === 'macos' && <SettingsRow label={t('showMenuBarIcon')} description={t('showMenuBarIconHint')} htmlFor="general.showMenuBarIcon" anchor="general.showMenuBarIcon">
        <Switch id="general.showMenuBarIcon" checked={settings.data?.settings.general.showMenuBarIcon ?? true}
          disabled={!settings.data || snapshot.quitting}
          onCheckedChange={(showMenuBarIcon) => update.mutate(showMenuBarIcon ? { showMenuBarIcon } : { showMenuBarIcon, hideDockInBackground: false })} />
      </SettingsRow>}
      {snapshot.platform === 'macos' && <SettingsRow label={t('showMenuBarUnreadCount')} description={t('showMenuBarUnreadCountHint')} htmlFor="general.showMenuBarUnreadCount" anchor="general.showMenuBarUnreadCount">
        <Switch id="general.showMenuBarUnreadCount" checked={Boolean(settings.data?.settings.general.showMenuBarIcon && settings.data.settings.general.showMenuBarUnreadCount)}
          disabled={!settings.data?.settings.general.showMenuBarIcon || snapshot.quitting}
          onCheckedChange={(showMenuBarUnreadCount) => update.mutate({ showMenuBarUnreadCount })} />
      </SettingsRow>}
      {snapshot.platform === 'macos' && <SettingsRow label={t('hideDock')} description={t('hideDockHint')} htmlFor="general.hideDockInBackground" anchor="general.hideDock">
        <Switch id="general.hideDockInBackground" checked={Boolean(settings.data?.settings.general.showMenuBarIcon && settings.data.settings.general.hideDockInBackground)}
          disabled={!settings.data?.settings.general.showMenuBarIcon || snapshot.quitting}
          onCheckedChange={hideDockInBackground => update.mutate({ hideDockInBackground })} />
      </SettingsRow>}
      <SettingsSaveError update={update} fields={['closeBehavior', 'releaseUiInBackground', 'linuxGraphicsCompatibility', 'showMenuBarIcon', 'showMenuBarUnreadCount', 'hideDockInBackground']} />
      <SettingsRow label={t('quitMailx')} description={t('quitMailxHint')} anchor="general.quitMailx">
        <Button variant="outline" size="sm" disabled={quitPending || snapshot.quitting} onClick={() => void quit()}>{t('quitMailx')}</Button>
      </SettingsRow>
      {quitError !== null && <ErrorNotice message={errorText(quitError)} />}
    </SettingsGroup>}
  </SettingsPage>
}
