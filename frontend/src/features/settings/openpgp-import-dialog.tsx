import { useId, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Spinner } from '@/components/ui/spinner'
import { Textarea } from '@/components/ui/textarea'
import type { OpenPgpImportCandidate, OpenPgpImportPreview, OpenPgpImportResult, OpenPgpKeySource } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { formatFingerprint, readKeyFile, useImportOpenPgpKeys } from './openpgp-queries'

/** Matches the core's `MAX_OPENPGP_IMPORT_BYTES`. */
const MAX_KEY_FILE_BYTES = 4 * 1024 * 1024
const KEY_FILE_TYPES = '.asc,.gpg,.pgp,.key,.pub,.sec,.txt,application/pgp-keys'

type Review = { source: OpenPgpKeySource; preview: OpenPgpImportPreview; chosen: Set<string> }

/**
 * Two steps, like other OpenPGP apps: read the pasted text or picked file and
 * show what it holds, then import the keys the user keeps ticked. A passphrase
 * is asked for only when a chosen secret key is protected.
 */
export function OpenPgpImportDialog({ client, open, onClose, onImported }: {
  client: MailxClient
  open: boolean
  onClose: () => void
  onImported: (result: OpenPgpImportResult) => void
}) {
  useTranslation()
  const [text, setText] = useState('')
  const [reading, setReading] = useState(false)
  const [readError, setReadError] = useState<string | null>(null)
  const [review, setReview] = useState<Review | null>(null)
  const [passphrase, setPassphrase] = useState('')
  const fileInput = useRef<HTMLInputElement>(null)
  const importKeys = useImportOpenPgpKeys(client)
  const passphraseId = useId()

  const reset = () => {
    setText('')
    setReading(false)
    setReadError(null)
    setReview(null)
    setPassphrase('')
    importKeys.reset()
  }
  const close = () => {
    reset()
    onClose()
  }
  /** Leaves the review step but keeps the pasted text. */
  const back = () => {
    setReview(null)
    setPassphrase('')
    importKeys.reset()
  }

  const read = async (source: OpenPgpKeySource) => {
    setReading(true)
    setReadError(null)
    try {
      const preview = await client.previewOpenPgpImport(source)
      setReview({ source, preview, chosen: new Set(preview.candidates.map((candidate) => candidate.key.fingerprint)) })
    } catch (cause) {
      setReadError(errorText(cause))
    } finally {
      setReading(false)
    }
  }

  const pickFile = async (file: File | undefined) => {
    if (!file) return
    if (file.size > MAX_KEY_FILE_BYTES) {
      setReadError(t('errors:openPgpKeyTooLarge'))
      return
    }
    try {
      await read({ kind: 'file', base64: await readKeyFile(file) })
    } catch (cause) {
      setReadError(errorText(cause))
    }
  }

  const toggle = (fingerprint: string, checked: boolean) => {
    if (!review) return
    const chosen = new Set(review.chosen)
    if (checked) chosen.add(fingerprint)
    else chosen.delete(fingerprint)
    setReview({ ...review, chosen })
    importKeys.reset()
  }

  const needsPassphrase = review?.preview.candidates.some((candidate) =>
    review.chosen.has(candidate.key.fingerprint) && candidate.secretLocked && candidate.existing !== 'secret') ?? false

  const submit = () => {
    if (!review || review.chosen.size === 0) return
    importKeys.mutate({
      source: review.source,
      fingerprints: [...review.chosen],
      passphrase: needsPassphrase ? passphrase : null,
    }, {
      onSuccess: (result) => {
        reset()
        onImported(result)
      },
    })
  }

  return (
    <Dialog open={open} onOpenChange={(next) => !next && close()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t('settings:openpgpImportTitle')}</DialogTitle>
          <DialogDescription>{review ? t('settings:openpgpImportReviewHint') : t('settings:openpgpImportHint')}</DialogDescription>
        </DialogHeader>

        {!review ? (
          <div className="flex flex-col gap-3">
            <Textarea
              aria-label={t('settings:openpgpImportPasteLabel')}
              placeholder="-----BEGIN PGP PUBLIC KEY BLOCK-----"
              value={text}
              onChange={(event) => setText(event.target.value)}
              spellCheck={false}
              className="h-40 resize-none font-mono text-xs"
            />
            <input ref={fileInput} type="file" accept={KEY_FILE_TYPES} hidden data-testid="openpgp-key-file"
              onChange={(event) => {
                const file = event.target.files?.[0]
                event.target.value = ''
                void pickFile(file)
              }} />
            {readError && <ErrorNotice message={t('settings:openpgpReadFailed')} detail={readError} />}
          </div>
        ) : (
          <div className="flex max-h-[50vh] flex-col gap-3 overflow-y-auto">
            <ul className="flex flex-col gap-2">
              {review.preview.candidates.map((candidate) => (
                <CandidateRow key={candidate.key.fingerprint} candidate={candidate}
                  checked={review.chosen.has(candidate.key.fingerprint)}
                  onCheckedChange={(checked) => toggle(candidate.key.fingerprint, checked)} />
              ))}
            </ul>
            {review.preview.skipped > 0 && (
              <p className="text-xs text-muted-foreground">{t('settings:openpgpImportSkipped', { count: review.preview.skipped })}</p>
            )}
            {needsPassphrase && (
              <div className="flex flex-col gap-1.5">
                <label htmlFor={passphraseId} className="text-sm font-medium">{t('settings:openpgpPassphrase')}</label>
                <Input id={passphraseId} type="password" autoComplete="off" value={passphrase}
                  onChange={(event) => {
                    setPassphrase(event.target.value)
                    importKeys.reset()
                  }}
                  onKeyDown={(event) => { if (event.key === 'Enter') submit() }} />
                <p className="text-xs text-muted-foreground">{t('settings:openpgpPassphraseHint')}</p>
              </div>
            )}
            {importKeys.isError && <ErrorNotice message={t('settings:openpgpImportFailed')} detail={errorText(importKeys.error)} />}
          </div>
        )}

        <DialogFooter>
          {!review ? (
            <>
              <Button variant="outline" disabled={reading} onClick={() => fileInput.current?.click()}>
                {t('settings:openpgpChooseFile')}
              </Button>
              <Button disabled={reading || !text.trim()} onClick={() => void read({ kind: 'armored', text })}>
                {reading && <Spinner className="size-4" />}
                {t('settings:openpgpReadKeys')}
              </Button>
            </>
          ) : (
            <>
              <Button variant="outline" disabled={importKeys.isPending} onClick={back}>{t('settings:openpgpBack')}</Button>
              <Button disabled={importKeys.isPending || review.chosen.size === 0 || (needsPassphrase && !passphrase)} onClick={submit}>
                {importKeys.isPending && <Spinner className="size-4" />}
                {t('settings:openpgpImportChosen', { count: review.chosen.size })}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function CandidateRow({ candidate, checked, onCheckedChange }: {
  candidate: OpenPgpImportCandidate
  checked: boolean
  onCheckedChange: (checked: boolean) => void
}) {
  const { key } = candidate
  const id = useId()
  const primary = key.userIds[0]
  const existing = candidate.existing === 'secret' || (candidate.existing === 'public' && !key.hasSecret)
    ? t('settings:openpgpAlreadyImported')
    : candidate.existing === 'public' ? t('settings:openpgpAddsSecretKey') : null
  return (
    <li className="flex items-start gap-3 rounded-lg bg-foreground/[0.03] px-3 py-2.5">
      <Checkbox id={id} checked={checked} onCheckedChange={onCheckedChange} className="mt-0.5" />
      <label htmlFor={id} className="flex min-w-0 flex-1 flex-col gap-1">
        <span className="truncate text-sm font-medium">{primary?.value ?? key.keyId}</span>
        <span
          className="font-mono text-[11px] break-all text-muted-foreground select-all"
          onClick={(event) => event.stopPropagation()}
        >
          {formatFingerprint(key.fingerprint)}
        </span>
        <span className="flex flex-wrap gap-1.5">
          {key.hasSecret && <Badge variant="secondary">{t('settings:openpgpSecretKey')}</Badge>}
          {key.status !== 'valid' && <Badge variant="destructive">{t(`settings:openpgpStatus_${key.status}`)}</Badge>}
          {existing && <Badge variant="outline">{existing}</Badge>}
        </span>
      </label>
    </li>
  )
}
