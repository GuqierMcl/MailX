import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, Delete02Icon, Edit02Icon, FolderExportIcon, MailUpload01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { buildFolderTree, type FolderNode } from '@/features/mail/folder-tree'
import { folderLabel } from '@/features/mail/mailbox'
import { LocalFolderDialog } from '@/features/mail/local-folder-dialog'
import { ROLE_ICONS } from '@/features/mail/sidebar-shared'
import { loadMailTree } from '@/features/mail/mail-tree'
import { exportLocalFolder, importIntoLocalFolder } from '@/features/mail/local-folder-actions'
import type { Folder } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateAppearance } from './settings-queries'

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
  const settings = useSettings(client)
  const updateAppearance = useUpdateAppearance(client)
  const showOfflineMarker = settings.data?.settings.appearance.showOfflineMarker ?? true
  const [creating, setCreating] = useState(false)
  const [renaming, setRenaming] = useState<Folder | null>(null)
  const [removing, setRemoving] = useState<Folder | null>(null)
  const [busy, setBusy] = useState(false)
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
    <Button variant="outline" size="sm" onClick={() => { setProblem(null); setCreating(true) }}>
      <HugeiconsIcon icon={Add01Icon} strokeWidth={2} />
      {t('mail:localFolderCreate')}
    </Button>
  )

  const deleteFolder = async () => {
    if (!removing) return
    setBusy(true)
    try {
      await client.deleteLocalFolder(removing.id)
      await refresh()
    } catch (cause) {
      setProblem(cause)
    } finally {
      setBusy(false)
      setRemoving(null)
    }
  }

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
      <SettingsGroup title={t('settings:localFoldersList')} description={t('settings:localFoldersDescription')}>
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
                    <span className="text-xs text-muted-foreground">{t('settings:localFolderSystem')}</span>
                  ) : (
                    <>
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

      <SettingsGroup title={t('settings:offlineMarkerGroup')}>
        <SettingsRow label={t('settings:offlineMarker')} description={t('settings:offlineMarkerHint')} htmlFor="appearance.showOfflineMarker">
          <Switch
            id="appearance.showOfflineMarker"
            checked={showOfflineMarker}
            disabled={!settings.data}
            onCheckedChange={(showOfflineMarker) => updateAppearance.mutate({ showOfflineMarker })}
          />
        </SettingsRow>
        {settings.isError && (
          <ErrorNotice
            message={t('settings:readFailed')}
            detail={errorText(settings.error)}
            actionLabel={t('settings:retry')}
            onAction={() => void settings.refetch()}
            actionDisabled={settings.isFetching}
          />
        )}
        <SettingsSaveError update={updateAppearance} fields={['showOfflineMarker']} />
      </SettingsGroup>

      {creating && (
        <LocalFolderDialog
          open
          title={t('mail:localFolderCreateTitle')}
          description={t('mail:localFoldersHint')}
          submitLabel={t('mail:localFolderCreate')}
          onClose={() => setCreating(false)}
          onSubmit={async (name) => {
            await client.createLocalFolder(name)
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
      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('mail:localFolderDeleteTitle', { name: removing ? folderLabel(removing) : '' })}</AlertDialogTitle>
            <AlertDialogDescription>{t('mail:localFolderDeleteHint')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>{t('mail:cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={busy} onClick={() => void deleteFolder()}>
              {t('mail:localFolderDelete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}
