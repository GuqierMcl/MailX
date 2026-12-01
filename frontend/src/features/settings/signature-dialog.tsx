import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import type { Signature } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { RichFragmentEditor, type FragmentEditorHandle } from './rich-fragment-editor'
import { useSaveSignature } from './signature-queries'

type SignatureDialogProps = {
  client: MailxClient
  editing: Signature | null
  onClose: () => void
}

/** Focused modal for creating or editing a single signature with a compact single-row toolbar. */
export function SignatureDialog({ client, editing, onClose }: SignatureDialogProps) {
  useTranslation(['settings', 'composer'])
  const save = useSaveSignature(client)
  const [name, setName] = useState(editing?.name ?? '')
  const [problem, setProblem] = useState<string | null>(null)
  const body = useRef<FragmentEditorHandle>(null)
  const signatureId = editing?.id ?? null

  const submit = async () => {
    const trimmedName = name.trim()
    if (!trimmedName) {
      setProblem(t('settings:signaturesNameRequired'))
      return
    }
    setProblem(null)
    try {
      await save.mutateAsync({
        id: signatureId,
        name: trimmedName,
        bodyHtml: body.current?.html() ?? editing?.bodyHtml ?? '',
        stagedImages: body.current?.stagedImages() ?? [],
      })
      onClose()
    } catch (error) {
      setProblem(errorText(error))
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !save.isPending && onClose()}>
      <DialogContent className="sm:max-w-[540px]">
        <DialogHeader>
          <DialogTitle>{editing ? t('settings:signaturesDialogEdit') : t('settings:signaturesDialogNew')}</DialogTitle>
          <DialogDescription className="sr-only">{t('settings:signaturesDialogDescription')}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-4">
          <Field>
            <FieldLabel htmlFor="signature.name">{t('settings:signaturesNameLabel')}</FieldLabel>
            <Input
              id="signature.name"
              value={name}
              onChange={(event) => { setName(event.target.value); if (problem) setProblem(null) }}
              placeholder={t('settings:signaturesNamePlaceholder')}
              maxLength={120}
              autoFocus
            />
          </Field>
          <Field>
            <FieldLabel>{t('settings:signaturesBodyLabel')}</FieldLabel>
            <RichFragmentEditor
              client={client}
              initialHtml={editing?.bodyHtml ?? ''}
              savedImages={editing?.images ?? []}
              loadImage={(imageId) => client.signatureImagePreview(signatureId, imageId)}
              ariaLabel={t('settings:signaturesBodyLabel')}
              onProblem={setProblem}
              handleRef={body}
            />
          </Field>
          {problem && <ErrorNotice message={problem} />}
        </div>
        <DialogFooter>
          <Button type="button" variant="ghost" disabled={save.isPending} onClick={onClose}>
            {t('settings:signaturesCancel')}
          </Button>
          <Button type="button" disabled={save.isPending} onClick={() => void submit()}>
            {save.isPending ? t('settings:signaturesSaving') : t('settings:signaturesSave')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
