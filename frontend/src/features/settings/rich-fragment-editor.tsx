import { useEffect, useImperativeHandle, useMemo, useRef, useState, type ReactNode, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { EditorContent, useEditor } from '@tiptap/react'
import { HugeiconsIcon } from '@hugeicons/react'
import { BracesIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { IconButton } from '@/components/icon-button'
import type { DraftAttachmentSummary, StagedSignatureImage } from '@/generated/accounts'
import { InlineImageController } from '@/features/composer/inline-image'
import { mailEditorOptions, shouldPreferHtmlPaste } from '@/features/composer/mail-body-editor-schema'
import { MailFormatToolbar, type MailFormatToolbarHandle } from '@/features/composer/mail-format-toolbar'
import { TableControlsBoundary, TableInteractiveLayer } from '@/features/composer/mail-table-controls'
import '@/features/composer/mail-body-editor.css'
import type { ActiveVariable, VariableHost } from '@/features/composer/template-variable-node'
import { VariableMenu, VariablePopover } from '@/features/composer/variable-ui'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'

/** A saved image the fragment already references. */
export type FragmentImage = { id: string; fileName: string; mediaType: string; size: number; contentId: string }

export type FragmentEditorHandle = {
  /** The current HTML. */
  html: () => string
  /** Images added in this session; the save request carries them. */
  stagedImages: () => StagedSignatureImage[]
}

type RichFragmentEditorProps = {
  client: MailxClient
  initialHtml: string
  savedImages: FragmentImage[]
  /** Preview bytes for a saved or just-staged image. */
  loadImage: (imageId: string) => Promise<ArrayBuffer>
  ariaLabel: string
  /** Height classes for the editing area. */
  heightClassName?: string
  /** Images staged before this mount (for example after a mode switch that unmounted the editor). */
  initialStagedImages?: StagedSignatureImage[]
  onProblem: (message: string | null) => void
  handleRef: Ref<FragmentEditorHandle>
  /** Templates: offer variables (toolbar button and typing `{{`) and full paragraph/block tools. */
  variables?: boolean
  /** More toolbar buttons, after the image/variable buttons. */
  extraTools?: ReactNode
}

const toSummary = (img: FragmentImage): DraftAttachmentSummary => ({ ...img, origin: 'user', inline: true, fromTemplate: false })

/**
 * Reusable rich-text editor for templates and visual signatures, sharing the
 * composer's schema and unified format toolbar.
 */
export function RichFragmentEditor({ client, initialHtml, savedImages, loadImage, ariaLabel, heightClassName, initialStagedImages, onProblem, handleRef, variables = false, extraTools }: RichFragmentEditorProps) {
  useTranslation('composer')
  const [stagedImages, setStagedImages] = useState<StagedSignatureImage[]>(initialStagedImages ?? [])
  const [pickingImage, setPickingImage] = useState(false)
  const [images] = useState(() => new InlineImageController())
  const [activeVariable, setActiveVariable] = useState<ActiveVariable | null>(null)
  const [variableMenu, setVariableMenu] = useState<{ anchor: Element | { getBoundingClientRect: () => DOMRect } } | null>(null)
  const rootRef = useRef<HTMLDivElement>(null)
  const toolbarRef = useRef<MailFormatToolbarHandle>(null)
  // Handed to the editor once; its handlers read the latest state setters.
  const [variableHost] = useState<VariableHost | null>(() => (variables ? {
    mode: 'template',
    onActivate: (active) => setActiveVariable(active),
    onTrigger: (caret) => setVariableMenu({ anchor: { getBoundingClientRect: () => caret } }),
  } : null))

  const attachmentSummaries = useMemo(
    () => [...savedImages.map(toSummary), ...stagedImages.map(({ id, fileName, mediaType, size, contentId }) => toSummary({ id, fileName, mediaType, size, contentId }))],
    [savedImages, stagedImages],
  )
  images.setLoader(loadImage)
  images.update(attachmentSummaries)
  useEffect(() => {
    images.attach()
    return () => images.detach()
  }, [images])

  const pasteRef = useRef<(files: File[]) => void>(() => undefined)
  // The rich editor keeps its own attributes and paste handler, but everything else — notably
  // transformPastedHTML: filterClipboardHtml — must come from the composer's options. A plain
  // override here would let pasted or dragged markup (including a source signature block) reach
  // the schema unfiltered and be rebuilt from its own HTML.
  const baseOptions = mailEditorOptions(images, variableHost, { tables: variables, tabIndent: false })
  const editor = useEditor({
    ...baseOptions,
    content: initialHtml || '<p></p>',
    editorProps: {
      ...baseOptions.editorProps,
      attributes: {
        role: 'textbox',
        'aria-multiline': 'true',
        'aria-label': ariaLabel,
        class: cn('mail-body-content overflow-y-auto rounded-b-[calc(var(--radius-lg)-1px)] px-3.5 py-3 text-sm leading-relaxed outline-none', heightClassName ?? 'min-h-[220px] max-h-[320px]'),
      },
      handlePaste(_view, event) {
        const files = Array.from(event.clipboardData?.files ?? []).filter((f) => f.type.startsWith('image/'))
        if (files.length === 0) return false
        if (shouldPreferHtmlPaste(event.clipboardData)) return false
        event.preventDefault()
        pasteRef.current(files)
        return true
      },
      handleKeyDown(view, event) {
        if (event.isComposing || !view.editable) return false
        if ((event.metaKey || event.ctrlKey) && !event.altKey && event.key.toLowerCase() === 'k') {
          event.preventDefault()
          toolbarRef.current?.openLink()
          return true
        }
        return false
      },
      handleDOMEvents: {
        click(view, event) {
          const anchor = event.target instanceof Element ? event.target.closest('a') : null
          if (!anchor || !view.dom.contains(anchor)) return false
          event.preventDefault()
          if (view.editable && editor) {
            const position = view.posAtDOM(anchor, 0)
            editor.commands.setTextSelection(position)
            toolbarRef.current?.openLink()
          }
          return true
        },
        auxclick(view, event) {
          const anchor = event.target instanceof Element ? event.target.closest('a') : null
          if (!anchor || !view.dom.contains(anchor)) return false
          event.preventDefault()
          return true
        },
      },
    },
  })

  useImperativeHandle(handleRef, () => ({
    html: () => editor?.getHTML() ?? initialHtml,
    stagedImages: () => stagedImages,
  }), [editor, initialHtml, stagedImages])

  const insertStaged = (items: StagedSignatureImage[]) => {
    if (!editor || items.length === 0) return
    setStagedImages((prev) => [...prev, ...items])
    const nodes = items.map((img) => ({
      type: 'inlineImage',
      attrs: { cid: img.contentId, alt: img.fileName },
    }))
    editor.chain().focus().insertContent(nodes).run()
  }

  useEffect(() => {
    pasteRef.current = (files: File[]) => {
      onProblem(null)
      void (async () => {
        const added: StagedSignatureImage[] = []
        try {
          for (const file of files) {
            const bytes = new Uint8Array(await file.arrayBuffer())
            const staged = await client.addSignatureImageBytes(file.name || 'image.png', bytes)
            added.push(staged)
          }
          insertStaged(added)
        } catch (error) {
          onProblem(errorText(error))
        }
      })()
    }
  })

  const pickImages = async () => {
    if (pickingImage) return
    setPickingImage(true)
    onProblem(null)
    try {
      const picked = await client.addSignatureImages()
      if (picked && picked.length > 0) insertStaged(picked)
    } catch (error) {
      onProblem(errorText(error))
    } finally {
      setPickingImage(false)
    }
  }

  return (
    <div ref={rootRef} className="mail-fragment-editor rounded-lg border border-input bg-background focus-within:ring-2 focus-within:ring-ring/30">
      <MailFormatToolbar
        editor={editor}
        preset={variables ? 'template' : 'signature'}
        tabIndent={false}
        client={client}
        imageDisabled={pickingImage}
        onInsertImage={() => void pickImages()}
        toolbarRef={toolbarRef}
        extraInsertTools={(
          <>
            {variables && (
              <IconButton
                size="icon-sm"
                className="mail-format-button"
                label={t('composer:variable.insert')}
                aria-haspopup="menu"
                onMouseDown={(event) => event.preventDefault()}
                onClick={(event) => setVariableMenu({ anchor: event.currentTarget })}
              >
                <HugeiconsIcon icon={BracesIcon} strokeWidth={1.8} aria-hidden />
              </IconButton>
            )}
            {extraTools}
          </>
        )}
      />
      <EditorContent editor={editor} />
      {variables && (
        <TableControlsBoundary>
          <TableInteractiveLayer
            editor={editor}
            containerRef={rootRef}
            onOpenLink={() => toolbarRef.current?.openLink()}
          />
        </TableControlsBoundary>
      )}
      {variables && (
        <>
          <VariableMenu
            open={variableMenu !== null}
            anchor={variableMenu?.anchor ?? null}
            onOpenChange={(open) => { if (!open) setVariableMenu(null) }}
            onPick={(key) => {
              setVariableMenu(null)
              editor?.chain().focus().insertTemplateVariable(key).run()
            }}
          />
          <VariablePopover
            active={activeVariable}
            mode="template"
            onClose={() => { setActiveVariable(null); editor?.commands.focus() }}
            onFallback={(pos, fallback) => editor?.commands.setVariableFallback(pos, fallback)}
            onFill={() => undefined}
          />
        </>
      )}
    </div>
  )
}
