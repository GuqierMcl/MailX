import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, Delete02Icon, Edit02Icon, FolderExportIcon, MailUpload01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { toast } from '@/components/ui/toast'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { buildFolderTree, folderWithDescendants, type FolderNode } from '@/features/mail/folder-tree'
import { folderLabel } from '@/features/mail/mailbox'
import { removeAsUser } from '@/features/mail/own-removals'
import { LocalFolderDialog } from '@/features/mail/local-folder-dialog'
import { DeleteFolderDialog, EmptyFolderDialog } from '@/features/mail/folder-dialogs'
import { ROLE_ICONS } from '@/features/mail/sidebar-shared'
import { loadMailTree } from '@/features/mail/mail-tree'
import { exportLocalFolder, importIntoLocalFolder } from '@/features/mail/local-folder-actions'
import type { Folder } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { SettingsGroup, SettingsLoadError, SettingsPage } from './settings-layout'

type Listed = { folder: Folder; depth: number }

function listFolders(nodes: FolderNode[], depth = 0): Listed[] {
  return nodes.flatMap((node) => [{ folder: node.folder, depth }, ...listFolders(node.children, depth + 1)])
}

/**
 * Local folder management: create, rename and delete the folders that live on
 * this device. Deleting one leaves its mail in Trash, so this page can promise
 * that nothing disappears before Trash is emptied.
 */
