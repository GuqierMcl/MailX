import { useQuery } from '@tanstack/react-query'
import { ErrorNotice } from '@/components/error-notice'
import { Field, FieldDescription, FieldError, FieldLabel } from '@/components/ui/field'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { folderLabel } from '@/features/mail/mailbox'
import type { Account, Folder } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'

const DEFAULT = '__default__'

function optionLabel(folder: Folder) {
  const role = folder.role === 'archive' ? t('mail:archive') : folder.role === 'drafts' ? t('mail:drafts') : folderLabel(folder)
  return role === folder.name ? role : `${role} · ${folder.name}`
}

export function SentFolderField({ client, account, value, onChange, error }: {
  client: MailxClient; account: Account; value: string | null; onChange: (id: string | null) => void; error: string | null
}) {
  const query = useQuery({
    queryKey: [...mailKeys.tree(), account.id, account.mailboxSourceId],
    queryFn: () => client.listFolders(account.id),
    enabled: client.available,
    staleTime: 0,
  })
  const folders = (query.data ?? []).filter((f) => f.accountId === account.id && f.selectable && f.role !== 'trash' && f.role !== 'junk')
  const items: Record<string, string> = {
    [DEFAULT]: t('accounts:sentFolderDefault'),
    ...Object.fromEntries(folders.map((f) => [f.id, optionLabel(f)])),
  }
  if (value && !items[value]) items[value] = query.isPending ? t('mail:loadingEllipsis') : t('accounts:sentFolderUnavailable')
  return (
    <Field data-invalid={error ? true : undefined}>
      <FieldLabel htmlFor="identity.sentFolder">{t('accounts:sentFolder')}</FieldLabel>
      <Select items={items} value={value ?? DEFAULT}
        onValueChange={(next: string | null) => next && onChange(next === DEFAULT ? null : next)}>
        <SelectTrigger id="identity.sentFolder" className="w-full" aria-invalid={!!error}><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem value={DEFAULT}>{items[DEFAULT]}</SelectItem>
          {folders.map((folder) => <SelectItem key={folder.id} value={folder.id}>{items[folder.id]}</SelectItem>)}
        </SelectContent>
      </Select>
      {value !== null && <FieldDescription>{t('accounts:sentFolderProviderCopy')}</FieldDescription>}
      {error && <FieldError>{error}</FieldError>}
      {query.isError && <ErrorNotice message={t('accounts:sentFoldersLoadFailed')} detail={errorText(query.error)}
        actionLabel={t('accounts:retryLoad')} onAction={() => void query.refetch()} />}
    </Field>
  )
}
