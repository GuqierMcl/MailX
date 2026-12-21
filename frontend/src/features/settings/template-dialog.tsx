import { useCallback, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Attachment01Icon, Cancel01Icon, UserAdd01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldDescription, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import type { SaveTemplateRequest, StagedTemplateAttachment, Template, TemplateAttachment, TemplateVariable } from '@/generated/accounts'
import { formatSize } from '@/features/mail/format'
import { recipientsFromAddresses, toMailAddresses, type Recipient } from '@/features/composer/address-parse'
import { RecipientField, type RecipientFieldHandle } from '@/features/composer/recipient-field'
import { SUBJECT_VARIABLES, subjectForDisplay, subjectForStorage, variableLabel } from '@/features/composer/template-variables'
import { VariableMenu } from '@/features/composer/variable-ui'
import type { MailxClient } from '@/lib/mailx-client'
import { RichFragmentEditor, type FragmentEditorHandle } from './rich-fragment-editor'
import { useTemplateMutation } from './template-queries'

type TemplateDialogProps = {
  client: MailxClient
  editing: Template | null
  onClose: () => void
}

/** The core's limits (`MAX_TEMPLATE_ATTACHMENTS`, `MAX_TEMPLATE_ATTACHMENT_BYTES`). */
const MAX_TEMPLATE_FILES = 20
const MAX_TEMPLATE_FILE_BYTES = 20 * 1024 * 1024

type ListedFile = { id: string; fileName: string; size: number; staged?: StagedTemplateAttachment }

/** Focused modal for one template: name, an optional subject for new mail, the body and its files. */
export function TemplateDialog({ client, editing, onClose }: TemplateDialogProps) {
  useTranslation(['settings', 'composer'])
  const save = useTemplateMutation((request: SaveTemplateRequest) => client.saveTemplate(request))
  const [name, setName] = useState(editing?.name ?? '')
  const [subject, setSubject] = useState(() => subjectForDisplay(editing?.subject ?? ''))
  const [to, setTo] = useState<Recipient[]>(() => recipientsFromAddresses(editing?.to ?? []))
  const [cc, setCc] = useState<Recipient[]>(() => recipientsFromAddresses(editing?.cc ?? []))
  const [bcc, setBcc] = useState<Recipient[]>(() => recipientsFromAddresses(editing?.bcc ?? []))
  const [showRecipients, setShowRecipients] = useState(
    () => (editing?.to.length ?? 0) + (editing?.cc.length ?? 0) + (editing?.bcc.length ?? 0) > 0,
  )
  const [files, setFiles] = useState<ListedFile[]>(() => (editing?.attachments ?? []).map((file: TemplateAttachment) => ({ ...file })))
  const [picking, setPicking] = useState(false)
  const [subjectMenu, setSubjectMenu] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const body = useRef<FragmentEditorHandle>(null)
  const toRef = useRef<RecipientFieldHandle>(null)
  const ccRef = useRef<RecipientFieldHandle>(null)
  const bccRef = useRef<RecipientFieldHandle>(null)
  const [subjectInput, setSubjectInput] = useState<HTMLInputElement | null>(null)
  const templateId = editing?.id ?? null
  const suggest = useCallback((query: string, limit?: number) => client.suggestContacts(query, limit, true), [client])
  const taken = useMemo(
    () => new Set([...to, ...cc, ...bcc].map((item) => item.address.toLowerCase())),
    [to, cc, bcc],
  )

  const addFiles = async () => {
    if (picking) return
    setPicking(true)
    setProblem(null)
    try {
      const picked = await client.addTemplateAttachments()
      if (!picked || picked.length === 0) return
      // Say it now rather than on save: a template holds at most 20 files, 20 MB together.
      const next = [...files, ...picked.map((staged) => ({ id: staged.id, fileName: staged.fileName, size: staged.size, staged }))]
      if (next.length > MAX_TEMPLATE_FILES || next.reduce((sum, file) => sum + file.size, 0) > MAX_TEMPLATE_FILE_BYTES) {
        setProblem(t('settings:templatesAttachmentLimit'))
        return
      }
      setFiles(next)
    } catch (error) {
      setProblem(errorText(error))
    } finally {
      setPicking(false)
    }
  }

  // `{{` in the subject opens the same menu, limited to what a subject can use.
  const onSubjectChange = (next: string) => {
    setSubject(next)
    if (next.endsWith('{{') && next.length > subject.length) {
      setSubject(next.slice(0, -2))
      setSubjectMenu(true)
    }
  }
  const insertInSubject = (key: TemplateVariable) => {
    setSubjectMenu(false)
    const input = subjectInput
    const token = `{${variableLabel(key)}}`
    const at = input?.selectionStart ?? subject.length
    setSubject((current) => current.slice(0, at) + token + current.slice(at))
    requestAnimationFrame(() => {
      input?.focus()
      input?.setSelectionRange(at + token.length, at + token.length)
    })
  }

  const submit = async () => {
    const trimmedName = name.trim()
    if (!trimmedName) {
      setProblem(t('settings:templatesNameRequired'))
      return
    }
    const finalTo = showRecipients ? (toRef.current?.flush() ?? to) : to
    const finalCc = showRecipients ? (ccRef.current?.flush() ?? cc) : cc
    const finalBcc = showRecipients ? (bccRef.current?.flush() ?? bcc) : bcc
    if ([...finalTo, ...finalCc, ...finalBcc].some((item) => !item.valid)) {
      setProblem(t('composer:validation.invalidRecipients'))
      return
    }
    setProblem(null)
    try {
      await save.mutateAsync({
        id: templateId,
        name: trimmedName,
        subject: subjectForStorage(subject.trim()),
        to: toMailAddresses(finalTo),
        cc: toMailAddresses(finalCc),
        bcc: toMailAddresses(finalBcc),
        bodyHtml: body.current?.html() ?? editing?.bodyHtml ?? '',
        stagedImages: body.current?.stagedImages() ?? [],
        keptAttachments: files.filter((file) => !file.staged).map((file) => file.id),
        stagedAttachments: files.flatMap((file) => (file.staged ? [file.staged] : [])),
      })
      onClose()
    } catch (error) {
      setProblem(errorText(error))
    }
  }

  const total = files.reduce((sum, file) => sum + file.size, 0)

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
          {showRecipients ? (
            <Field>
              <FieldLabel>{t('settings:templatesRecipientsLabel')}</FieldLabel>
              <div className="flex flex-col gap-0.5 rounded-lg bg-background/60 px-2.5 py-1 ring-1 ring-foreground/10">
                <RecipientField
                  label={t('composer:field.to')}
                  value={to}
                  fieldRef={toRef}
                  onChange={(next) => { setTo(next); if (problem) setProblem(null) }}
                  suggest={suggest}
                  exclude={taken}
                />
                <RecipientField
                  label={t('composer:field.cc')}
                  value={cc}
                  fieldRef={ccRef}
                  onChange={(next) => { setCc(next); if (problem) setProblem(null) }}
                  suggest={suggest}
                  exclude={taken}
                />
                <RecipientField
                  label={t('composer:field.bcc')}
                  value={bcc}
                  fieldRef={bccRef}
                  onChange={(next) => { setBcc(next); if (problem) setProblem(null) }}
                  suggest={suggest}
                  exclude={taken}
                />
              </div>
              <FieldDescription>{t('settings:templatesRecipientsDescription')}</FieldDescription>
            </Field>
          ) : (
            <div>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="-mx-2 gap-1.5 text-muted-foreground hover:text-foreground"
                onClick={() => setShowRecipients(true)}
              >
                <HugeiconsIcon icon={UserAdd01Icon} className="size-4 shrink-0" aria-hidden="true" />
                {t('settings:templatesRecipientsAdd')}
              </Button>
            </div>
          )}
          <Field>
            <FieldLabel htmlFor="template.subject">{t('settings:templatesSubjectLabel')}</FieldLabel>
            <Input
              ref={setSubjectInput}
              id="template.subject"
              value={subject}
              onChange={(event) => onSubjectChange(event.target.value)}
              placeholder={t('settings:templatesSubjectPlaceholder')}
              maxLength={998}
            />
            <FieldDescription>{t('settings:templatesSubjectDescription')}</FieldDescription>
            <VariableMenu
              open={subjectMenu}
              anchor={subjectInput}
              keys={SUBJECT_VARIABLES}
              onOpenChange={(open) => { if (!open) { setSubjectMenu(false); subjectInput?.focus() } }}
              onPick={insertInSubject}
            />
          </Field>
          <Field>
            <FieldLabel>{t('settings:templatesBodyLabel')}</FieldLabel>
            <RichFragmentEditor
              client={client}
              initialHtml={editing?.bodyHtml ?? ''}
              savedImages={editing?.images ?? []}
              loadImage={(imageId) => client.templateImagePreview(templateId, imageId)}
              ariaLabel={t('settings:templatesBodyLabel')}
              heightClassName="min-h-[220px] max-h-[320px]"
              onProblem={setProblem}
              handleRef={body}
              variables
              extraTools={(
                <IconButton size="icon-sm" className="mail-format-button" label={t('settings:templatesAddAttachment')} disabled={picking} onMouseDown={(event) => event.preventDefault()} onClick={() => void addFiles()}>
                  <HugeiconsIcon icon={Attachment01Icon} strokeWidth={1.8} aria-hidden />
                </IconButton>
              )}
            />
            {files.length > 0 && (
              <div data-slot="template-attachments" className="flex flex-col gap-1 pt-1">
                <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
                  <HugeiconsIcon icon={Attachment01Icon} className="size-3.5 shrink-0" />
                  <span>{t('composer:attachment.summary', { count: files.length, size: formatSize(total) })}</span>
                </div>
                <ul aria-label={t('settings:templatesAttachments')} className="flex max-h-28 flex-col overflow-y-auto">
                  {files.map((file) => (
                    <li key={file.id} className="group flex items-center gap-2 rounded-lg px-2 py-0.5 text-sm hover:bg-foreground/5">
                      <span className="min-w-0 flex-1 truncate" title={file.fileName}>{file.fileName}</span>
                      <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{formatSize(file.size)}</span>
                      <IconButton
                        type="button"
                        size="icon-xs"
                        label={t('composer:attachment.remove', { name: file.fileName })}
                        onClick={() => setFiles((current) => current.filter((item) => item.id !== file.id))}
                        className="shrink-0 opacity-60 group-hover:opacity-100 focus-visible:opacity-100"
                      >
                        <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" aria-hidden="true" />
                      </IconButton>
                    </li>
                  ))}
                </ul>
              </div>
            )}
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
