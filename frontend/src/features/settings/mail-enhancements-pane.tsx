import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import type { SwipeAction, SyncWindow } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { errorText } from '@/i18n/errors'
import { SettingsGroup, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateMailSettings } from './settings-queries'

const SWIPE_ACTIONS: SwipeAction[] = ['none', 'read', 'archive', 'snooze', 'delete', 'star', 'summary', 'aiTranslate']
const SYNC_WINDOWS: SyncWindow[] = ['days30', 'days90', 'year1', 'all']

export function MailEnhancementsPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const queryClient = useQueryClient()
  const settings = useSettings(client)
  const update = useUpdateMailSettings(client)
  const syncWindow = settings.data?.settings.mail.syncWindow ?? 'days30'
  const syncWindowItems: Record<SyncWindow, string> = Object.fromEntries(
    SYNC_WINDOWS.map((option) => [option, t(`syncWindowOption.${option}`)]),
  ) as Record<SyncWindow, string>
  const swipeOptions = Object.fromEntries(SWIPE_ACTIONS.map((action) => [action, t(`swipeOption.${action}`)]))
  return <SettingsPage>
    <SettingsGroup title={t('focusedInboxGroup')}>
      <SettingsRow label={t('focusedInbox')} description={t('focusedInboxHint')} htmlFor="mail.focusedInbox">
        <Switch id="mail.focusedInbox" checked={settings.data?.settings.mail.focusedInbox ?? true}
          disabled={!settings.data}
          onCheckedChange={(focusedInbox) => update.mutate({ focusedInbox })} />
      </SettingsRow>
      <SettingsRow label={t('unreadCountsMainListOnly')} description={t('unreadCountsMainListOnlyHint')} htmlFor="mail.unreadCountsMainListOnly">
        <Switch id="mail.unreadCountsMainListOnly" checked={settings.data?.settings.mail.unreadCountsMainListOnly ?? false}
          disabled={!settings.data}
          onCheckedChange={(unreadCountsMainListOnly) => {
            update.mutate({ unreadCountsMainListOnly }, {
              onSuccess: () => {
                void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
                void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
              },
            })
          }} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['focusedInbox', 'unreadCountsMainListOnly']} />
    </SettingsGroup>
    <SettingsGroup title={t('reading')}>
      {client.onInboxBodiesCached && (
        <>
          <SettingsRow label={t('prefetchInboxBodies')} description={t('prefetchInboxBodiesHint')} htmlFor="mail.prefetchInboxBodies">
            <Switch id="mail.prefetchInboxBodies" checked={settings.data?.settings.mail.prefetchInboxBodies ?? false}
              disabled={!settings.data}
              onCheckedChange={(prefetchInboxBodies) => update.mutate({ prefetchInboxBodies })} />
          </SettingsRow>
          <SettingsSaveError update={update} fields={['prefetchInboxBodies']} />
        </>
      )}
      <SettingsRow label={t('autoMarkAsRead')} description={t('autoMarkAsReadHint')} htmlFor="mail.autoMarkAsRead">
        <Switch id="mail.autoMarkAsRead" checked={settings.data?.settings.mail.autoMarkAsRead ?? true}
          disabled={!settings.data}
          onCheckedChange={(autoMarkAsRead) => update.mutate({ autoMarkAsRead })} />
      </SettingsRow>
      <SettingsRow label={t('markReadOnArchiveOrDelete')} description={t('markReadOnArchiveOrDeleteHint')} htmlFor="mail.markReadOnArchiveOrDelete">
        <Switch id="mail.markReadOnArchiveOrDelete" checked={settings.data?.settings.mail.markReadOnArchiveOrDelete ?? false}
          disabled={!settings.data}
          onCheckedChange={(markReadOnArchiveOrDelete) => update.mutate({ markReadOnArchiveOrDelete })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['autoMarkAsRead', 'markReadOnArchiveOrDelete']} />
    </SettingsGroup>
    <SettingsGroup title={t('inboxSwipes')} description={t('inboxSwipesHint')}>
      {(['swipeLeft', 'swipeRight'] as const).map((direction) => (
        <SettingsRow key={direction} label={t(direction)} htmlFor={`mail.${direction}`}>
          <Select value={settings.data?.settings.mail[direction] ?? DEFAULT_MAIL_SETTINGS[direction]}
            items={swipeOptions} disabled={!settings.data}
            onValueChange={(value) => { if (value) update.mutate({ [direction]: value }) }}>
            <SelectTrigger id={`mail.${direction}`} aria-label={t(direction)} className="w-44"><SelectValue /></SelectTrigger>
            <SelectContent>{SWIPE_ACTIONS.map((action) => (
              <SelectItem key={action} value={action}>{swipeOptions[action]}</SelectItem>
            ))}</SelectContent>
          </Select>
        </SettingsRow>
      ))}
      <SettingsSaveError update={update} fields={['swipeLeft', 'swipeRight']} />
    </SettingsGroup>
    <SettingsGroup title={t('syncHistory')}>
      <SettingsRow label={t('syncWindow')} description={t('syncWindowDescription')} htmlFor="mail.syncWindow">
        <Select value={syncWindow} items={syncWindowItems} disabled={!settings.data}
          onValueChange={(value) => { if (value) update.mutate({ syncWindow: value as SyncWindow }) }}>
          <SelectTrigger id="mail.syncWindow" aria-label={t('syncWindow')} className="w-40">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {SYNC_WINDOWS.map((option) => (
              <SelectItem key={option} value={option}>{syncWindowItems[option]}</SelectItem>
            ))}
          </SelectContent>
        </Select>
      </SettingsRow>
    </SettingsGroup>
    <SettingsGroup title={t('actionItemsDetection')}>
      <SettingsRow label={t('detectActionItems')} description={t('detectActionItemsHint')} htmlFor="mail.detectActionItems">
        <Switch id="mail.detectActionItems" checked={settings.data?.settings.mail.detectActionItems ?? true}
          disabled={!settings.data}
          onCheckedChange={(detectActionItems) => update.mutate({ detectActionItems })} />
      </SettingsRow>
    </SettingsGroup>
    <SettingsGroup title={t('verificationCodes')}>
      <SettingsRow label={t('autoCopyVerificationCodes')} description={t('autoCopyVerificationCodesHint')} htmlFor="mail.autoCopyVerificationCodes">
        <Switch id="mail.autoCopyVerificationCodes" checked={settings.data?.settings.mail.autoCopyVerificationCodes ?? false}
          disabled={!settings.data}
          onCheckedChange={(autoCopyVerificationCodes) => update.mutate({ autoCopyVerificationCodes })} />
      </SettingsRow>
      <SettingsRow label={t('trashVerificationMailAfterCopy')} description={t('trashVerificationMailAfterCopyHint')} htmlFor="mail.trashVerificationMailAfterCopy">
        <Switch id="mail.trashVerificationMailAfterCopy" checked={settings.data?.settings.mail.trashVerificationMailAfterCopy ?? false}
          disabled={!settings.data}
          onCheckedChange={(trashVerificationMailAfterCopy) => update.mutate({ trashVerificationMailAfterCopy })} />
      </SettingsRow>
      {settings.isError && <ErrorNotice message={t('readFailed')} detail={errorText(settings.error)} actionLabel={t('retry')}
        onAction={() => void settings.refetch()} actionDisabled={settings.isFetching} />}
      <SettingsSaveError update={update} fields={['syncWindow', 'detectActionItems', 'autoCopyVerificationCodes', 'trashVerificationMailAfterCopy']} />
    </SettingsGroup>
  </SettingsPage>
}
