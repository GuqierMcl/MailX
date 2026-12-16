import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { DeleteFolderStrategy, Folder } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { folderLabel } from './mailbox'

export function FolderNameDialog({
  open,
  title,
  description,
  initialName = '',
  submitLabel,
  maxLength = 120,
  onClose,
  onSubmit,
}: {
  open: boolean
  title: string
  description?: string
  initialName?: string
  submitLabel: string
  maxLength?: number
  onClose: () => void
  onSubmit: (name: string) => Promise<void>
}) {
  useTranslation()
  const [name, setName] = useState(initialName)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await onSubmit(name)
      onClose()
    } catch (cause) {
      setError(cause)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          {description && <DialogDescription>{description}</DialogDescription>}
        </DialogHeader>
        <form onSubmit={submit} className="flex flex-col gap-4">
          <Field>
            <FieldLabel htmlFor="folder-name-input">{t('mail:localFolderName')}</FieldLabel>
            <Input
              id="folder-name-input"
              value={name}
              autoFocus
              maxLength={maxLength}
              disabled={busy}
              onChange={(event) => setName(event.target.value)}
            />
          </Field>
          {error != null && <ErrorNotice message={t('mail:folderOperationFailed')} detail={errorText(error)} />}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose} disabled={busy}>{t('mail:cancel')}</Button>
            <Button type="submit" disabled={busy || name.trim() === ''}>{submitLabel}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

export function DeleteFolderDialog({
  open,
  folder,
  hasSubfolders,
  hasTrash,
  isGmail = false,
  onClose,
  onConfirm,
}: {
  open: boolean
  folder: Folder
  hasSubfolders: boolean
  hasTrash: boolean
  isGmail?: boolean
  onClose: () => void
  onConfirm: (strategy: DeleteFolderStrategy) => Promise<void>
}) {
  useTranslation()
  const canMoveToTrash = hasTrash || isGmail
  const [strategy, setStrategy] = useState<DeleteFolderStrategy>(canMoveToTrash ? 'moveToTrash' : 'permanent')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  const effectiveStrategy: DeleteFolderStrategy = isGmail
    ? 'moveToTrash'
    : canMoveToTrash
      ? strategy
      : 'permanent'

  const confirm = async () => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await onConfirm(effectiveStrategy)
      onClose()
    } catch (cause) {
      setError(cause)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('mail:folderDeleteTitle', { name: folderLabel(folder) })}</DialogTitle>
          <DialogDescription>
            {isGmail
              ? t('mail:folderDeleteGmailHint')
              : !hasTrash
                ? t('mail:folderDeleteNoTrashHint')
                : hasSubfolders
                  ? t('mail:folderDeleteSubtreeNote')
                  : t('mail:folderDeleteMoveToTrashHint')}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3">
          {!isGmail && hasTrash && (
            <RadioGroup
              value={strategy}
              onValueChange={(value) => {
                if (value === 'moveToTrash' || value === 'permanent') setStrategy(value)
              }}
              className="gap-2.5"
            >
              <label className="flex cursor-pointer items-start gap-2.5 rounded-lg p-2 transition-colors hover:bg-foreground/5">
                <RadioGroupItem value="moveToTrash" disabled={busy} className="mt-0.5" />
                <span className="flex flex-col gap-0.5">
                  <span className="text-sm font-medium">{t('mail:folderDeleteMoveToTrash')}</span>
                  <span className="text-xs text-muted-foreground">{t('mail:folderDeleteMoveToTrashHint')}</span>
                </span>
              </label>
              <label className="flex cursor-pointer items-start gap-2.5 rounded-lg p-2 transition-colors hover:bg-foreground/5">
                <RadioGroupItem value="permanent" disabled={busy} className="mt-0.5" />
                <span className="flex flex-col gap-0.5">
                  <span className="text-sm font-medium">{t('mail:folderDeletePermanent')}</span>
                  <span className="text-xs text-muted-foreground">{t('mail:folderDeletePermanentHint')}</span>
                </span>
              </label>
            </RadioGroup>
          )}
          {hasSubfolders && (isGmail || !hasTrash) && (
            <p className="text-xs text-muted-foreground">{t('mail:folderDeleteSubtreeNote')}</p>
          )}
          {error != null && <ErrorNotice message={t('mail:folderOperationFailed')} detail={errorText(error)} />}
        </div>
        <DialogFooter>
          <Button type="button" variant="ghost" onClick={onClose} disabled={busy}>{t('mail:cancel')}</Button>
          <Button
            type="button"
            variant="destructive"
            disabled={busy}
            onClick={() => void confirm()}
          >
            {effectiveStrategy === 'permanent'
              ? t('mail:folderDeletePermanentConfirm')
              : t('mail:folderDeleteConfirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

export function EmptyFolderDialog({
  open,
  folder,
  onClose,
  onConfirm,
}: {
  open: boolean
  folder: Folder
  onClose: () => void
  onConfirm: () => Promise<void>
}) {
  useTranslation()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  const isJunk = folder.role === 'junk'
  const title = isJunk
    ? t('mail:folderEmptyJunkTitle', { name: folderLabel(folder) })
    : t('mail:folderEmptyTrashTitle', { name: folderLabel(folder) })
  const description = isJunk
    ? t('mail:folderEmptyJunkHint')
    : folder.origin === 'local'
      ? t('mail:folderEmptyLocalTrashHint')
      : t('mail:folderEmptyTrashHint')

  const confirm = async () => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await onConfirm()
      onClose()
    } catch (cause) {
      setError(cause)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        {error != null && <ErrorNotice message={t('mail:folderOperationFailed')} detail={errorText(error)} />}
        <DialogFooter>
          <Button type="button" variant="ghost" onClick={onClose} disabled={busy}>{t('mail:cancel')}</Button>
          <Button type="button" variant="destructive" disabled={busy} onClick={() => void confirm()}>
            {t('mail:folderEmptyConfirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

export function PinnedAliasDialog({
  open,
  folder,
  onClose,
  onSubmit,
}: {
  open: boolean
  folder: Folder
  onClose: () => void
  onSubmit: (alias: string) => Promise<void>
}) {
  useTranslation()
  const [alias, setAlias] = useState(folder.pinnedAlias ?? '')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  const submitValue = async (value: string) => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await onSubmit(value)
      onClose()
    } catch (cause) {
      setError(cause)
    } finally {
      setBusy(false)
    }
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    void submitValue(alias.trim())
  }

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('mail:pinnedAliasDialogTitle')}</DialogTitle>
          <DialogDescription>
            {t('mail:pinnedAliasDialogDescription', { name: folderLabel(folder) })}
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="flex flex-col gap-4">
          <Field>
            <FieldLabel htmlFor="pinned-alias-input">{t('mail:pinnedAliasLabel')}</FieldLabel>
            <Input
              id="pinned-alias-input"
              value={alias}
              placeholder={folderLabel(folder)}
              autoFocus
              maxLength={120}
              disabled={busy}
              onChange={(event) => setAlias(event.target.value)}
            />
          </Field>
          {error != null && <ErrorNotice message={t('mail:folderOperationFailed')} detail={errorText(error)} />}
          <DialogFooter>
            {folder.pinnedAlias && (
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                className="mr-auto"
                onClick={() => void submitValue('')}
              >
                {t('mail:pinnedAliasReset')}
              </Button>
            )}
            <Button type="button" variant="ghost" onClick={onClose} disabled={busy}>{t('mail:cancel')}</Button>
            <Button type="submit" disabled={busy}>{t('mail:save')}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
