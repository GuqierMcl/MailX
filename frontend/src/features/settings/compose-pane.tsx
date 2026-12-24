import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useQuery } from '@tanstack/react-query'
import { Delayed } from '@/components/ui/delayed'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { loadMailTree } from '@/features/mail/mail-tree'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import { canSend } from '@/features/accounts/account-status'
import type { ComposeOpenMode } from '@/generated/accounts'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError, SettingsSegmentedControl } from './settings-layout'
import { useSettings, useUpdateCompose, useUpdateMailSettings } from './settings-queries'
import { SignaturesSection } from './signatures-pane'
import { TemplatesSection } from './templates-pane'

/** Empty value: no fixed account; views across accounts use the open message's account or the last sender. */
const AUTOMATIC = '__automatic__'

export function ComposePane({ client }: { client: MailxClient }) {
  useTranslation()
  const UNDO_CHOICES: Record<string, string> = {
    '0': t('settings:undoOff'),
    '5': t('settings:undoFive'),
    '10': t('settings:undoTen'),
    '20': t('settings:undoTwenty'),
    '30': t('settings:undoThirty'),
  }
  const webHost = !supports('windowChrome')
  const modeOptions: { value: ComposeOpenMode; label: string }[] = webHost
    ? [
        { value: 'floating', label: t('settings:composeOpenFloating') },
        { value: 'inline', label: t('settings:composeOpenInline') },
      ]
    : [
        { value: 'window', label: t('settings:composeOpenWindow') },
        { value: 'floating', label: t('settings:composeOpenFloating') },
        { value: 'inline', label: t('settings:composeOpenInline') },
      ]
  const settings = useSettings(client)
  const update = useUpdateCompose(client)
  const updateMail = useUpdateMailSettings(client)
  const accounts = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), select: (tree) => tree.accounts })
  if (settings.isPending) return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  if (settings.isError) return <SettingsLoadError error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />

  const compose = settings.data.settings.compose
  const selectedMode: ComposeOpenMode = webHost && compose.openMode === 'window' ? 'floating' : compose.openMode
  // A receive-only mailbox (POP3 without SMTP, or the local container) can never
  // be the sender, so it is not offered as the default one.
  const list = sortAccountsForDisplay((accounts.data ?? []).filter(canSend), settings.data.settings.layout.accountOrder)
  // An account that was deleted since reads as automatic, which is also what the core does with it.
  const accountValue = list.some((account) => account.id === compose.defaultAccountId) ? compose.defaultAccountId : AUTOMATIC
  const accountItems: Record<string, string> = { [AUTOMATIC]: t('settings:automaticSender'), ...Object.fromEntries(list.map((account) => [account.id, `${account.displayName}（${account.emailAddress}）`])) }

  return <SettingsPage>
    <SettingsGroup title={t('settings:write')}>
      <SettingsRow label={t('settings:senderAccount')} htmlFor="compose.defaultAccount"
        description={t('settings:senderAccountDescription')} anchor="compose.senderAccount">
        <Select value={accountValue} items={accountItems}
          onValueChange={(value: string | null) => value && update.mutate({ defaultAccountId: value === AUTOMATIC ? '' : value })}>
          <SelectTrigger id="compose.defaultAccount" className="w-56"><SelectValue /></SelectTrigger>
          <SelectContent>
            {Object.entries(accountItems).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}
          </SelectContent>
        </Select>
      </SettingsRow>
      <SettingsRow label={t('settings:composeOpenMode')}
        description={webHost ? t('settings:composeOpenModeDescriptionWeb') : t('settings:composeOpenModeDescription')} anchor="compose.openMode">
        <SettingsSegmentedControl
          ariaLabel={t('settings:composeOpenMode')}
          value={selectedMode}
          options={modeOptions}
          onChange={(openMode) => update.mutate({ openMode })}
        />
      </SettingsRow>
      <SettingsRow label={t('settings:composeCollapseHeader')} htmlFor="compose.collapseHeader"
        description={t('settings:composeCollapseHeaderDescription')} anchor="compose.collapseHeader">
        <Switch id="compose.collapseHeader" checked={compose.collapseHeader ?? true}
          onCheckedChange={(collapseHeader) => update.mutate({ collapseHeader })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['defaultAccountId', 'openMode', 'collapseHeader']} />
    </SettingsGroup>
    <SettingsGroup title={t('settings:send')}>
      <SettingsRow label={t('settings:undo')} htmlFor="compose.undoSend"
        description={t('settings:undoDescription')} anchor="compose.undo">
        <Select value={String(compose.undoSendSeconds)} items={UNDO_CHOICES}
          onValueChange={(value: string | null) => value && update.mutate({ undoSendSeconds: Number(value) })}>
          <SelectTrigger id="compose.undoSend" className="w-40"><SelectValue /></SelectTrigger>
          <SelectContent>
            {Object.entries(UNDO_CHOICES).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}
          </SelectContent>
        </Select>
      </SettingsRow>
      <SettingsRow label={t('settings:composeAutoSaveContacts')} htmlFor="compose.autoSaveContacts"
        description={t('settings:composeAutoSaveContactsDescription')} anchor="compose.autoSaveContacts">
        <Switch id="compose.autoSaveContacts" checked={compose.autoSaveContacts ?? false}
          onCheckedChange={(autoSaveContacts) => update.mutate({ autoSaveContacts })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['undoSendSeconds', 'autoSaveContacts']} />
    </SettingsGroup>
    <SettingsGroup title={t('settings:draftsGroup')}>
      <SettingsRow label={t('settings:mirrorDraftsToServer')} htmlFor="mail.mirrorDraftsToServer"
        description={t('settings:mirrorDraftsToServerHint')}>
        <Switch id="mail.mirrorDraftsToServer" checked={settings.data.settings.mail.mirrorDraftsToServer ?? false}
          onCheckedChange={(mirrorDraftsToServer) => updateMail.mutate({ mirrorDraftsToServer })} />
      </SettingsRow>
      <SettingsSaveError update={updateMail} fields={['mirrorDraftsToServer']} />
    </SettingsGroup>
    <SignaturesSection client={client} />
    <TemplatesSection client={client} />
  </SettingsPage>
}
