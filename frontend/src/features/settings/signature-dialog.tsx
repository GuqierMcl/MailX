import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import type { Signature, SignatureEditorMode, StagedSignatureImage } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { RichFragmentEditor, type FragmentEditorHandle } from './rich-fragment-editor'
import { useSaveSignature } from './signature-queries'

type SignatureDialogProps = {
  client: MailxClient
  editing: Signature | null
  onClose: () => void
}

/**
 * Focused modal for creating or editing a single signature with a compact single-row toolbar.
 * A signature saved as HTML source opens in source mode; the rich editor is not mounted then, so
 * Tiptap never parses (and silently rewrites) its tables and inline styles behind the user's back.
 */
export function SignatureDialog({ client, editing, onClose }: SignatureDialogProps) {
  useTranslation(['settings', 'composer'])
  const save = useSaveSignature(client)
  const [name, setName] = useState(editing?.name ?? '')
  const [problem, setProblem] = useState<string | null>(null)
  const [mode, setMode] = useState<SignatureEditorMode>(editing?.editorMode ?? 'visual')
  const [sourceHtml, setSourceHtml] = useState(editing?.bodyHtml ?? '')
  // The source text as it was when the source editor was opened. Leaving source mode after editing
  // it would hand tables and inline styles to the rich editor, which rewrites (and loses) them.
  const [sourceBaseline, setSourceBaseline] = useState(editing?.editorMode === 'source' ? editing.bodyHtml : '')
  const [visualPrompt, setVisualPrompt] = useState(false)
  // Once the user converts to visual editing, an untouched source signature does not ask again.
  const [sourceDowngraded, setSourceDowngraded] = useState(false)
  const body = useRef<FragmentEditorHandle>(null)
  // Images staged in visual mode stay part of the request after switching to source editing.
  const [stagedFallback, setStagedFallback] = useState<StagedSignatureImage[]>([])
  const signatureId = editing?.id ?? null

  const switchMode = (next: SignatureEditorMode) => {
    if (next === mode) return
    if (next === 'source') {
      const html = body.current?.html() ?? sourceHtml
      setStagedFallback(body.current?.stagedImages() ?? stagedFallback)
      setSourceHtml(html)
      setSourceBaseline(html)
      setMode('source')
      return
    }
    const edited = sourceHtml !== sourceBaseline
    // A signature stored as source keeps its tables even when untouched; one opened as visual only
    // has something to lose once its source text differs from what the source editor opened with.
    if (edited || (editing?.editorMode === 'source' && !sourceDowngraded)) {
      setVisualPrompt(true)
      return
    }
    setMode('visual')
  }

  const keepSource = () => setVisualPrompt(false)

  const convertToVisual = () => {
    setSourceDowngraded(true)
    setVisualPrompt(false)
    setMode('visual')
  }

  const submit = async () => {
    const trimmedName = name.trim()
    if (!trimmedName) {
      setProblem(t('settings:signaturesNameRequired'))
      return
    }
    setProblem(null)
    try {
      await save.mutateAsync({
        existingImages: editing?.images,
        request: {
          id: signatureId,
          name: trimmedName,
          bodyHtml: mode === 'source' ? sourceHtml : body.current?.html() ?? editing?.bodyHtml ?? '',
          editorMode: mode,
          stagedImages: body.current?.stagedImages() ?? stagedFallback,
        },
      })
      onClose()
    } catch (error) {
      setProblem(errorText(error))
    }
  }

  return (
    <>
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
              <div className="flex items-center justify-between gap-2">
                <FieldLabel>{t('settings:signaturesBodyLabel')}</FieldLabel>
                <div role="group" aria-label={t('settings:signaturesEditorModeLabel')} className="flex items-center gap-0.5 rounded-md bg-muted p-0.5">
                  <Button
                    type="button"
                    variant={mode === 'visual' ? 'secondary' : 'ghost'}
                    size="xs"
                    aria-pressed={mode === 'visual'}
                    onClick={() => switchMode('visual')}
                  >
                    {t('settings:signaturesEditorVisual')}
                  </Button>
                  <Button
                    type="button"
                    variant={mode === 'source' ? 'secondary' : 'ghost'}
                    size="xs"
                    aria-pressed={mode === 'source'}
                    onClick={() => switchMode('source')}
                  >
                    {t('settings:signaturesEditorSource')}
                  </Button>
                </div>
              </div>
              <p className="text-xs text-muted-foreground">{t('settings:signaturesEditorModeHint')}</p>
              {visualPrompt && (
                <div role="status" className="flex flex-col gap-2 rounded-md border border-border bg-muted/40 p-3">
                  <p className="text-sm font-medium">{t('settings:signaturesVisualSwitchTitle')}</p>
                  <p className="text-xs text-muted-foreground">{t('settings:signaturesVisualSwitchBody')}</p>
                  <div className="flex flex-wrap justify-end gap-1.5">
                    <Button type="button" variant="ghost" size="xs" onClick={keepSource}>
                      {t('settings:signaturesVisualSwitchKeep')}
                    </Button>
                    <Button type="button" variant="destructive" size="xs" onClick={convertToVisual}>
                      {t('settings:signaturesVisualSwitchConfirm')}
                    </Button>
                  </div>
                </div>
              )}
              {mode === 'visual' ? (
                <RichFragmentEditor
                  client={client}
                  initialHtml={sourceHtml}
                  savedImages={editing?.images ?? []}
                  initialStagedImages={stagedFallback}
                  loadImage={(imageId) => client.signatureImagePreview(signatureId, imageId)}
                  ariaLabel={t('settings:signaturesBodyLabel')}
                  onProblem={setProblem}
                  handleRef={body}
                />
              ) : (
                <>
                  <Textarea
                    aria-label={t('settings:signaturesEditorSource')}
                    value={sourceHtml}
                    onChange={(event) => { setSourceHtml(event.target.value); if (problem) setProblem(null) }}
                    placeholder={t('settings:signaturesSourcePlaceholder')}
                    spellCheck={false}
                    className="min-h-[220px] max-h-[320px] resize-none overflow-y-auto font-mono text-xs/relaxed"
                  />
                  <p className="text-xs text-muted-foreground">{t('settings:signaturesSourceHint')}</p>
                </>
              )}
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
    </>
  )
}
