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
import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { clientFailure, type ClientFailure } from '@/lib/mailx-client'

/** What the host reported before writing a temporary copy to open or copy an attachment. */
export type PendingAttachmentOpen = {
  fileName: string
  mimeType: string
  risk: 'none' | 'binary' | 'script'
  decrypted: boolean
  mode?: 'open' | 'copy'
}

/**
 * Confirms opening an attachment when it could run code (binary/script) or
 * when opening a decrypted OpenPGP attachment will temporarily write plaintext
 * to disk. Cancelling writes nothing and opens nothing.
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
  const [failed, setFailed] = useState<ClientFailure | null>(null)

  const risky = pending !== null && pending.risk !== 'none'
  const decrypted = pending?.decrypted ?? false
  const isCopy = pending?.mode === 'copy'
  const title = risky
    ? t('mail:openRiskTitle')
    : isCopy
      ? t('mail:copyDecryptedTitle')
      : t('mail:openDecryptedTitle')
  const confirmLabel = risky
    ? t('mail:openRiskConfirm')
    : isCopy
      ? t('mail:copyDecryptedConfirm')
      : t('mail:openDecryptedConfirm')

  return (
    <AlertDialog open={pending !== null} onOpenChange={(open) => {
      if (open || busy) return
      setFailed(null)
      onCancel()
    }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <div className="flex flex-col gap-2">
            {risky && pending && (
              <AlertDialogDescription>
                {t(pending.risk === 'binary' ? 'mail:openRiskBinary' : 'mail:openRiskScript', {
                  name: pending.fileName,
                  type: pending.mimeType,
                })}
              </AlertDialogDescription>
            )}
            {decrypted && pending && (
              <AlertDialogDescription>
                {t(isCopy ? 'mail:copyDecryptedPlaintextHint' : 'mail:openDecryptedPlaintextHint', { name: pending.fileName })}
              </AlertDialogDescription>
            )}
          </div>
        </AlertDialogHeader>
        {failed && <p role="alert" className="text-sm text-destructive">{errorText(failed)}</p>}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{t('mail:cancel')}</AlertDialogCancel>
          <AlertDialogAction
            disabled={busy}
            onClick={(event) => {
              event.preventDefault()
              setBusy(true)
              setFailed(null)
              void onConfirm().then(
                () => setBusy(false),
                (error: unknown) => { setBusy(false); setFailed(clientFailure(error)) },
              )
            }}
          >
            {confirmLabel}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
