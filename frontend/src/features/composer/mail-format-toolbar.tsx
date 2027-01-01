import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useEffect, useId, useImperativeHandle, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref } from 'react'
import { useEditorState } from '@tiptap/react'
import type { Editor } from '@tiptap/core'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowDown01Icon, CodeIcon, Image01Icon, LeftToRightListBulletIcon, LeftToRightListNumberIcon,
  Link01Icon, ListIndentDecreaseIcon, ListIndentIncreaseIcon, MinusSignIcon, MoreHorizontalIcon,
  PaintBoardIcon, QuoteDownIcon, RedoIcon, SourceCodeIcon, Table01Icon, TextAlignCenterIcon, TextAlignLeftIcon,
  TextAlignRightIcon, TextBoldIcon, TextClearIcon, TextColorIcon, TextIndentIcon, TextItalicIcon,
  TextStrikethroughIcon, TextUnderlineIcon, Tick02Icon, UndoIcon,
} from '@hugeicons/core-free-icons'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Spinner } from '@/components/ui/spinner'
import type { SystemFont } from '@/generated/accounts'
import { fontFamilyCss } from '@/lib/appearance'
import type { MailxClient } from '@/lib/mailx-client'
import { MOD_KEY } from '@/features/mail/shortcuts'
import { allowedMailLink } from './mail-body-editor-schema'
import {
  formatCustomMailFont, isValidCustomMailFontFamily, MAIL_COLORS, MAIL_FONT_SIZES, MAIL_FONTS, MAIL_HIGHLIGHTS,
  parseCustomMailFontFamily,
  type MailColor, type MailFont, type MailFontSize, type MailHighlight, type MailTextAlign,
} from './mail-body-format'
import { selectionHasListItem, selectionMarkState } from './mail-body-format-extensions'
import { TableGridPicker, TableToolbarMenu } from './mail-table-controls'

export type ToolbarPreset = 'full' | 'template' | 'signature'

export type MailFormatToolbarHandle = {
  openLink: () => void
  hasPopup: () => boolean
}

type MailFormatToolbarProps = {
  editor: Editor | null
  preset: ToolbarPreset
  /** Whether Tab / Shift+Tab indent plain blocks (defaults to `preset === 'full'`). */
  tabIndent?: boolean
  readOnly?: boolean
  /** Optional host client for loading installed system fonts in the font menu. */
  client?: MailxClient
  /** Disables only the image picker button (e.g. while a native file dialog is open). */
  imageDisabled?: boolean
  onInsertImage?: () => void
  /** Optional slot before the format controls (used for AI writing in the composer). */
  leadingSlot?: ReactNode
  /** Extra buttons in the insert group (e.g. template variables and attachments). */
  extraInsertTools?: ReactNode
  toolbarRef?: Ref<MailFormatToolbarHandle>
}

type SelectionRange = { from: number; to: number }
type LinkPopup = SelectionRange & { href: string }
type FormatPopup = SelectionRange & { kind: 'paragraph' | 'font' | 'size' | 'color' | 'highlight' }
type TablePopup = SelectionRange & { mode: 'insert' | 'edit' }

const alignActions = [
  { value: 'left', get label() { return t('composer:toolbar.alignLeft') }, icon: TextAlignLeftIcon },
  { value: 'center', get label() { return t('composer:toolbar.alignCenter') }, icon: TextAlignCenterIcon },
  { value: 'right', get label() { return t('composer:toolbar.alignRight') }, icon: TextAlignRightIcon },
] as const

type FormatAction = {
  label: string
  shortcut?: string
  icon: typeof TextBoldIcon
  mark?: string
  execute: (editor: Editor) => void
}

const markActions: FormatAction[] = [
  { get label() { return t('composer:toolbar.bold') }, shortcut: 'B', icon: TextBoldIcon, mark: 'bold', execute: (editor) => editor.commands.toggleBold() },
  { get label() { return t('composer:toolbar.italic') }, shortcut: 'I', icon: TextItalicIcon, mark: 'italic', execute: (editor) => editor.commands.toggleItalic() },
  { get label() { return t('composer:toolbar.underline') }, shortcut: 'U', icon: TextUnderlineIcon, mark: 'underline', execute: (editor) => editor.commands.toggleUnderline() },
  { get label() { return t('composer:toolbar.strike') }, shortcut: 'Shift+S', icon: TextStrikethroughIcon, mark: 'strike', execute: (editor) => editor.commands.toggleStrike() },
]

const listActions: FormatAction[] = [
  { get label() { return t('composer:toolbar.bulletList') }, shortcut: 'Shift+8', icon: LeftToRightListBulletIcon, mark: 'bulletList', execute: (editor) => editor.commands.toggleBulletList() },
  { get label() { return t('composer:toolbar.orderedList') }, shortcut: 'Shift+7', icon: LeftToRightListNumberIcon, mark: 'orderedList', execute: (editor) => editor.commands.toggleOrderedList() },
]

const quoteAction: FormatAction = {
  get label() { return t('composer:toolbar.quote') },
  shortcut: 'Shift+B',
  icon: QuoteDownIcon,
  mark: 'blockquote',
  execute: (editor) => editor.commands.toggleBlockquote(),
}

const codeActions: FormatAction[] = [
  { get label() { return t('composer:toolbar.inlineCode') }, shortcut: 'E', icon: CodeIcon, mark: 'code', execute: (editor) => editor.commands.toggleCode() },
  { get label() { return t('composer:toolbar.codeBlock') }, icon: SourceCodeIcon, mark: 'codeBlock', execute: (editor) => editor.commands.toggleCodeBlock() },
]

/** Length choices in the divider menu: a full-width rule or the short signature line. */
const dividerLengths = [
  { name: 'full', get label() { return t('composer:toolbar.dividerFull') }, width: null as string | null, height: null as string | null },
  { name: 'short', get label() { return t('composer:toolbar.dividerShort') }, width: '210px' as string | null, height: '1px' as string | null },
] as const

/** Colour swatches for dividers: the signature light blue plus the shared text-colour palette. */
const dividerColors = [
  { name: 'default', hex: null as string | null, get label() { return t('composer:toolbar.dividerDefaultColor') } },
  { name: 'lightBlue', hex: '#b5c4df', get label() { return t('composer:color.lightBlue') } },
  { name: 'gray', hex: '#6b7280', get label() { return t('composer:color.gray') } },
  { name: 'red', hex: '#dc2626', get label() { return t('composer:color.red') } },
  { name: 'orange', hex: '#ea580c', get label() { return t('composer:color.orange') } },
  { name: 'yellow', hex: '#ca8a04', get label() { return t('composer:color.yellow') } },
  { name: 'green', hex: '#16a34a', get label() { return t('composer:color.green') } },
  { name: 'blue', hex: '#2563eb', get label() { return t('composer:color.blue') } },
  { name: 'purple', hex: '#9333ea', get label() { return t('composer:color.purple') } },
  { name: 'pink', hex: '#db2777', get label() { return t('composer:color.pink') } },
] as const

