import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Note01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Field, FieldDescription, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { toast } from '@/components/ui/toast'
import type { SaveTemplateFromDraftRequest, Template } from '@/generated/accounts'
import { useTemplateMutation, useTemplates } from '@/features/settings/template-queries'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { DraftUnsavedError, type DraftEditor } from './use-draft-editor'

type TemplateMenuProps = {
  client: MailxClient
  draftId: string
  editor: DraftEditor
  disabled: boolean
  /** Runs a body command and reports its failure in the composer's bar. */
  run: (command: () => Promise<unknown>) => Promise<void>
  onManage: () => void
}

/**
 * The composer bar's "Template" menu (sending.md section 17.10). Picking a template replaces what the user wrote
 * above the signature and quote; when the user has written something, a confirmation comes first.
 */
export function TemplateMenu({ client, draftId, editor, disabled, run, onManage }: TemplateMenuProps) {
  useTranslation('composer')
  const templates = useTemplates(client).data?.templates ?? []
  const [pending, setPending] = useState<{ template: Template | null } | null>(null)
  const [saving, setSaving] = useState(false)
  const active = templates.find((item) => item.id === editor.templateStamp.templateId) ?? null
  const templateFiles = editor.attachments.some((item) => item.fromTemplate && !item.inline)
  const label = active ? t('composer:template.current', { name: active.name }) : t('composer:template.choose')

  const apply = (template: Template | null) => void run(() => editor.applyTemplate(template?.id ?? null))
  const pick = (template: Template | null) => {
    if ((template?.id ?? null) === (active?.id ?? null) && editor.isUntouched()) return
    if (editor.isUntouched()) apply(template)
    else setPending({ template })
  }

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger
          render={
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className={cn(
                'h-8 max-w-44 gap-1.5 px-2.5 text-sm font-normal',
                active ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
              )}
              disabled={disabled}
              aria-label={label}
              title={label}
            />
          }
        >
          <HugeiconsIcon icon={Note01Icon} className="size-4 shrink-0" aria-hidden="true" />
          <span className="truncate">{active ? active.name : t('composer:template.button')}</span>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start" side="top" className="max-w-72 min-w-48">
          {templates.length === 0 && (
            <div className="px-2 py-1.5 text-xs text-muted-foreground">{t('composer:template.empty')}</div>
          )}
          {templates.map((template) => (
            <DropdownMenuItem key={template.id} onClick={() => pick(template)}>
              <span className="flex-1 truncate">{template.name}</span>
              {active?.id === template.id && <HugeiconsIcon icon={Tick02Icon} className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />}
            </DropdownMenuItem>
          ))}
          {active && (
            <DropdownMenuItem onClick={() => pick(null)}>
              <span className="flex-1 truncate">{t('composer:template.none')}</span>
            </DropdownMenuItem>
          )}
          <DropdownMenuSeparator />
          <DropdownMenuItem onClick={() => setSaving(true)}>{t('composer:template.saveAs')}</DropdownMenuItem>
          <DropdownMenuItem onClick={onManage}>{t('composer:template.manage')}</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      <AlertDialog open={pending !== null} onOpenChange={(open) => !open && setPending(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{pending?.template ? t('composer:template.replaceTitle') : t('composer:template.clearTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {pending?.template
                ? t(templateFiles ? 'composer:template.replaceDescriptionWithFiles' : 'composer:template.replaceDescription', { name: pending.template.name })
                : t(templateFiles ? 'composer:template.clearDescriptionWithFiles' : 'composer:template.clearDescription')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('composer:template.cancel')}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                const template = pending?.template ?? null
                setPending(null)
                apply(template)
              }}
            >
              {pending?.template ? t('composer:template.replace') : t('composer:template.clear')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {saving && <SaveTemplateDialog client={client} draftId={draftId} editor={editor} onClose={() => setSaving(false)} />}
    </>
  )
}

/** Names the template made from what the user wrote; the draft is saved first so nothing typed is left out. */
function SaveTemplateDialog({ client, draftId, editor, onClose }: {
  client: MailxClient
  draftId: string
  editor: DraftEditor
  onClose: () => void
}) {
  const save = useTemplateMutation((request: SaveTemplateFromDraftRequest) => client.saveTemplateFromDraft(request))
  const [name, setName] = useState('')
  // A forward's originals stay with that message; only files the user (or a template) added are offered.
  const files = editor.attachments.filter((item) => !item.inline && item.origin !== 'forwarded').length
  const recipientCount = new Set(
    [...(editor.fields?.to ?? []), ...(editor.fields?.cc ?? []), ...(editor.fields?.bcc ?? [])]
      .filter((item) => item.valid)
      .map((item) => item.address.trim().toLowerCase()),
  ).size
  const [includeAttachments, setIncludeAttachments] = useState(true)
  const [includeRecipients, setIncludeRecipients] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)

  const submit = async () => {
    const trimmed = name.trim()
    if (!trimmed) {
      setProblem(t('composer:template.nameRequired'))
      return
    }
    setProblem(null)
    try {
      const { ok } = await editor.flush()
      if (!ok) throw new DraftUnsavedError()
      await save.mutateAsync({
        draftId,
        name: trimmed,
        includeAttachments: files > 0 && includeAttachments,
        includeRecipients: recipientCount > 0 && includeRecipients,
      })
      toast.success(t('composer:template.saved', { name: trimmed }))
      onClose()
    } catch (error) {
      setProblem(error instanceof DraftUnsavedError ? t('composer:validation.unsaved') : errorText(error))
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !save.isPending && onClose()}>
      <DialogContent className="sm:max-w-[420px]">
        <DialogHeader>
          <DialogTitle>{t('composer:template.saveTitle')}</DialogTitle>
          <DialogDescription className="sr-only">
            {editor.kind === 'new' ? t('composer:template.saveDescriptionNew') : t('composer:template.saveDescriptionReply')}
          </DialogDescription>
        </DialogHeader>
        <form
          className="flex flex-col gap-4"
          onSubmit={(event) => { event.preventDefault(); void submit() }}
        >
          <Field>
            <FieldLabel htmlFor="composer.template.name">{t('composer:template.nameLabel')}</FieldLabel>
            <Input
              id="composer.template.name"
              value={name}
              onChange={(event) => { setName(event.target.value); if (problem) setProblem(null) }}
              placeholder={t('composer:template.namePlaceholder')}
              maxLength={120}
              autoFocus
            />
            <FieldDescription>
              {editor.kind === 'new' ? t('composer:template.saveDescriptionNew') : t('composer:template.saveDescriptionReply')}
            </FieldDescription>
          </Field>
          {recipientCount > 0 && (
            <label className="flex w-fit cursor-pointer items-center gap-2 text-sm">
              <Checkbox checked={includeRecipients} onCheckedChange={(value) => setIncludeRecipients(value === true)} />
              {t('composer:template.includeRecipients', { count: recipientCount })}
            </label>
          )}
          {files > 0 && (
            <label className="flex w-fit cursor-pointer items-center gap-2 text-sm">
              <Checkbox checked={includeAttachments} onCheckedChange={(value) => setIncludeAttachments(value === true)} />
              {t('composer:template.includeAttachments', { count: files })}
            </label>
          )}
          {problem && <ErrorNotice message={problem} />}
          <DialogFooter>
            <Button type="button" variant="ghost" disabled={save.isPending} onClick={onClose}>{t('composer:template.cancel')}</Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t('composer:template.saving') : t('composer:template.save')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
