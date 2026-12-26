import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { toast } from '@/components/ui/toast'
import type { Folder } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { removeAsUser } from './own-removals'

/**
 * Imports files into a local folder through the host picker and reports what
 * happened. The undo action removes every message this batch added.
 */
export async function importIntoLocalFolder(
  client: MailxClient,
  folder: Folder,
  refresh: () => void | Promise<unknown>,
) {
  const report = await client.importLocalMessages(folder.id)
  if (!report) return
  await refresh()
  const title = report.failed > 0
    ? t('mail:importPartial', { count: report.imported, failed: report.failed })
    : report.imported > 0
      ? report.duplicates > 0
        ? t('mail:importSkipped', { count: report.imported, duplicates: report.duplicates })
        : t('mail:imported', { count: report.imported })
      : report.duplicates > 0 ? t('mail:importAllDuplicates', { count: report.duplicates }) : t('mail:importNothing')
  const notify = report.imported > 0 ? toast.success : toast.info
  notify(title, report.imported > 0 ? {
    action: {
      label: t('mail:undo'),
      onClick: () => void (async () => {
        try {
          await removeAsUser(client, (email) => email.folderId === folder.id, () => client.undoLocalImport(report.batchId))
          await refresh()
        } catch (cause) {
          toast.error(t('mail:undoImportFailed'), { description: errorText(cause) })
        }
      })(),
    },
  } : undefined)
}

/** Exports a local folder as mboxrd through the host save dialog. */
export async function exportLocalFolder(client: MailxClient, folder: Folder) {
  if (await client.exportLocalFolder(folder.id) === 'saved') toast.success(t('mail:exported'))
}
