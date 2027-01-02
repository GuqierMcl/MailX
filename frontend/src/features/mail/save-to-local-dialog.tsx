import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { instanceStorageKey } from '@/lib/instance-storage'
import { randomUuid } from '@/lib/uuid'
import { toast } from '@/components/ui/toast'
import type { Folder, LocalFolderSave, MoveOriginal } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { buildFolderTree, type FolderNode } from './folder-tree'
import { folderLabel } from './mailbox'
import { LocalFolderDialog } from './local-folder-dialog'
import { removeAsUser } from './own-removals'
import { ROLE_ICONS } from './sidebar-shared'

export type SaveToLocalRequest = { emailIds: string[]; original?: MoveOriginal }

function flatten(nodes: FolderNode[], depth = 0): { folder: Folder; depth: number }[] {
  return nodes.flatMap((node) => [{ folder: node.folder, depth }, ...flatten(node.children, depth + 1)])
}

/**
 * Picks the local folder a copy goes to. The copies keep the whole original
 * MIME; the originals stay where they are unless the user ticks the box, which
 * deletes them behind a five-second undo. A first folder can be made here, so
 * the feature is discoverable without visiting settings.
 */
export function SaveToLocalDialog({ request, folders, client, onClose, onSaved, onFoldersChanged }: {
  request: SaveToLocalRequest
  folders: Folder[]
  client: MailxClient
  onClose: () => void
  onSaved: (save: LocalFolderSave) => void
  onFoldersChanged: () => void
}) {
  useTranslation()
  const requestIds = useRef(new Map<string, string>())
  const [deleteOriginal, setDeleteOriginal] = useState(false)
  const [creating, setCreating] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const rows = flatten(buildFolderTree(folders.filter((folder) => folder.origin === 'local'
    && folder.selectable && folder.role === 'other')))

  const save = async (folder: Folder) => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      if (request.original) {
        // Keep the request across a lost reply, reload or batch version change.
        const { batch, emailId } = request.original
        const key = instanceStorageKey('mailx.move.save.' + JSON.stringify([batch.accountId, batch.batchId, emailId, folder.id]))
        let requestId = requestIds.current.get(key) ?? randomUuid()
        try {
          requestId = sessionStorage.getItem(key) ?? requestId
          sessionStorage.setItem(key, requestId)
        } catch { /* Private browsing can disable storage. Keep the in-dialog retry. */ }
        requestIds.current.set(key, requestId)
        const copy = await client.saveMoveOriginal({ original: request.original, targetFolderId: folder.id, requestId })
        requestIds.current.delete(key)
        try { sessionStorage.removeItem(key) } catch { /* Storage disabled. */ }
        if (!copy) {
          toast.error(t('mail:moveCopyRemoved'))
          onClose()
        } else onSaved({ copiedIds: [copy], deletion: null })
        return
      }
      onSaved(await removeAsUser(client, ({ id }) => request.emailIds.includes(id),
        () => client.saveEmailsToLocal(request.emailIds, folder.id, deleteOriginal), ({ deletion }) => deletion !== null))
    } catch (cause) {
      setError(cause)
    } finally {
      setBusy(false)
    }
  }

  return (
    <>
      <Dialog open onOpenChange={(next) => { if (!next && !busy) onClose() }}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('mail:saveToLocalTitle')}</DialogTitle>
            <DialogDescription>{request.original ? t('mail:moveSaveDescription')
              : t('mail:saveToLocalDescription', { count: request.emailIds.length })}</DialogDescription>
          </DialogHeader>
          {rows.length === 0 ? (
            <div className="flex flex-col items-start gap-3">
              <p className="text-sm text-muted-foreground">{t('mail:saveToLocalEmpty')}</p>
              <Button variant="outline" size="sm" onClick={() => setCreating(true)}>
                <HugeiconsIcon icon={Add01Icon} strokeWidth={2} />
                {t('mail:localFolderCreate')}
              </Button>
            </div>
          ) : (
            <ul className="max-h-72 overflow-y-auto">
              {rows.map(({ folder, depth }) => (
                <li key={folder.id}>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void save(folder)}
                    className="flex w-full items-center gap-2 rounded-lg py-2 pr-2 text-left text-sm outline-none transition-colors hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
                    style={{ paddingLeft: `${depth * 16 + 8}px` }}
                  >
                    <HugeiconsIcon icon={ROLE_ICONS[folder.role]} strokeWidth={2} className="text-muted-foreground" />
                    <span className="truncate">{folderLabel(folder)}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
          {!request.original && <label className="flex items-start gap-2 text-sm">
            <Checkbox
              checked={deleteOriginal}
              disabled={busy}
              onCheckedChange={(checked) => setDeleteOriginal(checked === true)}
            />
            <span className="flex flex-col gap-0.5">
              <span>{t('mail:saveToLocalDeleteOriginal')}</span>
              <span className="text-xs text-muted-foreground">{t('mail:saveToLocalDeleteHint')}</span>
            </span>
          </label>}
          {error != null && <ErrorNotice message={t('mail:saveToLocalFailed')} detail={errorText(error)} />}
          <DialogFooter>
            <Button variant="ghost" disabled={busy} onClick={onClose}>{t('mail:cancel')}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      {creating && (
        <LocalFolderDialog
          open
          title={t('mail:localFolderCreateTitle')}
          description={t('mail:localFoldersHint')}
          submitLabel={t('mail:localFolderCreate')}
          onClose={() => setCreating(false)}
          onSubmit={async (name) => {
            await client.createLocalFolder(name)
            onFoldersChanged()
          }}
        />
      )}
    </>
  )
}
