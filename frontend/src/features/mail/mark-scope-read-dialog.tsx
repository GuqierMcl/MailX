import { useTranslation } from 'react-i18next'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { t } from '@/i18n'
import type { MarkScopeReadRequest } from './use-mark-scope-read'

export function MarkScopeReadDialog({
  pending,
  busy,
  onCancel,
  onConfirm,
}: {
  pending: MarkScopeReadRequest | null
  busy: boolean
  onCancel: () => void
  onConfirm: () => void
}) {
  useTranslation()
  const isFolder = pending?.scope.kind === 'folder'
  const description = pending
    ? pending.countsKnown && pending.unreadCount > 0
      ? t(isFolder ? 'mail:markScopeReadConfirmDescription' : 'mail:markScopeReadConfirmScopeDescription', { label: pending.label, count: pending.unreadCount })
      : t(isFolder ? 'mail:markScopeReadConfirmDescriptionUnknown' : 'mail:markScopeReadConfirmScopeDescriptionUnknown', { label: pending.label })
    : ''

  return (
    <AlertDialog open={pending !== null} onOpenChange={(open) => { if (!open && !busy) onCancel() }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {t('mail:markScopeReadConfirmTitle', { label: pending?.label ?? '' })}
          </AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{t('mail:cancel')}</AlertDialogCancel>
          <AlertDialogAction disabled={busy} onClick={onConfirm}>
            {t('mail:folderMenu.markAllRead')}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
