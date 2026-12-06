import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Notification03Icon, UserMultiple02Icon } from '@hugeicons/core-free-icons'
import type { ContactAggregation } from '@/generated/accounts'
import { Avatar, AvatarFallback } from '@/components/ui/avatar'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Spinner } from '@/components/ui/spinner'
import { toast } from '@/components/ui/toast'
import { avatarHue, formatListTime, initials } from '@/features/mail/format'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys, mailKeys } from '@/lib/query-client'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateNotifications } from './settings-queries'

/** Contact preferences: grouped senders and muted-notification senders. */
export function ContactsPane({ client }: { client: MailxClient }) {
  useTranslation()
  const queryClient = useQueryClient()
  // The same query the message menu uses, so both always show the same rules.
  const rules = useQuery({ queryKey: contactKeys.aggregations(), queryFn: () => client.listContactAggregations() })
  const ungroup = useMutation({
    mutationFn: (address: string) => client.setContactAggregation(address, false),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: contactKeys.aggregations() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    },
    onError: (error) => toast.error(t('settings:contactsUngroupFailed'), { description: errorText(error) }),
  })
  const settings = useSettings(client)
  const updateNotifications = useUpdateNotifications(client)

  if (rules.isPending) return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>

  const ruleList = rules.data ?? []
  const nameByAddress = new Map<string, string>()
  for (const rule of ruleList) {
    const name = rule.name?.trim()
    if (name) nameByAddress.set(rule.address.trim().toLowerCase(), name)
  }
  const mutedSenders = settings.data?.settings.notifications.mutedSenders ?? []
  const unmute = (address: string) => {
    const target = address.trim().toLowerCase()
    const next = mutedSenders.filter((item) => item.trim().toLowerCase() !== target)
    updateNotifications.mutate({ mutedSenders: next })
  }

  return <SettingsPage>
    <SettingsGroup title={t('settings:contactsGroupedTitle')} description={ruleList.length > 0 ? t('settings:contactsGroupedDescription') : undefined}>
      {rules.isError ? (
        <SettingsLoadError message={t('settings:contactsLoadFailed')} error={rules.error} onRetry={() => void rules.refetch()} disabled={rules.isFetching} />
      ) : ruleList.length === 0 ? (
        <Empty className="py-10">
          <EmptyHeader>
            <EmptyMedia variant="icon"><HugeiconsIcon icon={UserMultiple02Icon} /></EmptyMedia>
            <EmptyTitle>{t('settings:contactsEmptyTitle')}</EmptyTitle>
            <EmptyDescription>{t('settings:contactsGroupedDescription')}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <ul className="-mx-2 flex flex-col">
          {ruleList.map((rule) => (
            <ContactRow key={rule.address} rule={rule} busy={ungroup.isPending && ungroup.variables === rule.address} onUngroup={() => ungroup.mutate(rule.address)} />
          ))}
        </ul>
      )}
    </SettingsGroup>
    <SettingsGroup title={t('settings:contactsMutedTitle')} description={mutedSenders.length > 0 ? t('settings:contactsMutedDescription') : undefined}>
      {settings.isPending ? (
        <Delayed><div className="flex justify-center p-6"><Spinner className="size-5" /></div></Delayed>
      ) : settings.isError ? (
        <SettingsLoadError message={t('settings:contactsMutedLoadFailed')} error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />
      ) : mutedSenders.length === 0 ? (
        <Empty className="py-10">
          <EmptyHeader>
            <EmptyMedia variant="icon"><HugeiconsIcon icon={Notification03Icon} /></EmptyMedia>
            <EmptyTitle>{t('settings:contactsMutedEmptyTitle')}</EmptyTitle>
            <EmptyDescription>{t('settings:contactsMutedDescription')}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <ul className="-mx-2 flex flex-col">
          {mutedSenders.map((address) => {
            const name = nameByAddress.get(address.trim().toLowerCase()) ?? null
            return (
              <MutedSenderRow
                key={address}
                address={address}
                name={name}
                busy={updateNotifications.isPending}
                onUnmute={() => unmute(address)}
              />
            )
          })}
        </ul>
      )}
      <SettingsSaveError update={updateNotifications} fields={['mutedSenders']} />
    </SettingsGroup>
  </SettingsPage>
}

function ContactRow({ rule, busy, onUngroup }: { rule: ContactAggregation; busy: boolean; onUngroup: () => void }) {
  const name = rule.name?.trim() || null
  const label = name ?? rule.address
  return (
    <li className="flex items-center gap-3 rounded-lg px-2 py-2">
      <Avatar>
        <AvatarFallback className="text-white" style={{ backgroundColor: `hsl(${avatarHue(rule.address)} 45% 42%)` }}>
          {initials({ name, address: rule.address })}
        </AvatarFallback>
      </Avatar>
      <div className="flex min-w-0 flex-1 flex-col">
        <span className="flex min-w-0 items-baseline gap-2 text-sm">
          <span className="truncate font-medium" title={label}>{label}</span>
          {name && <span className="min-w-0 truncate text-xs text-muted-foreground" title={rule.address}>{rule.address}</span>}
        </span>
        <span className="truncate text-xs text-muted-foreground">
          {rule.latestReceivedAt
            ? t('settings:contactsMessageSummary', { count: rule.messageCount, date: formatListTime(rule.latestReceivedAt) })
            : t('settings:contactsMessageCount', { count: rule.messageCount })}
        </span>
      </div>
      <Button variant="outline" size="sm" disabled={busy} aria-label={t('settings:contactsUngroupLabel', { name: label })} onClick={onUngroup}>
        {t('settings:contactsUngroup')}
      </Button>
    </li>
  )
}

function MutedSenderRow({ address, name, busy, onUnmute }: { address: string; name: string | null; busy: boolean; onUnmute: () => void }) {
  const label = name ?? address
  return (
    <li className="flex items-center gap-3 rounded-lg px-2 py-2">
      <Avatar>
        <AvatarFallback className="text-white" style={{ backgroundColor: `hsl(${avatarHue(address)} 45% 42%)` }}>
          {initials({ name, address })}
        </AvatarFallback>
      </Avatar>
      <div className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-sm font-medium" title={label}>{label}</span>
        {name && <span className="truncate text-xs text-muted-foreground" title={address}>{address}</span>}
      </div>
      <Button variant="outline" size="sm" disabled={busy} aria-label={t('settings:contactsUnmuteLabel', { name: label })} onClick={onUnmute}>
        {t('settings:contactsUnmute')}
      </Button>
    </li>
  )
}
