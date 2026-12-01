import { useQuery } from '@tanstack/react-query'
import type { MailHubFilter } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { ErrorNotice } from '@/components/error-notice'

export function MailHubFilterPicker({ client, accountId, revision, value, onChange }: {
  client: MailxClient
  accountId: string
  revision: string
  value: MailHubFilter | undefined
  onChange: (value: MailHubFilter | undefined) => void
}) {
  const directory = useQuery({
    queryKey: ['mailHubDirectory', accountId, revision],
    queryFn: () => client.mailHubDirectory(accountId),
    refetchInterval: 30_000,
  })
  const options = new Map<string, { filter: MailHubFilter; label: string }>()
  const add = (filter: MailHubFilter, label: string) => options.set(JSON.stringify(filter), { filter, label })
  add({ kind: 'unclassified' }, t('accounts:mailHubUnclassified'))
  for (const address of directory.data?.addresses ?? []) add({ kind: 'address', address }, `${t('accounts:mailHubMailbox')}: ${address}`)
  for (const { id, name } of directory.data?.projects ?? []) add({ kind: 'project', id }, `${t('accounts:mailHubProject')}: ${name}`)
  const selected = value ? JSON.stringify(value) : ''
  if (value && !options.has(selected)) add(value, value.kind === 'address' ? value.address : value.kind === 'project' ? value.id : t('accounts:mailHubUnclassified'))
  return <div className="shrink-0 space-y-1 px-3 pb-2">
    <select aria-label={t('accounts:mailHubFilter')} value={selected}
      onChange={(event) => onChange(options.get(event.target.value)?.filter)}
      className="h-8 max-w-full rounded-md border border-input bg-background px-2 text-xs">
      <option value="">{t('accounts:mailHubAll')}</option>
      {[...options].map(([key, { label }]) => <option key={key} value={key}>{label}</option>)}
    </select>
    {directory.isError && <ErrorNotice message={errorText(directory.error)} actionLabel={t('accounts:retryLoad')} onAction={() => void directory.refetch()} />}
  </div>
}
