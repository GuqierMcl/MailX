import type { ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Checkbox } from '@/components/ui/checkbox'
import { FieldLegend, FieldSet } from '@/components/ui/field'
import { Label } from '@/components/ui/label'
import { Delayed } from '@/components/ui/delayed'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import { loadMailTree } from '@/features/mail/mail-tree'
import { useSettings } from '@/features/settings/settings-queries'
import type { NotificationSource } from '@/features/web-auth/notification-api'
import type { Account } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'

function matches(source: NotificationSource, account: Account) {
  return source.accountId === account.id && source.mailboxSourceId === account.mailboxSourceId
}

export function NotificationSources({ client, sources, onChange, disabled, renderExtra }: {
  client: MailxClient
  sources: NotificationSource[]
  onChange?: (next: NotificationSource[]) => void
  disabled?: boolean
  renderExtra?: (source: NotificationSource) => ReactNode
}) {
  const { t } = useTranslation(['settings', 'common'])
  const tree = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), staleTime: 0, refetchOnWindowFocus: true })
  const settings = useSettings(client)
  if (tree.isError || settings.isError) return (
    <ErrorNotice message={t('externalNotifications.accountsFailed')} actionLabel={t('retry')}
      actionDisabled={tree.isFetching || settings.isFetching} onAction={() => {
        if (tree.isError) void tree.refetch()
        if (settings.isError) void settings.refetch()
      }} />
  )
  if (!tree.data || !settings.data) return <Delayed><p role="status">{t('common:loading')}</p></Delayed>
  const { notifications, layout } = settings.data.settings
  const accounts = sortAccountsForDisplay(tree.data.accounts.filter(account => account.authentication.kind !== 'local'), layout.accountOrder)
  const current = sources.filter(source => accounts.some(account => matches(source, account)))
  return <FieldSet className="min-w-0 gap-1.5">
    <FieldLegend variant="label" className="mb-1">{t('externalNotifications.accounts')}</FieldLegend>
    {!notifications.enabled && <p className="text-muted-foreground">{t('externalNotifications.off')}</p>}
    {!accounts.length && <p className="text-muted-foreground">{t('externalNotifications.emptyAccounts')}</p>}
    {current.length !== sources.length && <ErrorNotice message={t('externalNotifications.sourceChanged')}
      actionLabel={onChange && t('externalNotifications.removeStale')} actionDisabled={disabled}
      onAction={onChange && (() => onChange(current))} />}
    {accounts.map(account => {
      const selected = sources.find(source => matches(source, account))
      if (!onChange && !selected) return null
      const waiting = 'pop3' in account && !account.pop3.initialSyncCompletedAt
      const muted = notifications.mutedAccounts.includes(account.id)
      return <div key={account.id}>
        <Label className="items-start py-1 leading-relaxed font-normal wrap-anywhere">
          {onChange && <Checkbox className="mt-0.5" checked={!!selected} disabled={disabled || (waiting && !selected)}
            onCheckedChange={checked => {
              const rest = sources.filter(source => source.accountId !== account.id)
              onChange(checked ? [...rest, { accountId: account.id, mailboxSourceId: account.mailboxSourceId }] : rest)
            }} />}
          <span className="min-w-0">{account.displayName} <span className="text-muted-foreground">{account.emailAddress}</span>
            {waiting && <span className="block text-muted-foreground">{t('externalNotifications.pop3')}</span>}
            {muted && <span className="block text-muted-foreground">{t('externalNotifications.muted')}</span>}
          </span>
        </Label>
        {selected && renderExtra?.(selected)}
      </div>
    })}
  </FieldSet>
}
