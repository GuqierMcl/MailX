import { useState } from 'react'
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

/** What the host reported about a file the default program could execute. */
export type PendingAttachmentOpen = {
  fileName: string
  mimeType: string
  risk: 'binary' | 'script'
}

/**
 * Asks before an attachment the system would run is opened. The host writes
 * nothing until this is answered, and cancelling leaves no copy behind.
 */
export function AttachmentOpenDialog({
  pending,
  onCancel,
  onConfirm,
}: {
  pending: PendingAttachmentOpen | null
  onCancel: () => void
  onConfirm: () => Promise<void>
}) {
  useTranslation()
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState(false)

  return (
    <AlertDialog open={pending !== null} onOpenChange={(open) => {
      if (open || busy) return
      // Leaving the dialog clears an earlier failure so the next file starts clean.
      setFailed(false)
      onCancel()
    }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('mail:openRiskTitle')}</AlertDialogTitle>
          <AlertDialogDescription>
            {pending
              ? t(pending.risk === 'binary' ? 'mail:openRiskBinary' : 'mail:openRiskScript', {
                name: pending.fileName,
                type: pending.mimeType,
              })
              : ''}
          </AlertDialogDescription>
        </AlertDialogHeader>
        {failed && <p role="alert" className="text-sm text-destructive">{t('mail:openRiskFailed')}</p>}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{t('mail:cancel')}</AlertDialogCancel>
          <AlertDialogAction
            disabled={busy}
            onClick={(event) => {
              // Keeps the dialog open while the host opens the file, so a
              // failure can still be explained here.
              event.preventDefault()
              setBusy(true)
              void onConfirm().then(
                () => setBusy(false),
                () => { setBusy(false); setFailed(true) },
              )
            }}
          >
            {t('mail:openRiskConfirm')}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
