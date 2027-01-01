import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useEffect, useImperativeHandle, useRef, useState, type Ref } from 'react'
import { createPortal } from 'react-dom'
import { EditorContent, useEditor, useEditorState } from '@tiptap/react'
import { DOMParser as ProseMirrorDOMParser } from '@tiptap/pm/model'
import { EditorState, Selection } from '@tiptap/pm/state'
import { HugeiconsIcon } from '@hugeicons/react'
import { MoreHorizontalIcon } from '@hugeicons/core-free-icons'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import type { DraftAttachmentSummary, InlineImage } from '@/generated/accounts'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { ComposeAi, type ComposeAiProps } from './ai/compose-ai-layer'
import { InlineImageController } from './inline-image'
import { clipboardMayContainFiles, mailEditorOptions, shouldPreferHtmlPaste } from './mail-body-editor-schema'
import { MailFormatToolbar, type MailFormatToolbarHandle } from './mail-format-toolbar'
import { TableControlsBoundary, TableInteractiveLayer } from './mail-table-controls'
import { expandReplyQuote, ReplyQuoteFold, replyQuoteFoldKey } from './reply-quote-fold'
import { hasFilledMarks, type ActiveVariable, type VariableHost } from './template-variable-node'
import { VariablePopover } from './variable-ui'
import './mail-body-editor.css'

export type MailBodySelection = { from: number; to: number }
/** How long a value the core filled in stays highlighted; matches the CSS animation. */
const FILLED_HIGHLIGHT_MS = 1600
/** Where a drop on the body would land: a document position and the caret to draw there (viewport pixels). */
export type MailBodyDropTarget = { position: number; caret: { left: number; top: number; height: number } }
export type MailBodyEditorHandle = {
  focus: (position?: 'start' | 'end') => void
  getSelection: () => MailBodySelection | null
  setSelection: (selection: MailBodySelection) => void
  /** Inserts the images at `at` (a document position) or the cursor, in order, and leaves the cursor after the last one. */
  insertInlineImages: (images: readonly InlineImage[], at?: number) => void
  /** The drop target under a viewport point, or `null` when the point is not over the editable body. */
  dropTargetAt: (point: { x: number; y: number }) => MailBodyDropTarget | null
  /** Selects the first template variable still waiting for a value and opens its fill-in box. */
  focusPendingVariable: () => boolean
}

type MailBodyEditorProps = {
  /** HTML returned by the core, which has already applied the outgoing whitelist. */
  value: string
  onChange: (html: string) => void
  readOnly?: boolean
  editorRef?: Ref<MailBodyEditorHandle>
  /** The draft's attachments, to resolve `cid:` references, and the host call that renders one. */
  inlineImages?: { attachments: readonly DraftAttachmentSummary[]; loadPreview: (attachmentId: string) => Promise<ArrayBuffer> }
  /** Shows the image button when set. */
  onInsertImage?: () => void
  /** Files or OS clipboard paste handled by the composer (valid images inline, other files attached). */
  onPasteClipboard?: (files: File[]) => void
  /** Image files found on the clipboard; the host stores them and inserts the nodes. */
  onPasteImages?: (files: File[]) => void
  /** Fold the quoted original of a reply (display only); read when the editor starts. */
  foldReplyQuote?: boolean
  /** Writing help (ai-chat-ui.md 5.3); absent where the host offers none. */
  ai?: Omit<ComposeAiProps, 'editor' | 'readOnly' | 'toolbarSlot'>
  /** Optional host client for loading installed system fonts in the toolbar. */
  client?: MailxClient
}