const clearAction: FormatAction = {
  get label() { return t('composer:toolbar.clearFormatting') },
  icon: TextClearIcon,
  execute: (editor) => {
    const chain = editor.chain().unsetAllMarks().command(({ tr }) => {
      // unsetAllMarks only affects a range; an empty caret needs explicit clearing.
      if (tr.selection.empty) tr.setStoredMarks([])
      return true
    }).unsetMailTextAlign().unsetMailIndent().unsetMailFirstIndent()
    if (editor.isActive('table')) chain.setMailCellBackground(null)
    chain.run()
  },
}

function popupButtons(container: HTMLElement) {
  return Array.from(container.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')).filter((button) => {
    for (let element: HTMLElement | null = button; element && element !== container; element = element.parentElement) {
      if (getComputedStyle(element).display === 'none') return false
    }
    return true
  })
}

const systemFontsPromiseCache = new WeakMap<MailxClient, Promise<SystemFont[]>>()
const systemFontsValueCache = new WeakMap<MailxClient, SystemFont[]>()

function loadSystemFonts(client: MailxClient): Promise<SystemFont[]> {
  let pending = systemFontsPromiseCache.get(client)
  if (!pending) {
    pending = client.listSystemFonts()
      .then((fonts) => {
        const list = Array.isArray(fonts) ? fonts : []
        systemFontsValueCache.set(client, list)
        return list
      })
      .catch(() => {
        systemFontsValueCache.set(client, [])
        return []
      })
    systemFontsPromiseCache.set(client, pending)
  }
  return pending
}

function fontLabel(name: string, installedFonts: readonly SystemFont[]): string {
  const preset = MAIL_FONTS.find((font) => font.name === name)
  if (preset) return preset.label
  const customFamily = parseCustomMailFontFamily(name)
  if (customFamily) {
    return installedFonts.find((font) => font.family === customFamily)?.label ?? customFamily
  }
  return t('composer:toolbar.font')
}

/**
 * Shared rich-text toolbar for the composer, template dialog and visual signature editor.
 * Keeps every formatting control CSP-safe (`data-*` marks/attributes, zero inline styles)
 * and collapses secondary groups into an overflow menu on narrow containers.
 */
