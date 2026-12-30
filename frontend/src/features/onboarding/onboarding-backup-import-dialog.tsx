import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { CloudUploadIcon, FileImportIcon } from '@hugeicons/core-free-icons'
import { toast } from '@/components/ui/toast'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import type { E2eeBackupImportOutcome, E2eeMergePreview, E2eePickedBackup } from '@/generated/accounts'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { e2eeSyncKeys, invalidateSyncedCaches } from '@/lib/query-client'
import { normalizeRecoveryKeyInput } from '@/lib/recovery-key'

type UnlockMode = 'passphrase' | 'recoveryKey'

export type OnboardingBackupImportDialogProps = {
  client: MailxClient
  open: boolean
  onOpenChange: (open: boolean) => void
  onImported: (outcome: E2eeBackupImportOutcome) => void
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

/**
 * Compact `.mailxbak` backup restore modal embedded in the onboarding account
 * step so users migrating from MailX Desktop (or another instance) can restore
 * mailboxes, signatures, tags, rules, and preferences in one step.
 */
export function OnboardingBackupImportDialog({
  client,
  open,
  onOpenChange,
  onImported,
}: OnboardingBackupImportDialogProps) {
  const { t } = useTranslation(['onboarding', 'settings'])
  const queryClient = useQueryClient()
  const [picked, setPicked] = useState<E2eePickedBackup | null>(null)
  const [unlockMode, setUnlockMode] = useState<UnlockMode>('passphrase')
  const [passphrase, setPassphrase] = useState('')
  const [recoveryKey, setRecoveryKey] = useState('')
  const [preview, setPreview] = useState<E2eeMergePreview | null>(null)
  const [error, setError] = useState<unknown>(null)

  const reset = () => {
    setPicked(null)
    setUnlockMode('passphrase')
    setPassphrase('')
    setRecoveryKey('')
    setPreview(null)
    setError(null)
  }

  const handleOpenChange = (next: boolean) => {
    if (!next) reset()
    onOpenChange(next)
  }

  const pickMutation = useMutation({
    mutationFn: () => client.e2eeBackupPick(),
    onSuccess: (nextPicked) => {
      setError(null)
      if (!nextPicked) return
      setPicked(nextPicked)
      setUnlockMode('passphrase')
      setPassphrase('')
      setRecoveryKey('')
      setPreview(null)
    },
    onError: (err) => setError(err),
  })

  const unlockPayload =
    unlockMode === 'recoveryKey'
      ? { recoveryKey: normalizeRecoveryKeyInput(recoveryKey) }
      : { passphrase }

  const previewMutation = useMutation({
    mutationFn: () => {
      if (!picked) throw new Error('no backup selected')
      return client.e2eeBackupPreview({
        backupToken: picked.backupToken,
        ...unlockPayload,
      })
    },
    onSuccess: (nextPreview) => {
      setError(null)
      setPreview(nextPreview)
    },
    onError: (err) => setError(err),
  })

  const importMutation = useMutation({
    mutationFn: () => {
      if (!picked) throw new Error('no backup selected')
      return client.e2eeBackupImport({
        backupToken: picked.backupToken,
        ...unlockPayload,
        strategy: 'merge',
      })
    },
    onSuccess: (outcome) => {
      setError(null)
      invalidateSyncedCaches(queryClient)
      void queryClient.invalidateQueries({ queryKey: e2eeSyncKeys.status() })
      toast.success(
        t('settings:syncBackup.backupImportedNotice', { count: outcome.appliedRecords }),
      )
      reset()
      onOpenChange(false)
      onImported(outcome)
    },
    onError: (err) => setError(err),
  })

  const busy = pickMutation.isPending || previewMutation.isPending || importMutation.isPending
  const canPreview =
    Boolean(picked) &&
    (unlockMode === 'recoveryKey' ? recoveryKey.trim().length > 0 : passphrase.length > 0)

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-md" data-testid="onboarding-backup-import-dialog">
        <DialogHeader>
          <DialogTitle>{t('onboarding:account.importBackupTitle')}</DialogTitle>
          <DialogDescription>{t('onboarding:account.importBackupDescription')}</DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-3.5 py-1">
          {error ? <ErrorNotice message={errorText(error)} /> : null}

          <div className="flex items-center justify-between gap-3 rounded-xl bg-muted/45 px-3.5 py-3">
            <div className="flex min-w-0 items-center gap-2.5">
              <HugeiconsIcon
                icon={FileImportIcon}
                className="size-4 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
              <div className="min-w-0">
                <p className="truncate text-sm font-medium">
                  {picked ? picked.fileName : t('onboarding:account.importBackupNoFile')}
                </p>
                {picked && (
                  <p className="text-xs text-muted-foreground">{formatBytes(picked.sizeBytes)}</p>
                )}
              </div>
            </div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => pickMutation.mutate()}
            >
              <HugeiconsIcon icon={CloudUploadIcon} className="size-3.5" aria-hidden="true" />
              {picked
                ? t('onboarding:account.importBackupChangeFile')
                : t('onboarding:account.importBackupChooseFile')}
            </Button>
          </div>

          {picked && !preview && (
            <form
              className="flex flex-col gap-3"
              onSubmit={(event) => {
                event.preventDefault()
                if (!canPreview || busy) return
                previewMutation.mutate()
              }}
            >
              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant={unlockMode === 'passphrase' ? 'secondary' : 'ghost'}
                  onClick={() => {
                    setUnlockMode('passphrase')
                    setError(null)
                  }}
                >
                  {t('settings:syncBackup.passphraseLabel')}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={unlockMode === 'recoveryKey' ? 'secondary' : 'ghost'}
                  onClick={() => {
                    setUnlockMode('recoveryKey')
                    setError(null)
                  }}
                >
                  {t('settings:syncBackup.recoveryKey')}
                </Button>
              </div>

              {unlockMode === 'passphrase' ? (
                <div className="flex flex-col gap-1.5">
                  <label htmlFor="onboarding-backup-pass" className="text-xs font-medium">
                    {t('settings:syncBackup.passphraseLabel')}
                  </label>
                  <Input
                    id="onboarding-backup-pass"
                    type="password"
                    autoComplete="off"
                    value={passphrase}
                    onChange={(e) => setPassphrase(e.target.value)}
                    placeholder={t('settings:syncBackup.passphrasePlaceholder')}
                    disabled={busy}
                  />
                </div>
              ) : (
                <div className="flex flex-col gap-1.5">
                  <label htmlFor="onboarding-backup-recovery" className="text-xs font-medium">
                    {t('settings:syncBackup.recoveryKey')}
                  </label>
                  <Input
                    id="onboarding-backup-recovery"
                    type="text"
                    autoComplete="off"
                    value={recoveryKey}
                    onChange={(e) => setRecoveryKey(e.target.value)}
                    placeholder={t('settings:syncBackup.recoveryKeyPlaceholder')}
                    className="font-mono text-xs"
                    disabled={busy}
                  />
                </div>
              )}

              <Button type="submit" disabled={!canPreview || busy}>
                {previewMutation.isPending
                  ? t('onboarding:account.importBackupUnlocking')
                  : t('onboarding:account.importBackupPreview')}
              </Button>
            </form>
          )}

          {preview && (
            <div className="flex flex-col gap-2.5" data-testid="onboarding-backup-preview">
              <ul className="space-y-1 rounded-lg bg-muted/50 px-3 py-2.5 text-xs">
                <li>
                  {t('settings:syncBackup.previewAccounts', { count: preview.remoteAccountCount })}
                </li>
                <li>
                  {t('settings:syncBackup.previewSignatures', {
                    count: preview.remoteSignatureCount,
                  })}
                </li>
                <li>
                  {t('settings:syncBackup.previewTemplates', {
                    count: preview.remoteTemplateCount,
                  })}
                </li>
                <li>{t('settings:syncBackup.previewTags', { count: preview.remoteTagCount })}</li>
                <li>{t('settings:syncBackup.previewRules', { count: preview.remoteRuleCount })}</li>
                {preview.remoteContactCount > 0 && (
                  <li>
                    {t('settings:syncBackup.previewContacts', {
                      count: preview.remoteContactCount,
                    })}
                  </li>
                )}
                {preview.remoteOpenpgpKeyCount > 0 && (
                  <li>
                    {t('settings:syncBackup.previewOpenpgpKeys', {
                      count: preview.remoteOpenpgpKeyCount,
                    })}
                  </li>
                )}
                {preview.hasRemoteSecrets && (
                  <li className="text-amber-700 dark:text-amber-300">
                    {t('settings:syncBackup.previewHasSecrets')}
                  </li>
                )}
              </ul>
              <p className="text-xs leading-relaxed text-muted-foreground">
                {t('onboarding:account.importBackupMergeHint')}
              </p>
            </div>
          )}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="ghost"
            disabled={busy}
            onClick={() => handleOpenChange(false)}
          >
            {t('onboarding:account.importBackupCancel')}
          </Button>
          {preview && (
            <Button
              type="button"
              disabled={busy}
              onClick={() => importMutation.mutate()}
            >
              {importMutation.isPending
                ? t('onboarding:account.importBackupImporting')
                : t('onboarding:account.importBackupConfirm')}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