/** A host-independent editor. Draft revisions, saving and sending live outside. */
export default function MailBodyEditor({ value, onChange, readOnly = false, editorRef, inlineImages, onInsertImage, onPasteClipboard, onPasteImages, foldReplyQuote = false, ai, client }: MailBodyEditorProps) {
  const { i18n } = useTranslation('composer')
  const [aiSlot, setAiSlot] = useState<HTMLDivElement | null>(null)
  const root = useRef<HTMLDivElement>(null)
  const toolbarRef = useRef<MailFormatToolbarHandle>(null)
  const pasteClipboard = useRef(onPasteClipboard)
  useEffect(() => { pasteClipboard.current = onPasteClipboard }, [onPasteClipboard])
  const pasteImages = useRef(onPasteImages)
  useEffect(() => { pasteImages.current = onPasteImages }, [onPasteImages])
  const [images] = useState(() => new InlineImageController())
  if (inlineImages) images.setLoader(inlineImages.loadPreview)
  // Synchronous so the first paint already knows which images exist.
  images.update(inlineImages?.attachments ?? [])
  useEffect(() => {
    images.attach()
    return () => images.detach()
  }, [images])
  // The editor starts once; whether it folds is decided then.
  const [foldQuote] = useState(foldReplyQuote)
  // Variables a template left waiting (no recipient yet): picking one opens a small fill-in box.
  const [activeVariable, setActiveVariable] = useState<ActiveVariable | null>(null)
  const [variableHost] = useState<VariableHost>(() => ({ mode: 'draft', onActivate: (active) => setActiveVariable(active) }))
  const deferredExternalValue = useRef<string | null>(null)
  const deferredFilledClear = useRef(false)
  const [deferredSyncTick, setDeferredSyncTick] = useState(0)
  const [deferredFilledTick, setDeferredFilledTick] = useState(0)
  const options = mailEditorOptions(images, variableHost)
  const editor = useEditor({
    ...options,
    extensions: [...(options.extensions ?? []), ReplyQuoteFold.configure({ enabled: foldQuote })],
    content: value,
    editable: !readOnly,
    autofocus: false,
    // Tiptap's hook updates callbacks without recreating the editor.
    onUpdate: ({ editor: current }) => {
      // When an authoritative external reload arrived while composing, let it
      // apply after composition exits instead of echoing superseded local text.
      if (deferredExternalValue.current !== null) return
      onChange(current.getHTML())
    },
    editorProps: {
      ...options.editorProps,
      handlePaste(view, event) {
        if (!view.editable || shouldPreferHtmlPaste(event.clipboardData)) return false
        if (pasteClipboard.current && clipboardMayContainFiles(event.clipboardData, supports('osClipboardFiles'))) {
          event.preventDefault()
          pasteClipboard.current(Array.from(event.clipboardData?.files ?? []))
          return true
        }
        const files = Array.from(event.clipboardData?.files ?? []).filter((file) => file.type.startsWith('image/'))
        if (files.length === 0 || !pasteImages.current) return false
        event.preventDefault()
        pasteImages.current(files)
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
          // This also blocks navigation for locked (read-only) drafts.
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
  const quoteWidget = useEditorState({
    editor,
    selector: ({ editor: current }) => current && !current.isDestroyed
      // ProseMirror owns this element's place in the document; React only renders the button inside it.
      ? (replyQuoteFoldKey.getState(current.state) != null ? current.storage.mailReplyQuoteFold?.widget ?? null : null)
      : null,
  })

  useImperativeHandle(editorRef, () => ({
    focus: (position) => {
      if (!editor || editor.isDestroyed) return
      if (position) editor.commands.setTextSelection((position === 'start' ? Selection.atStart(editor.state.doc) : Selection.atEnd(editor.state.doc)).from)
      editor.view.focus()
    },
    getSelection: () => editor && !editor.isDestroyed ? { from: editor.state.selection.from, to: editor.state.selection.to } : null,
    setSelection: (selection) => { if (editor && !editor.isDestroyed) editor.commands.setTextSelection(selection) },
    insertInlineImages: (inserted, at) => {
      if (!editor || editor.isDestroyed || !editor.isEditable || inserted.length === 0) return
      const nodes = inserted.map((image) => ({ type: 'inlineImage', attrs: { cid: image.contentId, alt: image.fileName } }))
      // Saving in between may have changed the document; a position past its end goes to the end.
      if (at === undefined) editor.chain().focus().insertContent(nodes).run()
      else editor.chain().focus().insertContentAt(Math.max(0, Math.min(at, editor.state.doc.content.size)), nodes).run()
    },
    focusPendingVariable: () => {
      if (!editor || editor.isDestroyed || !editor.isEditable) return false
      editor.commands.setTextSelection(0)
      editor.view.focus()
      return editor.commands.selectNextTemplateVariable()
    },
    dropTargetAt: (point) => {
      if (!editor || editor.isDestroyed || !editor.isEditable) return null
      const surface = root.current?.querySelector('.mail-body-surface')
      const box = surface?.getBoundingClientRect()
      if (!box || point.x < box.left || point.x > box.right || point.y < box.top || point.y > box.bottom) return null
      const view = editor.view
      // Below the last line (or anywhere the view has no text) the images go at the end.
      const position = view.posAtCoords({ left: point.x, top: point.y })?.pos ?? Selection.atEnd(editor.state.doc).from
      try {
        const coords = view.coordsAtPos(position)
        return { position, caret: { left: coords.left, top: coords.top, height: Math.max(coords.bottom - coords.top, 16) } }
      } catch {
        return null
      }
    },
  }), [editor])

  useEffect(() => {
    // EditorContent is briefly detached by StrictMode/Suspense. Focus only the
    // final mounted view, and cancel retired instances' pending work. Unlike the
    // built-in autofocus this never steals focus from a popup opened meanwhile.
    const frame = requestAnimationFrame(() => {
      if (editor && !editor.isDestroyed && editor.isEditable && editor.view.dom.isConnected && !toolbarRef.current?.hasPopup()) editor.view.focus()
    })
    return () => cancelAnimationFrame(frame)
  }, [editor])

  useEffect(() => {
    if (!editor || editor.isDestroyed) return
    if (readOnly && editor.view.composing) {
      // Cleanly end any active composition before locking contenteditable so
      // view.composing never stays stuck if the browser drops compositionend.
      editor.view.dispatch(editor.state.tr.setStoredMarks(editor.state.storedMarks ?? []).setMeta('addToHistory', false))
    }
    editor.setEditable(!readOnly, false)
    editor.view.dom.setAttribute('aria-readonly', String(readOnly))
    if (readOnly && deferredExternalValue.current !== null) {
      setDeferredSyncTick((tick) => tick + 1)
    }
    if (!readOnly && deferredFilledClear.current) {
      setDeferredFilledTick((tick) => tick + 1)
    }
  }, [editor, readOnly])

  useEffect(() => {
    if (editor && !editor.isDestroyed) editor.view.dom.setAttribute('aria-label', t('composer:field.body'))
  }, [editor, i18n.resolvedLanguage])

  useEffect(() => {
    if (!editor || editor.isDestroyed) return
    let settleTimer: ReturnType<typeof setTimeout> | undefined
    let waitingForCompositionEndSettle = false
    const dom = editor.view.dom
    const scheduleFlush = (delayMs: number, fromCompositionEnd = false) => {
      if (deferredExternalValue.current === null && !deferredFilledClear.current) return
      if (!fromCompositionEnd && waitingForCompositionEndSettle) return
      clearTimeout(settleTimer)
      waitingForCompositionEndSettle = fromCompositionEnd
      settleTimer = setTimeout(() => {
        waitingForCompositionEndSettle = false
        if (editor.isDestroyed || editor.view.composing) return
        if (deferredExternalValue.current !== null) setDeferredSyncTick((tick) => tick + 1)
        if (deferredFilledClear.current) setDeferredFilledTick((tick) => tick + 1)
      }, delayMs)
    }
    // Wait past prosemirror-view's 20ms scheduleComposeEnd window on compositionend.
    const onCompositionEnd = () => { scheduleFlush(35, true) }
    // Also re-check after non-compositionend exits (mousedown, touchstart, contextmenu,
    // blur, missed compositionend followed by non-composing keydown/beforeinput,
    // storedMarks clearing composition, or Android composition timeout).
    const onPossibleExit = () => { scheduleFlush(0) }
    const onTransaction = () => {
      if (!editor.view.composing) scheduleFlush(0)
    }
    dom.addEventListener('compositionend', onCompositionEnd)
    dom.addEventListener('mousedown', onPossibleExit)
    dom.addEventListener('touchstart', onPossibleExit)
    dom.addEventListener('contextmenu', onPossibleExit)
    dom.addEventListener('blur', onPossibleExit)
    dom.addEventListener('keydown', onPossibleExit)
    dom.addEventListener('beforeinput', onPossibleExit)
    editor.on('transaction', onTransaction)
    return () => {
      clearTimeout(settleTimer)
      dom.removeEventListener('compositionend', onCompositionEnd)
      dom.removeEventListener('mousedown', onPossibleExit)
      dom.removeEventListener('touchstart', onPossibleExit)
      dom.removeEventListener('contextmenu', onPossibleExit)
      dom.removeEventListener('blur', onPossibleExit)
      dom.removeEventListener('keydown', onPossibleExit)
      dom.removeEventListener('beforeinput', onPossibleExit)
      editor.off('transaction', onTransaction)
    }
  }, [editor])

  useEffect(() => {
    if (!editor || editor.isDestroyed || editor.getHTML() === value) {
      deferredExternalValue.current = null
      return
    }
    const template = document.createElement('template')
    template.innerHTML = value
    const incoming = ProseMirrorDOMParser.fromSchema(editor.schema).parse(template.content, { preserveWhitespace: 'full' })
    // The core may canonicalize equivalent tags (b/strong, i/em). A successful
    // autosave must not move the cursor, break IME input, suppress onChange, or erase undo history.
    if (incoming.eq(editor.state.doc)) {
      deferredExternalValue.current = null
      return
    }
    if (editor.view.composing && editor.isEditable) {
      deferredExternalValue.current = value
      return
    }
    deferredExternalValue.current = null
    editor.commands.setContent(incoming.toJSON(), { emitUpdate: false })
    // Reinitializing the plugins clears history as well as stored marks. A
    // conflict reload must not let Undo resurrect discarded local changes.
    editor.view.updateState(EditorState.create({
      doc: incoming,
      plugins: editor.state.plugins,
      selection: Selection.atStart(incoming),
    }))
    // Let toolbar subscribers observe the reset, without producing an edit.
    editor.view.dispatch(editor.state.tr.setMeta('addToHistory', false))
  }, [editor, value, deferredSyncTick])

  // A value the core just filled in shows a short highlight (CSS), then the mark goes so it is not saved again.
  useEffect(() => {
    if (!editor || editor.isDestroyed || !hasFilledMarks(editor.state.doc)) {
      deferredFilledClear.current = false
      return
    }
    const clearMark = () => {
      if (editor.isDestroyed) return
      if (!editor.isEditable || editor.view.composing) {
        deferredFilledClear.current = true
        return
      }
      deferredFilledClear.current = false
      const type = editor.schema.marks.filledVariable
      editor.view.dispatch(editor.state.tr.removeMark(0, editor.state.doc.content.size, type).setMeta('addToHistory', false))
    }
    if (deferredFilledClear.current) {
      clearMark()
      return
    }
    const timer = setTimeout(clearMark, FILLED_HIGHLIGHT_MS)
    return () => clearTimeout(timer)
  }, [editor, value, deferredFilledTick])

  return (
    <div ref={root} className="mail-body-editor">
      <MailFormatToolbar
        editor={editor}
        preset="full"
        readOnly={readOnly}
        client={client ?? ai?.client}
        onInsertImage={onInsertImage}
        leadingSlot={ai ? <div ref={setAiSlot} className="mail-format-group mail-ai-slot" /> : undefined}
        toolbarRef={toolbarRef}
      />
      <EditorContent editor={editor} className="mail-body-surface" />
      <TableControlsBoundary>
        <TableInteractiveLayer
          editor={editor}
          containerRef={root}
          readOnly={readOnly}
          onOpenLink={() => toolbarRef.current?.openLink()}
        />
      </TableControlsBoundary>
      <VariablePopover
        active={readOnly ? null : activeVariable}
        mode="draft"
        onClose={() => { setActiveVariable(null); if (editor && !editor.isDestroyed) editor.view.focus() }}
        onFallback={() => undefined}
        onFill={(pos, text) => { editor?.commands.fillTemplateVariable(pos, text) }}
      />
      {ai && (
        <FailureBoundary area="assistant" resetKey={ai.draftId} onFailure={reportFailureTo(ai.client)}>
          <ComposeAi {...ai} editor={editor} readOnly={readOnly} toolbarSlot={aiSlot} />
        </FailureBoundary>
      )}
      {quoteWidget && createPortal(
        <IconButton label={t('composer:editor.showQuote')} size="icon-xs" className="mail-quote-fold-button"
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => { if (editor && !editor.isDestroyed) { expandReplyQuote(editor.view); editor.view.focus() } }}>
          <HugeiconsIcon icon={MoreHorizontalIcon} strokeWidth={2} className="size-3.5" aria-hidden="true" />
        </IconButton>,
        quoteWidget,
      )}
    </div>
  )
}