export function MailFormatToolbar({
  editor, preset, tabIndent, readOnly = false, client, imageDisabled = false,
  onInsertImage, leadingSlot, extraInsertTools, toolbarRef,
}: MailFormatToolbarProps) {
  useTranslation('composer')
  const supportsTabIndent = tabIndent ?? (preset === 'full')
  const showBlocks = preset !== 'signature'
  const showParagraph = preset !== 'signature'
  const showHighlight = preset !== 'signature'
  const showTable = preset !== 'signature'

  const [linkPopup, setLinkPopup] = useState<LinkPopup | null>(null)
  const [linkError, setLinkError] = useState(false)
  const [moreOpen, setMoreOpen] = useState(false)
  const [formatPopup, setFormatPopup] = useState<FormatPopup | null>(null)
  const [tablePopup, setTablePopup] = useState<TablePopup | null>(null)
  const [rulePopup, setRulePopup] = useState(false)
  const [ruleWidth, setRuleWidth] = useState<string | null>('210px')
  const [ruleHeight, setRuleHeight] = useState<string | null>('1px')
  const [ruleAlign, setRuleAlign] = useState<'center' | 'right' | null>(null)
  const [ruleColor, setRuleColor] = useState<string | null>('#b5c4df')
  const ruleLengthLabelId = useId()
  const ruleColorLabelId = useId()
  const [fontSearch, setFontSearch] = useState('')
  const [loadedFonts, setLoadedFonts] = useState<{ client: MailxClient; fonts: SystemFont[] } | null>(null)
  const toolbarEl = useRef<HTMLDivElement>(null)
  const leadingSlotEl = useRef<HTMLDivElement>(null)
  const linkInput = useRef<HTMLInputElement>(null)
  const fontSearchInput = useRef<HTMLInputElement>(null)
  const fontListEl = useRef<HTMLDivElement>(null)
  const popup = useRef<HTMLDivElement>(null)
  const linkComposing = useRef(false)
  const fontComposing = useRef(false)
  const linkInputId = useId()
  const linkErrorId = useId()

  const dismissPopups = () => {
    linkComposing.current = false
    fontComposing.current = false
    setFontSearch('')
    setLinkPopup(null)
    setMoreOpen(false)
    setFormatPopup(null)
    setTablePopup(null)
    setRulePopup(false)
  }

  const state = useEditorState({
    editor,
    selector: ({ editor: current }) => {
      if (!current || current.isDestroyed) return null
      const inList = selectionHasListItem(current.state)
      return {
        active: [...markActions, ...listActions, quoteAction, ...codeActions]
          .filter((action) => action.mark && current.isActive(action.mark))
          .map((action) => action.mark),
        link: current.isActive('link'),
        inTable: showTable && current.isActive('table'),
        canInsertTable: showTable && typeof current.can().insertMailTable === 'function' ? current.can().insertMailTable() : false,
        heading: ([1, 2, 3] as const).find((level) => current.isActive('heading', { level })) ?? 0,
        align: current.isActive({ textAlign: 'center' }) ? 'center' : current.isActive({ textAlign: 'right' }) ? 'right' : 'left',
        color: selectionMarkState(current, 'mailColor', 'color'),
        highlight: selectionMarkState(current, 'mailHighlight', 'highlight'),
        font: selectionMarkState(current, 'mailFont', 'font'),
        size: selectionMarkState(current, 'mailSize', 'size'),
        inList,
        firstIndent: current.isActive('paragraph', { firstIndent: '1' }),
        canIndent: inList ? current.can().sinkListItem('listItem') : current.can().indentMailBlock(),
        canOutdent: inList ? current.can().liftListItem('listItem') : current.can().outdentMailBlock(),
        canFirstIndent: current.can().toggleMailFirstIndent(),
        undo: current.can().undo(),
        redo: current.can().redo(),
      }
    },
  })

  const activeCustomFontFamily = parseCustomMailFontFamily(state?.font.value)
  const needsSystemFonts = Boolean(client) && (formatPopup?.kind === 'font' || activeCustomFontFamily !== null)
  const cachedFonts = client ? systemFontsValueCache.get(client) : undefined
  const installedFonts = cachedFonts ?? (client && loadedFonts?.client === client ? loadedFonts.fonts : [])
  const fontsLoading = client !== undefined && needsSystemFonts && cachedFonts === undefined && loadedFonts?.client !== client

  useEffect(() => {
    if (!client || !needsSystemFonts || systemFontsValueCache.has(client)) return
    let active = true
    void loadSystemFonts(client).then((fonts) => {
      if (!active) return
      setLoadedFonts({ client, fonts })
    })
    return () => { active = false }
  }, [client, needsSystemFonts])

  // Close stale popups whenever the document changes underneath (e.g. conflict reload).
  useEffect(() => {
    if (!editor || editor.isDestroyed) return
    const onTransaction = ({ transaction }: { transaction: { docChanged: boolean } }) => {
      if (transaction.docChanged) dismissPopups()
    }
    editor.on('transaction', onTransaction)
    return () => { editor.off('transaction', onTransaction) }
  }, [editor])

  const [wasReadOnly, setWasReadOnly] = useState(readOnly)
  if (readOnly !== wasReadOnly) {
    setWasReadOnly(readOnly)
    if (readOnly) {
      setLinkPopup(null)
      setMoreOpen(false)
      setFormatPopup(null)
      setTablePopup(null)
      setRulePopup(false)
    }
  }

  function openLink() {
    if (!editor || !editor.isEditable) return
    editor.commands.extendMarkRange('link')
    const { from, to } = editor.state.selection
    linkComposing.current = false
    setLinkError(false)
    setMoreOpen(false)
    setFormatPopup(null)
    setTablePopup(null)
    setRulePopup(false)
    setLinkPopup({ from, to, href: String(editor.getAttributes('link').href ?? '') })
  }

  function openTable() {
    if (!editor || !editor.isEditable) return
    const { from, to } = editor.state.selection
    const mode: TablePopup['mode'] = editor.isActive('table') ? 'edit' : 'insert'
    setLinkPopup(null)
    setMoreOpen(false)
    setFormatPopup(null)
    setRulePopup(false)
    setTablePopup(tablePopup !== null ? null : { from, to, mode })
  }

  function openRule() {
    if (!editor || !editor.isEditable) return
    setLinkPopup(null)
    setMoreOpen(false)
    setFormatPopup(null)
    setTablePopup(null)
    if (!rulePopup) {
      if (editor.isActive('horizontalRule')) {
        const attrs = editor.getAttributes('horizontalRule')
        setRuleWidth(attrs.width ?? null)
        setRuleHeight(attrs.height ?? null)
        setRuleAlign(attrs.align ?? null)
        setRuleColor(attrs.color ?? null)
      } else {
        // Opening without a selected rule always starts from the default short divider,
        // so a pasted rule's custom size or alignment never leaks into the next insert.
        setRuleWidth('210px')
        setRuleHeight('1px')
        setRuleAlign(null)
        setRuleColor('#b5c4df')
      }
    }
    setRulePopup(!rulePopup)
  }

  function applyRule() {
    if (!editor?.isEditable) return
    const attrs = { width: ruleWidth, height: ruleHeight, color: ruleColor, align: ruleAlign }
    if (editor.isActive('horizontalRule')) editor.chain().focus().updateAttributes('horizontalRule', attrs).run()
    else editor.chain().focus().insertMailDivider(attrs).run()
    closePopup()
  }

  /** Arrow keys move inside the focused radio group and follow the selection, so focus matches the choice. */
  function ruleDialogKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.target instanceof HTMLElement && event.target.tagName === 'INPUT') {
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        event.nativeEvent.stopPropagation()
        closePopup()
      }
      return
    }
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp' || event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      const current = document.activeElement
      const group = current instanceof HTMLElement ? current.closest<HTMLElement>('[role="radiogroup"]') : null
      if (group) {
        const buttons = popupButtons(group)
        const index = buttons.findIndex((button) => button === current)
        if (index >= 0) {
          const step = event.key === 'ArrowUp' || event.key === 'ArrowLeft' ? -1 : 1
          const next = buttons[(index + step + buttons.length) % buttons.length]
          event.preventDefault()
          event.stopPropagation()
          next.focus()
          next.click()
        }
        return
      }
    }
    menuKeyDown(event)
  }

  useImperativeHandle(toolbarRef, () => ({
    openLink,
    hasPopup: () => Boolean(popup.current),
  }))

  const hasPopup = !readOnly && (linkPopup !== null || formatPopup !== null || tablePopup !== null || rulePopup || moreOpen)
  useLayoutEffect(() => {
    if (!hasPopup) return
    const outside = (event: PointerEvent) => {
      if (
        event.target instanceof Node
        && !popup.current?.contains(event.target)
        && (!toolbarEl.current?.contains(event.target) || Boolean(leadingSlotEl.current?.contains(event.target)))
      ) {
        setLinkPopup(null)
        setMoreOpen(false)
        setFormatPopup(null)
        setTablePopup(null)
        setRulePopup(false)
      }
    }
    document.addEventListener('pointerdown', outside)
    return () => document.removeEventListener('pointerdown', outside)
  }, [hasPopup])

  useEffect(() => {
    if (linkPopup && !readOnly) linkInput.current?.focus()
    else if (!readOnly && formatPopup?.kind === 'font') fontSearchInput.current?.focus()
    else if (!readOnly && popup.current && (moreOpen || formatPopup || tablePopup || rulePopup)) {
      const buttons = popupButtons(popup.current)
      ;(buttons.find((button) => button.getAttribute('aria-checked') === 'true')
        ?? buttons.find((button) => button.getAttribute('role') === 'gridcell' && button.getAttribute('tabindex') === '0')
        ?? buttons[0])?.focus()
    }
  }, [linkPopup, moreOpen, formatPopup, tablePopup, rulePopup, readOnly])

  function closePopup() {
    dismissPopups()
    if (editor && !editor.isDestroyed) editor.view.focus()
  }

  function openFormat(kind: FormatPopup['kind']) {
    if (!editor?.isEditable) return
    const { from, to } = editor.state.selection
    fontComposing.current = false
    setFontSearch('')
    setLinkPopup(null)
    setMoreOpen(false)
    setTablePopup(null)
    setRulePopup(false)
    setFormatPopup(formatPopup?.kind === kind ? null : { kind, from, to })
  }

  function applyFormat(value: string) {
    if (!editor?.isEditable || !formatPopup) return
    // Re-selecting the same collapsed caret would clear pending marks.
    if (editor.state.selection.from !== formatPopup.from || editor.state.selection.to !== formatPopup.to) {
      editor.commands.setTextSelection({ from: formatPopup.from, to: formatPopup.to })
    }
    if (formatPopup.kind === 'paragraph') {
      const pendingMarks = editor.state.selection.empty ? editor.state.storedMarks : null
      if (value === '0') editor.commands.setParagraph()
      else editor.commands.setHeading({ level: Number(value) as 1 | 2 | 3 })
      if (pendingMarks) editor.view.dispatch(editor.state.tr.setStoredMarks(pendingMarks))
    } else if (formatPopup.kind === 'font') {
      if (value) editor.commands.setMailFont(value as MailFont)
      else editor.commands.unsetMailFont()
    } else if (formatPopup.kind === 'size') {
      if (value) editor.commands.setMailSize(value as MailFontSize)
      else editor.commands.unsetMailSize()
    } else if (formatPopup.kind === 'color') {
      if (value) editor.commands.setMailColor(value as MailColor)
      else editor.commands.unsetMailColor()
    } else if (value) {
      editor.commands.setMailHighlight(value as MailHighlight)
    } else {
      editor.commands.unsetMailHighlight()
    }
    closePopup()
  }

  function menuKeyDown(event: ReactKeyboardEvent<HTMLDivElement>, columns = 1) {
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); event.nativeEvent.stopPropagation(); closePopup(); return }
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey || event.nativeEvent.isComposing || event.keyCode === 229)) {
      event.preventDefault(); event.stopPropagation(); return
    }
    const buttons = popupButtons(event.currentTarget)
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement)
    let next: number
    if (event.key === 'ArrowRight') next = index + 1
    else if (event.key === 'ArrowDown') next = index + columns
    else if (event.key === 'ArrowLeft') next = index - 1
    else if (event.key === 'ArrowUp') next = index - columns
    else if (event.key === 'Home') next = 0
    else if (event.key === 'End') next = buttons.length - 1
    else return
    event.preventDefault()
    event.stopPropagation()
    buttons[(next + buttons.length) % buttons.length]?.focus()
  }

  function applyLink(remove = false) {
    if (!editor || !linkPopup || !editor.isEditable) return
    const href = linkInput.current?.value.trim() ?? ''
    if (!remove && !allowedMailLink(href)) {
      setLinkError(true)
      return
    }
    const chain = editor.chain().setTextSelection({ from: linkPopup.from, to: linkPopup.to })
    if (remove) chain.unsetLink().run()
    else if (linkPopup.from === linkPopup.to) {
      chain.insertContent({ type: 'text', text: href, marks: [{ type: 'link', attrs: { href } }] }).unsetLink().run()
    } else chain.setLink({ href }).run()
    closePopup()
  }

  const actionButton = (action: FormatAction, inMenu = false) => (
    <IconButton
      key={action.label}
      label={action.label}
      tip={action.shortcut ? `${action.label}（${MOD_KEY}+${action.shortcut}）` : action.label}
      size="icon-sm"
      disabled={readOnly || !editor}
      aria-pressed={action.mark ? state?.active.includes(action.mark) ?? false : undefined}
      className="mail-format-button"
      role={inMenu ? 'menuitem' : undefined}
      onMouseDown={(event) => event.preventDefault()}
      onClick={() => {
        dismissPopups()
        if (editor?.isEditable) { editor.view.focus(); action.execute(editor) }
      }}
    ><HugeiconsIcon icon={action.icon} strokeWidth={1.8} aria-hidden="true" /></IconButton>
  )

  const indentButtons = (inMenu = false) => (
    <>
      <IconButton
        label={t('composer:toolbar.firstIndent')}
        tip={t('composer:toolbar.firstIndentTip')}
        size="icon-sm"
        disabled={readOnly || !state?.canFirstIndent}
        aria-pressed={state?.firstIndent ?? false}
        role={inMenu ? 'menuitem' : undefined}
        className="mail-format-button"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          dismissPopups()
          if (editor?.isEditable) {
            editor.view.focus()
            editor.commands.toggleMailFirstIndent()
          }
        }}
      >
        <HugeiconsIcon icon={TextIndentIcon} strokeWidth={1.8} aria-hidden="true" />
      </IconButton>
      <IconButton
        label={t('composer:toolbar.indent')}
        tip={state?.inList
          ? t('composer:toolbar.indentListShortcut')
          : supportsTabIndent
            ? t('composer:toolbar.indentTabShortcut', { mod: MOD_KEY })
            : t('composer:toolbar.indentShortcut', { mod: MOD_KEY })}
        size="icon-sm"
        disabled={readOnly || !state?.canIndent}
        role={inMenu ? 'menuitem' : undefined}
        className="mail-format-button"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          dismissPopups()
          if (editor?.isEditable) {
            editor.view.focus()
            if (selectionHasListItem(editor.state)) editor.commands.sinkListItem('listItem')
            else editor.commands.indentMailBlock()
          }
        }}
      >
        <HugeiconsIcon icon={ListIndentIncreaseIcon} strokeWidth={1.8} aria-hidden="true" />
      </IconButton>
      <IconButton
        label={t('composer:toolbar.outdent')}
        tip={state?.inList
          ? t('composer:toolbar.outdentListShortcut')
          : supportsTabIndent
            ? t('composer:toolbar.outdentTabShortcut', { mod: MOD_KEY })
            : t('composer:toolbar.outdentShortcut', { mod: MOD_KEY })}
        size="icon-sm"
        disabled={readOnly || !state?.canOutdent}
        role={inMenu ? 'menuitem' : undefined}
        className="mail-format-button"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          dismissPopups()
          if (editor?.isEditable) {
            editor.view.focus()
            if (selectionHasListItem(editor.state)) editor.commands.liftListItem('listItem')
            else editor.commands.outdentMailBlock()
          }
        }}
      >
        <HugeiconsIcon icon={ListIndentDecreaseIcon} strokeWidth={1.8} aria-hidden="true" />
      </IconButton>
    </>
  )

  const historyButtons = (inMenu = false) => (
    <>
      <IconButton label={t('composer:action.undo')} tip={t('composer:toolbar.undoShortcut', { mod: MOD_KEY })} size="icon-sm" disabled={readOnly || !state?.undo} role={inMenu ? 'menuitem' : undefined}
        onMouseDown={(event) => event.preventDefault()} onClick={() => { if (editor?.isEditable) { editor.view.focus(); editor.commands.undo() }; setMoreOpen(false) }}>
        <HugeiconsIcon icon={UndoIcon} strokeWidth={1.8} aria-hidden="true" />
      </IconButton>
      <IconButton label={t('composer:toolbar.redo')} tip={t('composer:toolbar.redoShortcut', { mod: MOD_KEY })} size="icon-sm" disabled={readOnly || !state?.redo} role={inMenu ? 'menuitem' : undefined}
        onMouseDown={(event) => event.preventDefault()} onClick={() => { if (editor?.isEditable) { editor.view.focus(); editor.commands.redo() }; setMoreOpen(false) }}>
        <HugeiconsIcon icon={RedoIcon} strokeWidth={1.8} aria-hidden="true" />
      </IconButton>
    </>
  )

  const alignButtons = (inMenu = false) => alignActions.map((action) => (
    <IconButton key={action.value} label={action.label} size="icon-sm" disabled={readOnly || !editor}
      role={inMenu ? 'menuitem' : undefined} aria-pressed={state?.align === action.value} className="mail-format-button"
      onMouseDown={(event) => event.preventDefault()} onClick={() => {
        if (editor?.isEditable) editor.commands.setMailTextAlign(action.value as MailTextAlign)
        closePopup()
      }}><HugeiconsIcon icon={action.icon} strokeWidth={1.8} aria-hidden="true" /></IconButton>
  ))

  const currentFontText = state?.font.value ? fontLabel(state.font.value, installedFonts) : t('composer:toolbar.font')
  const currentFontDesc = state?.font.mixed
    ? t('composer:toolbar.fontMixed')
    : state?.font.value
      ? fontLabel(state.font.value, installedFonts)
      : t('composer:toolbar.fontDefault')

  const currentSizeText = state?.size.value ? `${state.size.value}px` : t('composer:toolbar.fontSize')
  const currentSizeDesc = state?.size.mixed
    ? t('composer:toolbar.fontSizeMixed')
    : state?.size.value
      ? `${state.size.value}px`
      : t('composer:toolbar.fontSizeDefault')

  const typographyButtons = (inMenu = false) => (
    <>
      <IconButton
        label={t('composer:toolbar.fontCurrent', { font: currentFontDesc })}
        tip={t('composer:toolbar.font')}
        size="icon-sm"
        disabled={readOnly || !editor}
        role={inMenu ? 'menuitem' : undefined}
        aria-haspopup="menu"
        aria-expanded={formatPopup?.kind === 'font'}
        className="mail-font-trigger"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => openFormat('font')}
      >
        <span
          data-font-preview={state?.font.value && !activeCustomFontFamily ? state.font.value : undefined}
          style={activeCustomFontFamily ? { fontFamily: fontFamilyCss(activeCustomFontFamily) } : undefined}
        >{currentFontText}</span>
        <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={1.8} aria-hidden="true" />
      </IconButton>
      <IconButton
        label={t('composer:toolbar.fontSizeCurrent', { size: currentSizeDesc })}
        tip={t('composer:toolbar.fontSize')}
        size="icon-sm"
        disabled={readOnly || !editor}
        role={inMenu ? 'menuitem' : undefined}
        aria-haspopup="menu"
        aria-expanded={formatPopup?.kind === 'size'}
        className="mail-size-trigger"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => openFormat('size')}
      >
        <span>{currentSizeText}</span>
        <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={1.8} aria-hidden="true" />
      </IconButton>
    </>
  )

  const colorButtons = (inMenu = false) => (
    <>
      <IconButton label={t('composer:toolbar.textColor')} size="icon-sm" disabled={readOnly || !editor} role={inMenu ? 'menuitem' : undefined}
        aria-haspopup="menu" aria-expanded={formatPopup?.kind === 'color'} className="mail-format-button"
        onMouseDown={(event) => event.preventDefault()} onClick={() => openFormat('color')}>
        <span className="mail-format-color-indicator" data-color={state?.color.value || undefined}><HugeiconsIcon icon={TextColorIcon} strokeWidth={1.8} aria-hidden="true" /></span>
      </IconButton>
      {showHighlight && (
        <IconButton label={t('composer:toolbar.highlight')} size="icon-sm" disabled={readOnly || !editor} role={inMenu ? 'menuitem' : undefined}
          aria-haspopup="menu" aria-expanded={formatPopup?.kind === 'highlight'} className="mail-format-button"
          onMouseDown={(event) => event.preventDefault()} onClick={() => openFormat('highlight')}>
          <span className="mail-format-color-indicator" data-highlight={state?.highlight.value || undefined}><HugeiconsIcon icon={PaintBoardIcon} strokeWidth={1.8} aria-hidden="true" /></span>
        </IconButton>
      )}
    </>
  )

  const formatChoices = formatPopup?.kind === 'paragraph'
    ? [{ name: '0', label: t('composer:field.body') }, ...[1, 2, 3].map((level) => ({ name: String(level), label: t('composer:toolbar.heading', { level }) }))]
    : formatPopup?.kind === 'size'
      ? [{ name: '', label: t('composer:toolbar.fontSizeDefault') }, ...MAIL_FONT_SIZES]
      : [{ name: '', label: formatPopup?.kind === 'color' ? t('composer:toolbar.auto') : t('composer:toolbar.none') }, ...(formatPopup?.kind === 'color' ? MAIL_COLORS : MAIL_HIGHLIGHTS)]

  const fontQuery = fontSearch.trim().toLowerCase()
  const typedFont = fontSearch.trim()
  const presetFontChoices = [
    { name: '', label: t('composer:toolbar.fontDefault'), customFamily: null as string | null },
    ...MAIL_FONTS.map((font) => ({ name: font.name, label: font.label, customFamily: null as string | null })),
  ]
  const presetFontLabels = new Set(MAIL_FONTS.map((font) => font.label.toLowerCase()))
  const validInstalledFonts = installedFonts.filter((font) => isValidCustomMailFontFamily(font.family))
  const dedupedInstalledFonts = validInstalledFonts.filter(
    (font) => font.family === activeCustomFontFamily || !presetFontLabels.has(font.label.toLowerCase()),
  )
  const activeUnlistedChoice = activeCustomFontFamily && !dedupedInstalledFonts.some((font) => font.family === activeCustomFontFamily)
    ? { name: `family:${activeCustomFontFamily}`, label: activeCustomFontFamily, customFamily: activeCustomFontFamily }
    : null
  const filteredPresetFonts = (activeUnlistedChoice ? [...presetFontChoices, activeUnlistedChoice] : presetFontChoices).filter((choice) =>
    fontQuery === ''
    || choice.label.toLowerCase().includes(fontQuery)
    || (!choice.customFamily && choice.name.toLowerCase().includes(fontQuery))
    || (choice.customFamily?.toLowerCase().includes(fontQuery) ?? false))
  const filteredInstalledFonts = dedupedInstalledFonts
    .filter((font) => fontQuery === '' || font.label.toLowerCase().includes(fontQuery) || font.family.toLowerCase().includes(fontQuery))
    .map((font) => ({ name: `family:${font.family}`, label: font.label, customFamily: font.family }))
  const customFontValue = typedFont ? formatCustomMailFont(typedFont) : null
  const exactKnownFont = fontQuery !== '' && (
    presetFontChoices.some((choice) => choice.name.toLowerCase() === fontQuery || choice.label.toLowerCase() === fontQuery)
    || validInstalledFonts.some((font) => font.family.toLowerCase() === fontQuery || font.label.toLowerCase() === fontQuery)
    || activeCustomFontFamily?.toLowerCase() === fontQuery
  )
  const customTypedChoice = customFontValue && !exactKnownFont
    ? { name: customFontValue, label: t('composer:toolbar.fontUse', { name: typedFont }), customFamily: typedFont }
    : null
  const showFontGroupLabels = dedupedInstalledFonts.length > 0 || fontsLoading

  function fontMenuKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    const composing = fontComposing.current || event.nativeEvent.isComposing || event.keyCode === 229
    if (event.key === 'Escape') {
      if (composing) return
      event.preventDefault()
      event.stopPropagation()
      event.nativeEvent.stopPropagation()
      closePopup()
      return
    }
    const listContainer = fontListEl.current
    if (!listContainer) return
    const buttons = popupButtons(listContainer)
    const inSearch = document.activeElement === fontSearchInput.current
    if (inSearch) {
      if (composing) return
      if (event.key === 'Enter') {
        event.preventDefault()
        event.stopPropagation()
        if (event.ctrlKey || event.metaKey) return
        const target = fontQuery !== ''
          ? buttons[0]
          : (buttons.find((button) => button.getAttribute('aria-checked') === 'true') ?? buttons[0])
        target?.click()
        return
      }
      if (event.key === 'ArrowDown' && buttons.length > 0) {
        event.preventDefault()
        event.stopPropagation()
        const checkedIndex = fontQuery === '' ? buttons.findIndex((button) => button.getAttribute('aria-checked') === 'true') : -1
        const nextIndex = checkedIndex >= 0 ? (checkedIndex + 1) % buttons.length : 0
        buttons[nextIndex]?.focus()
        return
      }
      if (event.key === 'ArrowUp' && buttons.length > 0) {
        event.preventDefault()
        event.stopPropagation()
        buttons[buttons.length - 1]?.focus()
      }
      return
    }
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey || composing)) {
      event.preventDefault()
      event.stopPropagation()
      return
    }
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement)
    if (event.key === 'ArrowUp' && index === 0) {
      event.preventDefault()
      event.stopPropagation()
      fontSearchInput.current?.focus()
      return
    }
    let next: number
    if (event.key === 'ArrowDown') next = index + 1
    else if (event.key === 'ArrowUp') next = index - 1
    else if (event.key === 'Home') next = 0
    else if (event.key === 'End') next = buttons.length - 1
    else return
    event.preventDefault()
    event.stopPropagation()
    buttons[(next + buttons.length) % buttons.length]?.focus()
  }

  const formatChecked = (choiceName: string): boolean => {
    if (!formatPopup) return false
    if (formatPopup.kind === 'paragraph') return String(state?.heading ?? 0) === choiceName
    if (formatPopup.kind === 'font') return !state?.font.mixed && (state?.font.value ?? '') === choiceName
    if (formatPopup.kind === 'size') return !state?.size.mixed && (state?.size.value ?? '') === choiceName
    if (formatPopup.kind === 'color') return !state?.color.mixed && (state?.color.value ?? '') === choiceName
    return !state?.highlight.mixed && (state?.highlight.value ?? '') === choiceName
  }

  const popupLabel = formatPopup?.kind === 'paragraph'
    ? t('composer:toolbar.paragraph')
    : formatPopup?.kind === 'font'
      ? t('composer:toolbar.font')
      : formatPopup?.kind === 'size'
        ? t('composer:toolbar.fontSize')
        : formatPopup?.kind === 'color'
          ? t('composer:toolbar.textColor')
          : t('composer:toolbar.highlightColor')

  const popupClass = formatPopup?.kind === 'paragraph'
    ? 'mail-paragraph-menu'
    : formatPopup?.kind === 'font'
      ? 'mail-font-menu'
      : formatPopup?.kind === 'size'
        ? 'mail-size-menu'
        : 'mail-palette-menu'

  const popupColumns = formatPopup?.kind === 'color' || formatPopup?.kind === 'highlight' ? 3 : 1

  return (
    <>
      <div ref={toolbarEl} role="toolbar" aria-label={t('composer:toolbar.format')} data-preset={preset} className="mail-format-toolbar">
        {leadingSlot && (
          <div ref={leadingSlotEl} className="contents" onPointerDownCapture={dismissPopups}>
            {leadingSlot}
          </div>
        )}
        {showParagraph && (
          <div className="mail-format-group">
            <IconButton
              label={t('composer:toolbar.paragraphCurrent', { style: state?.heading ? t('composer:toolbar.heading', { level: state.heading }) : t('composer:field.body') })}
              tip={t('composer:toolbar.paragraphShortcut', { mod: MOD_KEY })}
              size="icon-sm"
              disabled={readOnly || !editor}
              aria-haspopup="menu"
              aria-expanded={formatPopup?.kind === 'paragraph'}
              className="mail-paragraph-trigger"
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => openFormat('paragraph')}
            >
              <span>{state?.heading ? t('composer:toolbar.heading', { level: state.heading }) : t('composer:field.body')}</span>
              <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={1.8} aria-hidden="true" />
            </IconButton>
          </div>
        )}
        <div className="mail-format-group mail-format-typography">{typographyButtons()}</div>
        <div className="mail-format-group">{markActions.map((action) => actionButton(action))}</div>
        <div className="mail-format-group mail-format-colors">{colorButtons()}</div>
        <div className="mail-format-group">
          <IconButton label={t('composer:toolbar.link')} tip={t('composer:toolbar.linkShortcut', { mod: MOD_KEY })} size="icon-sm" disabled={readOnly || !editor} aria-pressed={state?.link ?? false}
            className="mail-format-button" onMouseDown={(event) => event.preventDefault()} onClick={openLink}>
            <HugeiconsIcon icon={Link01Icon} strokeWidth={1.8} aria-hidden="true" />
          </IconButton>
          {onInsertImage && (
            <IconButton label={t('composer:toolbar.insertImage')} size="icon-sm" disabled={readOnly || !editor || imageDisabled}
              className="mail-format-button" onMouseDown={(event) => event.preventDefault()} onClick={() => { dismissPopups(); onInsertImage() }}>
              <HugeiconsIcon icon={Image01Icon} strokeWidth={1.8} aria-hidden="true" />
            </IconButton>
          )}
          {showTable && (
            <IconButton
              label={state?.inTable ? t('composer:table.menu') : t('composer:table.insert')}
              size="icon-sm"
              disabled={readOnly || !editor || (!state?.inTable && !state?.canInsertTable)}
              aria-pressed={state?.inTable ?? false}
              aria-haspopup="menu"
              aria-expanded={tablePopup !== null}
              className="mail-format-button"
              onMouseDown={(event) => event.preventDefault()}
              onClick={openTable}
            >
              <HugeiconsIcon icon={Table01Icon} strokeWidth={1.8} aria-hidden="true" />
            </IconButton>
          )}
          <IconButton
            label={t('composer:toolbar.horizontalRule')}
            tip={t('composer:toolbar.horizontalRule')}
            size="icon-sm"
            disabled={readOnly || !editor}
            aria-haspopup="menu"
            aria-expanded={rulePopup}
            className="mail-format-button"
            onMouseDown={(event) => event.preventDefault()}
            onClick={openRule}
          >
            <HugeiconsIcon icon={MinusSignIcon} strokeWidth={1.8} aria-hidden="true" />
          </IconButton>
          {extraInsertTools && (
            <div className="mail-format-group" onPointerDownCapture={dismissPopups}>
              {extraInsertTools}
            </div>
          )}
        </div>
        <div className="mail-format-group mail-format-secondary">{alignButtons()}</div>
        {showBlocks && (
          <div className="mail-format-group mail-format-tertiary">
            {listActions.map((action) => actionButton(action))}
            {indentButtons()}
          </div>
        )}
        {showBlocks && <div className="mail-format-group mail-format-secondary">{actionButton(quoteAction)}{codeActions.map((action) => actionButton(action))}</div>}
        <div className="mail-format-group mail-format-tertiary">{actionButton(clearAction)}</div>
        <div className="mail-format-group mail-format-secondary">{historyButtons()}</div>
        <div className="mail-format-more">
          <IconButton label={t('composer:toolbar.more')} size="icon-sm" disabled={readOnly || !editor} aria-haspopup="menu" aria-expanded={moreOpen}
            onMouseDown={(event) => event.preventDefault()} onClick={() => { setLinkPopup(null); setFormatPopup(null); setTablePopup(null); setRulePopup(false); setMoreOpen(!moreOpen) }}>
            <HugeiconsIcon icon={MoreHorizontalIcon} strokeWidth={1.8} aria-hidden="true" />
          </IconButton>
        </div>
      </div>
      {!readOnly && linkPopup && (
        <div ref={popup} role="dialog" aria-label={t('composer:toolbar.editLink')} className="mail-editor-popup mail-link-popup"
          onKeyDownCapture={(event) => {
            if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); event.nativeEvent.stopPropagation(); closePopup() }
            if (event.key === 'Enter' && (event.ctrlKey || event.metaKey || event.nativeEvent.isComposing || event.keyCode === 229 || linkComposing.current)) {
              event.preventDefault()
              event.stopPropagation()
            }
          }}>
          <form onSubmit={(event) => { event.preventDefault(); if (!linkComposing.current) applyLink() }}>
            <label className="text-xs font-medium" htmlFor={linkInputId}>{t('composer:toolbar.linkAddress')}</label>
            <Input key={`${linkPopup.from}:${linkPopup.to}:${linkPopup.href}`} ref={linkInput} id={linkInputId} defaultValue={linkPopup.href} placeholder="https://example.com" aria-invalid={linkError} aria-describedby={linkError ? linkErrorId : undefined}
              onChange={() => setLinkError(false)} onCompositionStart={() => { linkComposing.current = true }} onCompositionEnd={() => { linkComposing.current = false }} autoComplete="off" />
            {linkError && <p id={linkErrorId} role="alert" className="text-xs text-destructive">{t('composer:toolbar.invalidLink')}</p>}
            <div className="flex justify-end gap-2">
              {linkPopup.href && <Button type="button" variant="ghost" size="sm" onClick={() => applyLink(true)}>{t('composer:toolbar.removeLink')}</Button>}
              <Button type="button" variant="ghost" size="sm" onClick={closePopup}>{t('composer:action.cancel')}</Button>
              <Button type="submit" size="sm">{t('composer:action.apply')}</Button>
            </div>
          </form>
        </div>
      )}
      {!readOnly && moreOpen && (
        <div ref={popup} role="menu" aria-label={t('composer:toolbar.moreBody')} data-preset={preset} className="mail-editor-popup mail-format-menu"
          onKeyDownCapture={(event) => menuKeyDown(event)}>
          <div className="mail-format-group mail-menu-typography">{typographyButtons(true)}</div>
          <div className="mail-format-group mail-menu-colors">{colorButtons(true)}</div>
          <div className="mail-format-group">{alignButtons(true)}</div>
          {showBlocks && <div className="mail-format-group">{actionButton(quoteAction, true)}{codeActions.map((action) => actionButton(action, true))}</div>}
          <div className="mail-format-group">{historyButtons(true)}</div>
          <div className="mail-format-group mail-menu-tertiary">
            {showBlocks && listActions.map((action) => actionButton(action, true))}
            {showBlocks && indentButtons(true)}
            {actionButton(clearAction, true)}
          </div>
        </div>
      )}
      {!readOnly && tablePopup && editor && (
        <div
          ref={popup}
          role={tablePopup.mode === 'insert' ? 'dialog' : 'menu'}
          aria-label={tablePopup.mode === 'insert' ? t('composer:table.insert') : t('composer:table.menu')}
          className="mail-editor-popup mail-table-popup"
          onKeyDownCapture={tablePopup.mode === 'edit' ? (event) => menuKeyDown(event) : undefined}
        >
          {tablePopup.mode === 'insert' ? (
            <TableGridPicker
              onClose={closePopup}
              onPick={(rows, cols) => {
                if (editor.isEditable) {
                  editor.chain().focus().insertMailTable({ rows, cols, withHeaderRow: true }).run()
                }
                dismissPopups()
              }}
            />
          ) : (
            <TableToolbarMenu editor={editor} onClose={closePopup} />
          )}
        </div>
      )}
      {!readOnly && rulePopup && (
        <div ref={popup} role="dialog" aria-label={t('composer:toolbar.horizontalRule')}
          className="mail-editor-popup mail-choice-popup mail-rule-menu"
          onKeyDownCapture={ruleDialogKeyDown}>
          <div className="mail-rule-group-label" id={ruleLengthLabelId}>{t('composer:toolbar.dividerLength')}</div>
          <div role="radiogroup" aria-labelledby={ruleLengthLabelId}>
            {dividerLengths.map((length) => {
              const checked = length.width === null ? ruleWidth === null : ruleWidth === length.width
              return (
                <IconButton key={length.name} label={length.label} tip={length.label} role="radio" aria-checked={checked}
                  className="mail-choice-button" size="sm" onMouseDown={(event) => event.preventDefault()}
                  onClick={(event) => {
                    event.currentTarget.focus()
                    setRuleWidth(length.width)
                    setRuleHeight(length.height)
                    setRuleAlign(null)
                  }}>
                  <span>{length.label}</span>
                  {checked && <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.8} aria-hidden="true" />}
                </IconButton>
              )
            })}
          </div>
          <div className="mail-rule-group-label" id={ruleColorLabelId}>{t('composer:toolbar.dividerColor')}</div>
          <div className="mail-palette-menu mail-rule-colors" role="radiogroup" aria-labelledby={ruleColorLabelId}>
            {dividerColors.map((choice) => {
              const checked = ruleColor === choice.hex
              return (
                <IconButton key={choice.name} label={choice.label} tip={choice.label} role="radio" aria-checked={checked}
                  className="mail-choice-button mail-rule-swatch" size="sm"
                  onMouseDown={(event) => event.preventDefault()} onClick={(event) => { event.currentTarget.focus(); setRuleColor(choice.hex) }}>
                  <span aria-hidden="true" className="mail-color-swatch" style={{ background: choice.hex ?? 'var(--border)' }} />
                  <span className="min-w-0 truncate">{choice.label}</span>
                </IconButton>
              )
            })}
          </div>
          <label className="mail-rule-custom">
            <span>{t('composer:toolbar.dividerCustomColor')}</span>
            <input type="color" aria-label={t('composer:toolbar.dividerCustomColor')}
              value={ruleColor ?? '#b5c4df'}
              onChange={(event) => setRuleColor(event.target.value)} />
          </label>
          <div className="mail-rule-actions">
            <Button type="button" variant="ghost" size="sm" onClick={closePopup}>{t('composer:action.cancel')}</Button>
            <Button type="button" size="sm" onClick={applyRule}>{t('composer:action.apply')}</Button>
          </div>
        </div>
      )}
      {!readOnly && formatPopup && formatPopup.kind === 'font' && (
        <div ref={popup} role="menu" aria-label={popupLabel}
          className="mail-editor-popup mail-choice-popup mail-font-menu"
          onKeyDownCapture={fontMenuKeyDown}>
          <Input
            ref={fontSearchInput}
            value={fontSearch}
            onChange={(event) => setFontSearch(event.target.value)}
            onCompositionStart={() => { fontComposing.current = true }}
            onCompositionEnd={() => { fontComposing.current = false }}
            placeholder={t('composer:toolbar.fontSearch')}
            aria-label={t('composer:toolbar.fontSearch')}
            autoComplete="off"
            className="mail-font-search"
          />
          <div ref={fontListEl} className="mail-font-list">
            {showFontGroupLabels && filteredPresetFonts.length > 0 && (
              <div className="mail-font-group-label">{t('composer:toolbar.fontPresets')}</div>
            )}
            {filteredPresetFonts.map((choice) => {
              const checked = formatChecked(choice.name)
              return (
                <IconButton key={choice.name} label={choice.label} tip={choice.label}
                  role="menuitemradio" aria-checked={checked} className="mail-choice-button" size="sm"
                  onMouseDown={(event) => event.preventDefault()} onClick={() => applyFormat(choice.name)}>
                  <span
                    className="min-w-0 truncate"
                    data-font-preview={choice.name && !choice.customFamily ? choice.name : undefined}
                    style={choice.customFamily ? { fontFamily: fontFamilyCss(choice.customFamily) } : undefined}
                  >{choice.label}</span>
                  {checked && <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.8} aria-hidden="true" />}
                </IconButton>
              )
            })}
            {showFontGroupLabels && (filteredInstalledFonts.length > 0 || fontsLoading) && (
              <div className="mail-font-group-label">{t('composer:toolbar.fontInstalled')}</div>
            )}
            {filteredInstalledFonts.map((choice) => {
              const checked = formatChecked(choice.name)
              return (
                <IconButton key={choice.name} label={choice.label} tip={choice.label}
                  role="menuitemradio" aria-checked={checked} className="mail-choice-button" size="sm"
                  onMouseDown={(event) => event.preventDefault()} onClick={() => applyFormat(choice.name)}>
                  <span className="min-w-0 truncate" style={{ fontFamily: fontFamilyCss(choice.customFamily) }}>{choice.label}</span>
                  {checked && <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.8} aria-hidden="true" />}
                </IconButton>
              )
            })}
            {fontsLoading && (
              <div role="status" className="mail-font-status">
                <Spinner aria-hidden className="size-3.5" />
                <span>{t('composer:toolbar.fontLoading')}</span>
              </div>
            )}
            {customTypedChoice && (
              <IconButton key={customTypedChoice.name} label={customTypedChoice.label} tip={customTypedChoice.label}
                role="menuitemradio" aria-checked={formatChecked(customTypedChoice.name)} className="mail-choice-button" size="sm"
                onMouseDown={(event) => event.preventDefault()} onClick={() => applyFormat(customTypedChoice.name)}>
                <span className="min-w-0 truncate">{customTypedChoice.label}</span>
                {formatChecked(customTypedChoice.name) && <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.8} aria-hidden="true" />}
              </IconButton>
            )}
            {!fontsLoading && filteredPresetFonts.length === 0 && filteredInstalledFonts.length === 0 && !customTypedChoice && (
              <div role="status" className="mail-font-status">{t('composer:toolbar.fontEmpty')}</div>
            )}
          </div>
        </div>
      )}
      {!readOnly && formatPopup && formatPopup.kind !== 'font' && (
        <div ref={popup} role="menu" aria-label={popupLabel}
          className={`mail-editor-popup mail-choice-popup ${popupClass}`}
          onKeyDownCapture={(event) => menuKeyDown(event, popupColumns)}>
          {formatChoices.map((choice) => {
            const checked = formatChecked(choice.name)
            return (
              <IconButton key={choice.name} label={choice.label}
                tip={formatPopup.kind === 'paragraph' && choice.name !== '0' ? `${choice.label}（${MOD_KEY}+Alt+${choice.name}）` : choice.label}
                role="menuitemradio" aria-checked={checked} className="mail-choice-button" size="sm"
                onMouseDown={(event) => event.preventDefault()} onClick={() => applyFormat(choice.name)}>
                {(formatPopup.kind === 'color' || formatPopup.kind === 'highlight') && (
                  <span aria-hidden="true" className="mail-color-swatch"
                    data-swatch-color={formatPopup.kind === 'color' ? choice.name : undefined}
                    data-swatch-highlight={formatPopup.kind === 'highlight' ? choice.name : undefined} />
                )}
                <span>{choice.label}</span>
                {checked && <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.8} aria-hidden="true" />}
              </IconButton>
            )
          })}
        </div>
      )}
    </>
  )
}
