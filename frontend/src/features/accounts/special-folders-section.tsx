import { useMemo, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { toast } from '@/components/ui/toast'
import { SettingsDisclosure, SettingsRow } from '@/features/settings/settings-layout'
import type { Account, AccountFolderRoles, Folder, FolderRole } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'

const AUTO = '__auto__'

const OVERRIDABLE_ROLES: readonly FolderRole[] = ['archive', 'sent', 'drafts', 'junk', 'trash']

const ROLE_LABEL_KEYS = {
  archive: 'accounts:specialFoldersRoleArchive',
  sent: 'accounts:specialFoldersRoleSent',
  drafts: 'accounts:specialFoldersRoleDrafts',
  junk: 'accounts:specialFoldersRoleJunk',
  trash: 'accounts:specialFoldersRoleTrash',
} as const

type OverridableRole = keyof typeof ROLE_LABEL_KEYS

function folderPathLabel(folder: Folder, byId: Map<string, Folder>): string {
  const segments: string[] = [folder.name]
  const seen = new Set<string>([folder.id])
  let parentId = folder.parentId
  while (parentId && !seen.has(parentId)) {
    seen.add(parentId)
    const parent = byId.get(parentId)
    if (!parent) break
    segments.unshift(parent.name)
    parentId = parent.parentId
  }
  return segments.join(' / ')
}

export function SpecialFoldersDisclosure({
  client,
  account,
  disabled,
  onChanged,
}: {
  client: MailxClient
  account: Account
  disabled: boolean
  onChanged?: () => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const [open, setOpen] = useState(false)
  const [savingRole, setSavingRole] = useState<FolderRole | null>(null)

  const foldersQueryKey = [...mailKeys.tree(), account.id, account.mailboxSourceId] as const
  const rolesQueryKey = [...mailKeys.tree(), 'role-overrides', account.id, account.mailboxSourceId] as const

  const foldersQuery = useQuery({
    queryKey: foldersQueryKey,
    queryFn: () => client.listFolders(account.id),
    enabled: open && client.available,
    staleTime: 0,
  })

  const rolesQuery = useQuery({
    queryKey: rolesQueryKey,
    queryFn: () => client.getFolderRoleOverrides(account.id),
    enabled: open && client.available,
    staleTime: 0,
  })

  const allFolders = useMemo(() => foldersQuery.data ?? [], [foldersQuery.data])
  const byId = useMemo(() => new Map(allFolders.map((folder) => [folder.id, folder])), [allFolders])

  const eligibleFolders = useMemo(() => {
    const list = allFolders.filter(
      (folder) =>
        folder.accountId === account.id
        && folder.origin === 'remote'
        && folder.selectable
        && folder.role !== 'inbox'
        && !(folder.parentId === null && folder.name.toUpperCase() === 'INBOX')
        && !folder.onDemandSync
        && !folder.virtualSummary
        && !folder.systemProtected,
    )
    return list.sort((a, b) => folderPathLabel(a, byId).localeCompare(folderPathLabel(b, byId)))
  }, [account.id, allFolders, byId])

  const entryByRole = useMemo(() => {
    const entries = rolesQuery.data?.roles ?? []
    return new Map(entries.map((entry) => [entry.role, entry]))
  }, [rolesQuery.data])

  const customCount = useMemo(
    () => (rolesQuery.data?.roles ?? []).filter((entry) => entry.overrideFolderId !== null).length,
    [rolesQuery.data],
  )

  const summary = customCount > 0
    ? t('accounts:specialFoldersSummaryCustom', { count: customCount })
    : t('accounts:specialFoldersSummaryAuto')

  const loading = foldersQuery.isPending || rolesQuery.isPending
  const loadError = foldersQuery.error ?? rolesQuery.error

  async function handleChange(role: OverridableRole, next: string | null) {
    if (!next || savingRole !== null || disabled) return
    const targetFolderId = next === AUTO ? null : next
    const currentOverride = entryByRole.get(role)?.overrideFolderId ?? null
    if (targetFolderId === currentOverride) return
    setSavingRole(role)
    try {
      const updated: AccountFolderRoles = await client.setFolderRoleOverride(account.id, role, targetFolderId)
      queryClient.setQueryData(rolesQueryKey, updated)
      void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
      toast.success(t('accounts:specialFoldersSaved'))
      onChanged?.()
    } catch (cause) {
      toast.error(t('accounts:specialFoldersSaveFailed'), { description: errorText(cause) })
    } finally {
      setSavingRole(null)
    }
  }

  return (
    <SettingsDisclosure
      title={t('accounts:specialFoldersTitle')}
      summary={summary}
      open={open}
      onOpenChange={setOpen}
    >
      <p className="py-3 text-xs leading-relaxed text-muted-foreground">
        {t('accounts:specialFoldersDescription')}
      </p>
      {loadError ? (
        <div className="pb-3.5">
          <ErrorNotice
            message={t('accounts:specialFoldersLoadFailed')}
            detail={errorText(loadError)}
            actionLabel={t('accounts:retryLoad')}
            onAction={() => {
              void foldersQuery.refetch()
              void rolesQuery.refetch()
            }}
          />
        </div>
      ) : (
        (OVERRIDABLE_ROLES as readonly OverridableRole[]).map((role) => {
          const entry = entryByRole.get(role)
          const detectedFolder = entry?.detectedFolderId ? byId.get(entry.detectedFolderId) : undefined
          const autoLabel = detectedFolder
            ? t('accounts:specialFoldersAutoDetected', { folder: folderPathLabel(detectedFolder, byId) })
            : t('accounts:specialFoldersAutoNone')
          const items: Record<string, string> = {
            [AUTO]: autoLabel,
            ...Object.fromEntries(eligibleFolders.map((folder) => [folder.id, folderPathLabel(folder, byId)])),
          }
          const value = entry?.overrideFolderId ?? AUTO
          if (value !== AUTO && !items[value]) {
            items[value] = loading ? t('mail:loadingEllipsis') : t('accounts:specialFoldersUnavailable')
          }
          const selectId = `special-folder.${account.id}.${role}`
          return (
            <SettingsRow key={role} label={t(ROLE_LABEL_KEYS[role])} htmlFor={selectId}>
              <Select
                items={items}
                value={value}
                disabled={disabled || loading || savingRole !== null}
                onValueChange={(next) => void handleChange(role, next)}
              >
                <SelectTrigger id={selectId} className="w-56">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={AUTO}>{items[AUTO]}</SelectItem>
                  {eligibleFolders.map((folder) => (
                    <SelectItem key={folder.id} value={folder.id}>
                      {items[folder.id]}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingsRow>
          )
        })
      )}
    </SettingsDisclosure>
  )
}
