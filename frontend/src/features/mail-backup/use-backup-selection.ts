import { useState } from 'react'
import type { BackupCopy, BackupMessage } from '@/lib/mail-backup'

// Grants belong to one version of a copy in one source. Always render the
// latest row and forget the selection if a refresh invalidates that grant.
export function useBackupSelection(items: BackupMessage[]) {
  const [key, select] = useState<BackupCopy>()
  const selected = key && items.find(({ copy }) =>
    copy.collectionId === key.collectionId && copy.sourceId === key.sourceId &&
    copy.sourceVersion === key.sourceVersion && copy.copyId === key.copyId && copy.version === key.version)
  if (key && !selected) select(undefined)
  return { selected, select }
}