export function LocalFoldersPane({ client }: { client: MailxClient }) {
  useTranslation(['settings', 'mail'])
  const queryClient = useQueryClient()
  const [creating, setCreating] = useState(false)
  const [creatingParent, setCreatingParent] = useState<Folder | null>(null)
  const [renaming, setRenaming] = useState<Folder | null>(null)
  const [removing, setRemoving] = useState<Folder | null>(null)
  const [emptying, setEmptying] = useState<Folder | null>(null)
  const [busyFolder, setBusyFolder] = useState<string | null>(null)
  const [problem, setProblem] = useState<unknown>(null)
  const tree = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client) })
  const refresh = () => queryClient.invalidateQueries({ queryKey: mailKeys.all })

  if (tree.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  }
  if (tree.isError) {
    return (
      <SettingsLoadError
        message={t('settings:localFoldersReadFailed')}
        error={tree.error}
        onRetry={() => void tree.refetch()}
        disabled={tree.isFetching}
      />
    )
  }

  const account = tree.data.accounts.find((row) => row.authentication.kind === 'local')
  const folders = account ? tree.data.folders.filter((folder) => folder.accountId === account.id) : []
  const rows = listFolders(buildFolderTree(folders))
  // The structural Trash alone is not a local folder the user made, so the page
  // still invites the first one; Trash is listed with the folders once they exist.
  const hasUserFolders = rows.some(({ folder }) => folder.role !== 'trash')
  const createButton = (
    <Button variant="outline" size="sm" onClick={() => { setProblem(null); setCreatingParent(null); setCreating(true) }}>
      <HugeiconsIcon icon={Add01Icon} strokeWidth={2} />
      {t('mail:localFolderCreate')}
    </Button>
  )

  const importInto = async (folder: Folder) => {
    setProblem(null)
    setBusyFolder(folder.id)
    try {
      await importIntoLocalFolder(client, folder, refresh)
    } catch (cause) {
      setProblem(cause)
    } finally {
      setBusyFolder(null)
    }
  }

  const exportFolder = async (folder: Folder) => {
    setProblem(null)
    setBusyFolder(folder.id)
    try {
      await exportLocalFolder(client, folder)
    } catch (cause) {
      setProblem(cause)
    } finally {
      setBusyFolder(null)
    }
  }

  return (
    <SettingsPage>
      <SettingsGroup title={t('settings:localFoldersList')} description={t('settings:localFoldersDescription')} anchor="localFolders.list">
        {!hasUserFolders ? (
          <div className="flex flex-col items-start gap-3">
            <p className="text-sm text-muted-foreground">{t('settings:localFoldersEmpty')}</p>
            {createButton}
          </div>
        ) : (
          <>
            <ul className="flex flex-col gap-1">
              {rows.map(({ folder, depth }) => (
                <li
                  key={folder.id}
                  className="group -mx-2 flex items-center gap-2 rounded-lg py-2 pr-2 transition-colors hover:bg-foreground/5"
                  style={{ paddingLeft: `${depth * 16 + 8}px` }}
                >
                  <HugeiconsIcon icon={ROLE_ICONS[folder.role]} className="size-4 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate text-sm">{folderLabel(folder)}</span>
                  {folder.role === 'trash' ? (
                    <>
                      <span className="text-xs text-muted-foreground">{t('settings:localFolderSystem')}</span>
                      <Button
                        variant="ghost" size="icon-sm"
                        aria-label={t('settings:localFolderEmptyTrashLabel', { name: folderLabel(folder) })}
                        disabled={folder.countsKnown && folder.totalCount === 0}
                        onClick={() => { setProblem(null); setEmptying(folder) }}
                      >
                        <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
                      </Button>
                    </>
                  ) : (
                    <>
                      {!folder.noInferiors && (
                        <Button
                          variant="ghost" size="icon-sm"
                          aria-label={t('settings:localFolderNewSubfolderLabel', { name: folderLabel(folder) })}
                          onClick={() => { setProblem(null); setCreatingParent(folder); setCreating(true) }}
                        >
                          <HugeiconsIcon icon={Add01Icon} strokeWidth={2} />
                        </Button>
                      )}
                      <Button
                        variant="ghost" size="icon-sm"
                        aria-label={t('settings:localFolderImportLabel', { name: folderLabel(folder) })}
                        disabled={busyFolder === folder.id}
                        onClick={() => void importInto(folder)}
                      >
                        <HugeiconsIcon icon={MailUpload01Icon} strokeWidth={2} />
                      </Button>
                      <Button
                        variant="ghost" size="icon-sm"
                        aria-label={t('settings:localFolderExportLabel', { name: folderLabel(folder) })}
                        disabled={busyFolder === folder.id}
                        onClick={() => void exportFolder(folder)}
                      >
                        <HugeiconsIcon icon={FolderExportIcon} strokeWidth={2} />
                      </Button>
                      <Button
                        variant="ghost" size="icon-sm"
                        aria-label={t('settings:localFolderRenameLabel', { name: folderLabel(folder) })}
                        onClick={() => { setProblem(null); setRenaming(folder) }}
                      >
                        <HugeiconsIcon icon={Edit02Icon} strokeWidth={2} />
                      </Button>
                      <Button
                        variant="ghost" size="icon-sm"
                        aria-label={t('settings:localFolderDeleteLabel', { name: folderLabel(folder) })}
                        onClick={() => { setProblem(null); setRemoving(folder) }}
                      >
                        <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
                      </Button>
                    </>
                  )}
                </li>
              ))}
            </ul>
            <div>{createButton}</div>
          </>
        )}
        {problem != null && <ErrorNotice message={t('mail:localFolderFailed')} detail={errorText(problem)} />}
      </SettingsGroup>

      {creating && (
        <LocalFolderDialog
          open
          title={t('mail:localFolderCreateTitle')}
          description={creatingParent
            ? t('mail:folderCreateUnder', { parent: folderLabel(creatingParent) })
            : t('mail:localFoldersHint')}
          submitLabel={t('mail:localFolderCreate')}
          onClose={() => { setCreating(false); setCreatingParent(null) }}
          onSubmit={async (name) => {
            if (creatingParent) {
              await client.createLocalFolder(name, creatingParent.id)
            } else {
              await client.createLocalFolder(name)
            }
            await refresh()
          }}
        />
      )}
      {renaming && (
        <LocalFolderDialog
          open
          title={t('mail:localFolderRenameTitle')}
          initialName={folderLabel(renaming)}
          submitLabel={t('mail:localFolderRename')}
          onClose={() => setRenaming(null)}
          onSubmit={async (name) => {
            await client.renameLocalFolder(renaming.id, name)
            await refresh()
          }}
        />
      )}
      {removing && (
        <DeleteFolderDialog
          open
          folder={removing}
          hasSubfolders={folders.some((row) => row.parentId === removing.id)}
          hasTrash={folders.some((row) => row.role === 'trash' && row.selectable)}
          onClose={() => setRemoving(null)}
          onConfirm={async (strategy) => {
            const subtree = folderWithDescendants(folders, removing.id)
            await removeAsUser<unknown>(client, (email) => subtree.includes(email.folderId), () => (
              strategy === 'moveToTrash' ? client.deleteLocalFolder(removing.id) : client.deleteFolder(removing.id, strategy)
            ))
            await refresh()
          }}
        />
      )}
      {emptying && (
        <EmptyFolderDialog
          open
          folder={emptying}
          onClose={() => setEmptying(null)}
          onConfirm={async () => {
            await removeAsUser(client, (email) => email.folderId === emptying.id, () => client.emptyFolder(emptying.id))
            toast.success(t('mail:folderEmptied', { name: folderLabel(emptying) }))
            await refresh()
          }}
        />
      )}
    </SettingsPage>
  )
}
