import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Switch } from '@/components/ui/switch'
import type { MailxClient } from '@/lib/mailx-client'
import { errorText } from '@/i18n/errors'
import { ShortcutList } from '@/features/mail/shortcut-list'
import { SettingsGroup, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateGeneral } from './settings-queries'

/** Mouse gestures and keyboard shortcuts are independent preferences. */
export function ShortcutsPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const update = useUpdateGeneral(client)
  const general = settings.data?.settings.general
  const enabled = general?.singleKeyShortcuts ?? true
  const gestures = general?.mouseGestures ?? true
  return <SettingsPage>
    <SettingsGroup title={t('shortcutsSwitchGroup')}>
      <SettingsRow label={t('singleKeyShortcuts')} description={t('singleKeyShortcutsHint')} htmlFor="general.singleKeyShortcuts" anchor="shortcuts.singleKey">
        <Switch id="general.singleKeyShortcuts" checked={enabled}
          disabled={!settings.data}
          onCheckedChange={(singleKeyShortcuts) => update.mutate({ singleKeyShortcuts })} />
      </SettingsRow>
      {settings.isError && <ErrorNotice message={t('readFailed')} detail={errorText(settings.error)} actionLabel={t('retry')}
        onAction={() => void settings.refetch()} actionDisabled={settings.isFetching} />}
      <SettingsSaveError update={update} fields={['singleKeyShortcuts']} />
    </SettingsGroup>
    <SettingsGroup title={t('mouseGestures')} anchor="shortcuts.mouseGestures">
      <SettingsRow label={t('mouseGesturesEnable')} description={t('mouseGesturesHint')} htmlFor="general.mouseGestures">
        <Switch id="general.mouseGestures" checked={gestures} disabled={!general || update.isPending}
          onCheckedChange={(mouseGestures) => update.mutate({ mouseGestures })} />
      </SettingsRow>
      <SettingsRow label={t('mouseGestureBrowse')} description={t('mouseGestureBrowseHint')} htmlFor="general.mouseGestureBrowse">
        <Switch id="general.mouseGestureBrowse" checked={general?.mouseGestureBrowse ?? false}
          disabled={!general || !gestures || update.isPending}
          onCheckedChange={(mouseGestureBrowse) => update.mutate({ mouseGestureBrowse })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['mouseGestures', 'mouseGestureBrowse']} />
    </SettingsGroup>
    <SettingsGroup title={t('shortcutsList')} description={enabled ? undefined : t('singleKeyShortcutsOff')} anchor="shortcuts.list">
      <ShortcutList singleKeyOff={!enabled} />
    </SettingsGroup>
  </SettingsPage>
}
