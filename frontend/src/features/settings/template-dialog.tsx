import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldDescription, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import type { SaveTemplateRequest, Template } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { RichFragmentEditor, type FragmentEditorHandle } from './rich-fragment-editor'
import { useTemplateMutation } from './template-queries'

type TemplateDialogProps = {
  client: MailxClient
  editing: Template | null
  onClose: () => void
}

/** Focused modal for one template: name, an optional subject for new mail, and the body. */
export function TemplateDialog({ client, editing, onClose }: TemplateDialogProps) {
  useTranslation(['settings', 'composer'])
  const save = useTemplateMutation((request: SaveTemplateRequest) => client.saveTemplate(request))
  const [name, setName] = useState(editing?.name ?? '')
  const [subject, setSubject] = useState(editing?.subject ?? '')
  const [problem, setProblem] = useState<string | null>(null)
  const body = useRef<FragmentEditorHandle>(null)
  const templateId = editing?.id ?? null

  const submit = async () => {
    const trimmedName = name.trim()
    if (!trimmedName) {
      setProblem(t('settings:templatesNameRequired'))
      return
    }
    setProblem(null)
    try {
      await save.mutateAsync({
        id: templateId,
        name: trimmedName,
        subject: subject.trim(),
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
      <DialogContent className="sm:max-w-[600px]">
        <DialogHeader>
          <DialogTitle>{editing ? t('settings:templatesDialogEdit') : t('settings:templatesDialogNew')}</DialogTitle>
          <DialogDescription className="sr-only">{t('settings:templatesDialogDescription')}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-4">
          <Field>
            <FieldLabel htmlFor="template.name">{t('settings:templatesNameLabel')}</FieldLabel>
            <Input
              id="template.name"
              value={name}
              onChange={(event) => { setName(event.target.value); if (problem) setProblem(null) }}
              placeholder={t('settings:templatesNamePlaceholder')}
              maxLength={120}
              autoFocus
            />
          </Field>
          <Field>
            <FieldLabel htmlFor="template.subject">{t('settings:templatesSubjectLabel')}</FieldLabel>
            <Input
              id="template.subject"
              value={subject}
              onChange={(event) => setSubject(event.target.value)}
              placeholder={t('settings:templatesSubjectPlaceholder')}
              maxLength={998}
            />
            <FieldDescription>{t('settings:templatesSubjectDescription')}</FieldDescription>
          </Field>
          <Field>
            <FieldLabel>{t('settings:templatesBodyLabel')}</FieldLabel>
            <RichFragmentEditor
              client={client}
              initialHtml={editing?.bodyHtml ?? ''}
              savedImages={editing?.images ?? []}
              loadImage={(imageId) => client.templateImagePreview(templateId, imageId)}
              ariaLabel={t('settings:templatesBodyLabel')}
              heightClassName="min-h-[240px] max-h-[360px]"
              onProblem={setProblem}
              handleRef={body}
            />
          </Field>
          {problem && <ErrorNotice message={problem} />}
        </div>
        <DialogFooter>
          <Button type="button" variant="ghost" disabled={save.isPending} onClick={onClose}>
            {t('settings:templatesCancel')}
          </Button>
          <Button type="button" disabled={save.isPending} onClick={() => void submit()}>
            {save.isPending ? t('settings:templatesSaving') : t('settings:templatesSave')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
