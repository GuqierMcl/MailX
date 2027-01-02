import type { BackupPreview } from '@/lib/mail-backup'

export function coverageCounts(value: BackupPreview) {
  const total = value.protectedCopies + value.waiting + value.failed
  const unknown = !!(value.unknownDate || value.uncertain || value.incompleteFolders || value.receptionGaps)
  return { total, unknown, percent: total ? +(100 * value.protectedCopies / total).toFixed(1) : 0 }
}
