import { useTranslation } from 'react-i18next'
import type { SwipeAction } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import type { MailxClient } from '@/lib/mailx-client'
import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { errorText } from '@/i18n/errors'
import { SettingsGroup, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateMailSettings } from './settings-queries'

const SWIPE_ACTIONS: SwipeAction[] = ['none', 'read', 'archive', 'snooze', 'setAside', 'delete', 'star', 'summary', 'aiTranslate']

export function MailEnhancementsPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const update = useUpdateMailSettings(client)
  const swipeOptions = Object.fromEntries(SWIPE_ACTIONS.map((action) => [action, t(`swipeOption.${action}`)]))
  return <SettingsPage>
    <SettingsGroup title={t('readerQuickReply')}>
      <SettingsRow label={t('quickReplyBar')} description={t('quickReplyBarHint')} htmlFor="mail.quickReplyBar" anchor="mailEnhancements.quickReply">
        <Switch id="mail.quickReplyBar" checked={settings.data?.settings.mail.quickReplyBar ?? true}
          disabled={!settings.data}
          onCheckedChange={(quickReplyBar) => update.mutate({ quickReplyBar })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['quickReplyBar']} />
    </SettingsGroup>
    <SettingsGroup title={t('inboxSwipes')} description={t('inboxSwipesHint')}>
      {(['swipeLeft', 'swipeRight'] as const).map((direction) => (
        <SettingsRow key={direction} label={t(direction)} htmlFor={`mail.${direction}`}
          anchor={direction === 'swipeLeft' ? 'mailEnhancements.swipeLeft' : 'mailEnhancements.swipeRight'}>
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
    <SettingsGroup title={t('followUpSection')}>
      <SettingsRow
        label={t('resurfaceOverdueWatchInInbox')}
        description={t('resurfaceOverdueWatchInInboxHint')}
        htmlFor="mail.resurfaceOverdueWatchInInbox"
        anchor="mailEnhancements.resurface"
      >
        <Switch
          id="mail.resurfaceOverdueWatchInInbox"
          checked={settings.data?.settings.mail.resurfaceOverdueWatchInInbox !== false}
          disabled={!settings.data}
          onCheckedChange={(resurfaceOverdueWatchInInbox) => update.mutate({ resurfaceOverdueWatchInInbox })}
        />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['resurfaceOverdueWatchInInbox']} />
    </SettingsGroup>
    <SettingsGroup title={t('actionItemsDetection')}>
      <SettingsRow label={t('detectActionItems')} description={t('detectActionItemsHint')} htmlFor="mail.detectActionItems" anchor="mailEnhancements.actionItems">
        <Switch id="mail.detectActionItems" checked={settings.data?.settings.mail.detectActionItems ?? true}
          disabled={!settings.data}
          onCheckedChange={(detectActionItems) => update.mutate({ detectActionItems })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['detectActionItems']} />
    </SettingsGroup>
    <SettingsGroup title={t('verificationCodes')}>
      <SettingsRow label={t('autoCopyVerificationCodes')} description={t('autoCopyVerificationCodesHint')} htmlFor="mail.autoCopyVerificationCodes" anchor="mailEnhancements.verificationCodes">
        <Switch id="mail.autoCopyVerificationCodes" checked={settings.data?.settings.mail.autoCopyVerificationCodes ?? false}
          disabled={!settings.data}
          onCheckedChange={(autoCopyVerificationCodes) => update.mutate({ autoCopyVerificationCodes })} />
      </SettingsRow>
      <SettingsRow label={t('markVerificationMailReadAfterCopy')} description={t('markVerificationMailReadAfterCopyHint')} htmlFor="mail.markVerificationMailReadAfterCopy" anchor="mailEnhancements.markVerificationRead">
        <Switch id="mail.markVerificationMailReadAfterCopy" checked={settings.data?.settings.mail.markVerificationMailReadAfterCopy ?? false}
          disabled={!settings.data}
          onCheckedChange={(markVerificationMailReadAfterCopy) => update.mutate({ markVerificationMailReadAfterCopy })} />
      </SettingsRow>
      <SettingsRow label={t('trashVerificationMailAfterCopy')} description={t('trashVerificationMailAfterCopyHint')} htmlFor="mail.trashVerificationMailAfterCopy" anchor="mailEnhancements.trashVerification">
        <Switch id="mail.trashVerificationMailAfterCopy" checked={settings.data?.settings.mail.trashVerificationMailAfterCopy ?? false}
          disabled={!settings.data}
          onCheckedChange={(trashVerificationMailAfterCopy) => update.mutate({ trashVerificationMailAfterCopy })} />
      </SettingsRow>
      {settings.isError && <ErrorNotice message={t('readFailed')} detail={errorText(settings.error)} actionLabel={t('retry')}
        onAction={() => void settings.refetch()} actionDisabled={settings.isFetching} />}
      <SettingsSaveError update={update} fields={['autoCopyVerificationCodes', 'markVerificationMailReadAfterCopy', 'trashVerificationMailAfterCopy']} />
    </SettingsGroup>
  </SettingsPage>
}
