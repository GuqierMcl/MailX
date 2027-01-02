import { useMemo } from 'react'
import { skipToken, useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { loadMailTree } from '@/features/mail/mail-tree'
import type { Account } from '@/generated/accounts'
import type { BackupScope, BackupSource } from '@/lib/mail-backup'
import { mailKeys } from '@/lib/query-client'
import { folderPaths, folderRange, type FolderRange } from './folder-range'
import { scopeKey } from './ranges'
import type { BackupHost } from './manager'

function matchesSource(source: BackupSource, account: Account, scope: BackupScope) {
  const { binding } = scope
  return !source.detachedAt && source.accountId === account.id && scope.accountId === account.id &&
    scope.mailboxSourceId === account.mailboxSourceId && binding?.sourceId === source.sourceId &&
    binding.collectionId === source.collectionId && binding.version === source.sourceVersion
}

// The editor already owns these queries. Standalone readers load them on demand.
// Detached sources must never borrow a replacement mailbox's folder names.
export function useSourceRange(host: BackupHost, source?: BackupSource, account?: Account, standalone = false) {
  return useAccountRange(host, source, account, standalone && !!source && !source.detachedAt).sourceRange
}

export function useAccountRange({ api, client }: BackupHost, source?: BackupSource, account?: Account, standalone = false) {
  const enabled = standalone && !!account
  const { data: tree } = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), enabled, staleTime: 0, retry: false })
  const { data: scope, isError } = useQuery({ queryKey: scopeKey(account), queryFn: account ? () => api.scope(account.id) : skipToken, enabled, staleTime: 0, retry: false })
  const range = useMemo(() => {
    if (isError || !account || !scope || scope.accountId !== account.id || scope.mailboxSourceId !== account.mailboxSourceId) return
    const folders = tree?.accounts.some(a => a.id === account.id && a.mailboxSourceId === account.mailboxSourceId) ? tree.folders : []
    return folderRange(scope, folders)
  }, [account, scope, tree, isError])
  const sourceRange = source && account && scope && matchesSource(source, account, scope) ? range : undefined
  return { range, sourceRange }
}

// Live scope supplies the allowed IDs. Tree metadata contributes only parents.
export function useScopePaths(scope: BackupScope) {
  const { data: tree } = useQuery<Awaited<ReturnType<typeof loadMailTree>>>({ queryKey: mailKeys.tree(), queryFn: skipToken })
  const range = useMemo(() => {
    const folders = tree?.accounts.some(a => a.id === scope.accountId && a.mailboxSourceId === scope.mailboxSourceId) ? tree.folders : []
    return folderRange(scope, folders)
  }, [scope, tree])
  return folderPaths(range)
}

// Only folders with retained copies are options. The original paths still identify past names
// and distinguish a recreated folder even if the mailbox displays the same label for both.
export function folderOptions(folders: BackupSource['folders'], range?: FolderRange) {
  const names = range && folderPaths(range, undefined, false)
  const paths = new Map<string, Set<string>>()
  const owners = new Map<string, Set<string>>()
  for (const { folderId, path } of folders) {
    if (!paths.has(folderId)) paths.set(folderId, new Set())
    paths.get(folderId)!.add(path)
    for (const name of [path, names?.get(folderId)]) {
      if (!name) continue
      if (!owners.has(name)) owners.set(name, new Set())
      owners.get(name)!.add(folderId)
    }
  }
  return Array.from(paths, ([folderId, saved]) => {
    const history = Array.from(saved)
    const name = names?.get(folderId)
    const original = history.join(' · ')
    const ambiguous = history.some(path => (owners.get(path)?.size ?? 0) > 1)
    const showPaths = name && (history.length > 1 || ambiguous || (owners.get(name)?.size ?? 0) > 1)
    const label = showPaths ? [...new Set([name, ...history])].join(' · ') : name || original
    return { folderId, label: label + (ambiguous ? ' [' + folderId + ']' : ''), current: name, original, unmatched: !!names && !name }
  })
}

export function useFolderChoices(source: BackupSource, range?: FolderRange) {
  const { t } = useTranslation('mail')
  return useMemo(() => folderOptions(source.folders, range).map(({ folderId, ...option }) => ({
    ...option, value: folderId, note: option.unmatched ? t('backup.mapping.unmatched') : undefined,
  })), [source.folders, range, t])
}
