import { Component, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type RefObject } from 'react'
import { useTranslation } from 'react-i18next'
import type { Editor } from '@tiptap/core'
import { useEditorState } from '@tiptap/react'
import { Selection } from '@tiptap/pm/state'
import { CellSelection, findTable, isInTable } from '@tiptap/pm/tables'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ColumnDeleteIcon,
  ColumnInsertIcon,
  Delete02Icon,
  Link01Icon,
  MoreHorizontalIcon,
  PaintBoardIcon,
  RowDeleteIcon,
  RowInsertIcon,
  Table01Icon,
  TableCellsMergeIcon,
  TableCellsSplitIcon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { IconButton } from '@/components/icon-button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
} from '@/components/ui/dropdown-menu'
import { MAIL_CELL_BACKGROUNDS, type MailCellBg } from './mail-body-format'
import { activeCellBackground } from './mail-table'

const GRID_MAX_ROWS = 8
const GRID_MAX_COLS = 8

function pointRect(x: number, y: number): DOMRect {
  return {
    x,
    y,
    width: 0,
    height: 0,
    top: y,
    right: x,
    bottom: y,
    left: x,
    toJSON() {
      return { x, y, width: 0, height: 0, top: y, right: x, bottom: y, left: x }
    },
  }
}

function isEditableTableCell(cell: Element | null | undefined, editorDom: Element): cell is HTMLTableCellElement {
  return (
    cell instanceof HTMLTableCellElement
    && editorDom.contains(cell)
    && Boolean(cell.closest('.mail-table-wrapper'))
    && !cell.closest('[data-mailx-signature]')
  )
}

function cellDomAtSelection(editor: Editor): HTMLTableCellElement | null {
  try {
    const { selection } = editor.state
    if (!isInTable(editor.state)) return null
    const domAt = editor.view.domAtPos(selection.$from.pos)
    const node = domAt.node
    const el = node instanceof Element ? node : node.parentElement
    const cell = el?.closest('td, th')
    return isEditableTableCell(cell, editor.view.dom) ? cell : null
  } catch {
    return null
  }
}

function focusLastRowOrColumnCell(editor: Editor, edge: 'lastRow' | 'lastCol'): boolean {
  const found = findTable(editor.state.selection.$from)
  if (!found) return false
  const table = found.node
  if (table.childCount === 0) return false
  if (edge === 'lastRow') {
    const lastRowIndex = table.childCount - 1
    let offset = found.pos + 1
    for (let r = 0; r < lastRowIndex; r += 1) offset += table.child(r).nodeSize
    const target = Selection.near(editor.state.doc.resolve(offset + 2), 1)
    editor.view.dispatch(editor.state.tr.setSelection(target))
    return true
  }
  const firstRow = table.child(0)
  if (firstRow.childCount === 0) return false
  let offset = found.pos + 2
  for (let c = 0; c < firstRow.childCount - 1; c += 1) offset += firstRow.child(c).nodeSize
  const target = Selection.near(editor.state.doc.resolve(offset + 1), 1)
  editor.view.dispatch(editor.state.tr.setSelection(target))
  return true
}

/** Interactive 8×8 grid picker used by the toolbar to insert a table. */
export function TableGridPicker({
  onPick,
  onClose,
}: {
  onPick: (rows: number, cols: number) => void
  onClose: () => void
}) {
  useTranslation('composer')
  const [size, setSize] = useState({ rows: 3, cols: 3 })
  const gridRef = useRef<HTMLDivElement>(null)

  const moveSelection = (rows: number, cols: number) => {
    setSize({ rows, cols })
    const target = gridRef.current?.querySelector<HTMLButtonElement>(`button[data-grid-cell="${rows}x${cols}"]`)
    target?.focus()
  }

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      event.nativeEvent.stopPropagation()
      onClose()
      return
    }
    if (event.key === 'ArrowRight') {
      event.preventDefault()
      moveSelection(size.rows, Math.min(GRID_MAX_COLS, size.cols + 1))
    } else if (event.key === 'ArrowLeft') {
      event.preventDefault()
      moveSelection(size.rows, Math.max(1, size.cols - 1))
    } else if (event.key === 'ArrowDown') {
      event.preventDefault()
      moveSelection(Math.min(GRID_MAX_ROWS, size.rows + 1), size.cols)
    } else if (event.key === 'ArrowUp') {
      event.preventDefault()
      moveSelection(Math.max(1, size.rows - 1), size.cols)
    } else if (event.key === 'Enter' || event.key === ' ') {
      if (event.ctrlKey || event.metaKey || event.nativeEvent.isComposing || event.keyCode === 229) {
        event.preventDefault()
        return
      }
      event.preventDefault()
      onPick(size.rows, size.cols)
    }
  }

  return (
    <div className="mail-table-grid-picker" onKeyDownCapture={handleKeyDown}>
      <div
        ref={gridRef}
        className="mail-table-grid"
        role="grid"
        aria-label={t('composer:table.insert')}
      >
        {Array.from({ length: GRID_MAX_ROWS }, (_, rIdx) => {
          const r = rIdx + 1
          return (
            <div key={r} role="row" className="contents">
              {Array.from({ length: GRID_MAX_COLS }, (_, cIdx) => {
                const c = cIdx + 1
                const active = r <= size.rows && c <= size.cols
                const focused = r === size.rows && c === size.cols
                return (
                  <button
                    key={c}
                    type="button"
                    role="gridcell"
                    data-grid-cell={`${r}x${c}`}
                    tabIndex={focused ? 0 : -1}
                    aria-selected={active}
                    aria-label={t('composer:table.insertDimensions', { rows: r, cols: c })}
                    data-active={active ? 'true' : undefined}
                    className="mail-table-grid-cell"
                    onMouseDown={(event) => event.preventDefault()}
                    onMouseEnter={() => setSize({ rows: r, cols: c })}
                    onFocus={() => setSize({ rows: r, cols: c })}
                    onClick={() => onPick(r, c)}
                  />
                )
              })}
            </div>
          )
        })}
      </div>
      <div className="mail-table-grid-caption" aria-live="polite">
        {t('composer:table.insertDimensions', { rows: size.rows, cols: size.cols })}
      </div>
    </div>
  )
}

/** Toolbar dropdown menu shown when the cursor is already inside a table. */
export function TableToolbarMenu({
  editor,
  onClose,
}: {
  editor: Editor
  onClose: () => void
}) {
  useTranslation('composer')
  const info = useEditorState({
    editor,
    selector: ({ editor: current }) => {
      if (!current || current.isDestroyed) return null
      return {
        canMerge: current.can().mergeMailCells(),
        canSplit: current.can().splitMailCell(),
        bg: activeCellBackground(current.state),
      }
    },
  })

  const run = (fn: () => void) => {
    if (editor.isEditable) {
      editor.view.focus()
      fn()
    }
    onClose()
  }

  return (
    <div className="mail-table-toolbar-menu">
      <IconButton
        label={t('composer:table.addRowBefore')}
        role="menuitem"
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.addMailRowBefore() })}
      >
        <HugeiconsIcon icon={RowInsertIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.addRowBefore')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.addRowAfter')}
        role="menuitem"
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.addMailRowAfter() })}
      >
        <HugeiconsIcon icon={RowInsertIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.addRowAfter')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.addColBefore')}
        role="menuitem"
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.addMailColumnBefore() })}
      >
        <HugeiconsIcon icon={ColumnInsertIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.addColBefore')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.addColAfter')}
        role="menuitem"
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.addMailColumnAfter() })}
      >
        <HugeiconsIcon icon={ColumnInsertIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.addColAfter')}</span>
      </IconButton>

      <div className="mail-table-menu-divider" role="separator" />

      <IconButton
        label={t('composer:table.mergeCells')}
        role="menuitem"
        disabled={!info?.canMerge}
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.mergeMailCells() })}
      >
        <HugeiconsIcon icon={TableCellsMergeIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.mergeCells')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.splitCell')}
        role="menuitem"
        disabled={!info?.canSplit}
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.splitMailCell() })}
      >
        <HugeiconsIcon icon={TableCellsSplitIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.splitCell')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.toggleHeaderRow')}
        role="menuitem"
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.toggleMailHeaderRow() })}
      >
        <HugeiconsIcon icon={Table01Icon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.toggleHeaderRow')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.toggleHeaderCol')}
        role="menuitem"
        className="mail-choice-button"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.toggleMailHeaderColumn() })}
      >
        <HugeiconsIcon icon={Table01Icon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.toggleHeaderCol')}</span>
      </IconButton>

      <div className="mail-table-menu-divider" role="separator" />

      <div className="mail-table-bg-section">
        <span className="mail-table-bg-label">{t('composer:table.cellBackground')}</span>
        <div className="mail-table-bg-swatches" role="group" aria-label={t('composer:table.cellBackground')}>
          <IconButton
            label={t('composer:toolbar.none')}
            role="menuitemradio"
            aria-checked={!info?.bg.mixed && info?.bg.value === ''}
            size="icon-xs"
            className="mail-table-bg-swatch-btn"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => run(() => { editor.commands.setMailCellBackground(null) })}
          >
            <span aria-hidden="true" className="mail-color-swatch" data-swatch-cell-bg="" />
          </IconButton>
          {MAIL_CELL_BACKGROUNDS.map((color) => {
            const checked = !info?.bg.mixed && info?.bg.value === color.name
            return (
              <IconButton
                key={color.name}
                label={color.label}
                role="menuitemradio"
                aria-checked={checked}
                size="icon-xs"
                className="mail-table-bg-swatch-btn"
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => run(() => { editor.commands.setMailCellBackground(color.name as MailCellBg) })}
              >
                <span aria-hidden="true" className="mail-color-swatch" data-swatch-cell-bg={color.name} />
              </IconButton>
            )
          })}
        </div>
      </div>

      <div className="mail-table-menu-divider" role="separator" />

      <IconButton
        label={t('composer:table.deleteRow')}
        role="menuitem"
        className="mail-choice-button mail-choice-destructive"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.deleteMailRow() })}
      >
        <HugeiconsIcon icon={RowDeleteIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.deleteRow')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.deleteCol')}
        role="menuitem"
        className="mail-choice-button mail-choice-destructive"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.deleteMailColumn() })}
      >
        <HugeiconsIcon icon={ColumnDeleteIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.deleteCol')}</span>
      </IconButton>
      <IconButton
        label={t('composer:table.deleteTable')}
        role="menuitem"
        className="mail-choice-button mail-choice-destructive"
        size="sm"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run(() => { editor.commands.deleteMailTable() })}
      >
        <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.deleteTable')}</span>
      </IconButton>
    </div>
  )
}

type HandleGeometry = {
  colLeft: number
  colTop: number
  rowLeft: number
  rowTop: number
  addColLeft: number
  addColTop: number
  addRowLeft: number
  addRowTop: number
}

type ContextMenuState = {
  kind: 'context' | 'row' | 'col'
  x: number
  y: number
}

/** Local error boundary so an overlay failure never interrupts composing or template editing. */
export class TableControlsBoundary extends Component<{ children?: ReactNode }, { failed: boolean }> {
  state = { failed: false }

  static getDerivedStateFromError() {
    return { failed: true }
  }

  componentDidCatch(error: Error) {
    console.error('[MailX] table controls failed; continuing without table overlay', error)
  }

  render() {
    return this.state.failed ? null : this.props.children
  }
}

/**
 * Provides both the custom table right-click context menu and lightweight outer-edge
 * row/column handles for MailBodyEditor and template RichFragmentEditor.
 * Outside tables, native context menus stay intact so OS spellcheck and native HTML paste work.
 */
export function TableInteractiveLayer({
  editor,
  containerRef,
  readOnly = false,
  onOpenLink,
}: {
  editor: Editor | null
  containerRef: RefObject<HTMLDivElement | null>
  readOnly?: boolean
  onOpenLink?: () => void
}) {
  useTranslation('composer')
  const [menu, setMenu] = useState<ContextMenuState | null>(null)
  const [composing, setComposing] = useState(false)
  const [handles, setHandles] = useState<HandleGeometry | null>(null)

  const tableState = useEditorState({
    editor,
    selector: ({ editor: current }) => {
      if (!current || current.isDestroyed || !isInTable(current.state)) return null
      return {
        canMerge: current.can().mergeMailCells(),
        canSplit: current.can().splitMailCell(),
        inLink: current.isActive('link'),
        bg: activeCellBackground(current.state),
      }
    },
  })

  const measureHandles = useCallback(() => {
    if (!editor || editor.isDestroyed || readOnly || composing) {
      setHandles(null)
      return
    }
    const container = containerRef.current
    const cell = cellDomAtSelection(editor)
    const table = cell?.closest('table')
    if (!container || !cell || !table) {
      setHandles(null)
      return
    }
    const containerRect = container.getBoundingClientRect()
    const cellRect = cell.getBoundingClientRect()
    const tableRect = table.getBoundingClientRect()
    if (containerRect.width === 0 || cellRect.width === 0 || tableRect.width === 0) {
      setHandles(null)
      return
    }
    const surface = container.querySelector('.mail-body-surface') ?? container.querySelector('.mail-body-content')
    const clipRect = surface?.getBoundingClientRect() ?? containerRect
    if (cellRect.bottom < clipRect.top || cellRect.top > clipRect.bottom) {
      setHandles(null)
      return
    }

    const clampedColLeft = Math.max(
      clipRect.left - containerRect.left + 14,
      Math.min(cellRect.left + cellRect.width / 2 - containerRect.left, clipRect.right - containerRect.left - 14),
    )
    const colTop = Math.max(clipRect.top - containerRect.top + 9, tableRect.top - containerRect.top - 10)
    const rowLeft = Math.max(9, tableRect.left - containerRect.left - 14)
    const rowTop = Math.max(
      clipRect.top - containerRect.top + 10,
      Math.min(cellRect.top + cellRect.height / 2 - containerRect.top, clipRect.bottom - containerRect.top - 10),
    )
    const addColLeft = Math.min(containerRect.width - 14, tableRect.right - containerRect.left + 10)
    const addColTop = Math.max(clipRect.top - containerRect.top + 10, tableRect.top - containerRect.top + 12)
    const addRowLeft = Math.max(12, tableRect.left - containerRect.left + 12)
    const addRowTop = Math.min(containerRect.height - 14, tableRect.bottom - containerRect.top + 10)

    const next: HandleGeometry = {
      colLeft: Math.round(clampedColLeft),
      colTop: Math.round(colTop),
      rowLeft: Math.round(rowLeft),
      rowTop: Math.round(rowTop),
      addColLeft: Math.round(addColLeft),
      addColTop: Math.round(addColTop),
      addRowLeft: Math.round(addRowLeft),
      addRowTop: Math.round(addRowTop),
    }
    setHandles((prev) => (
      prev
      && prev.colLeft === next.colLeft
      && prev.colTop === next.colTop
      && prev.rowLeft === next.rowLeft
      && prev.rowTop === next.rowTop
      && prev.addColLeft === next.addColLeft
      && prev.addColTop === next.addColTop
      && prev.addRowLeft === next.addRowLeft
      && prev.addRowTop === next.addRowTop
        ? prev
        : next
    ))
  }, [editor, containerRef, readOnly, composing])

  // Track IME composition and right-click context menus inside tables.
  useEffect(() => {
    if (!editor || editor.isDestroyed) return
    const dom = editor.view.dom
    const onCompStart = () => { setComposing(true); setMenu(null) }
    const onCompEnd = () => { setComposing(false) }
    const onContextMenu = (event: MouseEvent) => {
      if (readOnly || !editor.isEditable) return
      const target = event.target instanceof Element ? event.target : null
      const cell = target?.closest('td, th')
      if (!isEditableTableCell(cell, dom)) return
      event.preventDefault()
      event.stopPropagation()

      // Keep multi-cell CellSelection intact if the right-clicked cell is already part of it.
      const { selection } = editor.state
      let insideSelectedCells = false
      if (selection instanceof CellSelection) {
        selection.forEachCell((_node, pos) => {
          if (editor.view.nodeDOM(pos) === cell) insideSelectedCells = true
        })
      }
      if (!insideSelectedCells) {
        try {
          const pos = editor.view.posAtDOM(cell, 0)
          const next = Selection.near(editor.state.doc.resolve(pos), 1)
          editor.view.dispatch(editor.state.tr.setSelection(next))
        } catch {
          // Leave existing selection if DOM mapping fails.
        }
      }

      const rect = cell.getBoundingClientRect()
      const validPoint =
        event.clientX >= rect.left &&
        event.clientX <= rect.right &&
        event.clientY >= rect.top &&
        event.clientY <= rect.bottom
      const x = validPoint ? event.clientX : rect.left + 16
      const y = validPoint ? event.clientY : rect.top + rect.height / 2
      setMenu({ kind: 'context', x, y })
    }

    dom.addEventListener('compositionstart', onCompStart)
    dom.addEventListener('compositionend', onCompEnd)
    dom.addEventListener('contextmenu', onContextMenu)
    return () => {
      dom.removeEventListener('compositionstart', onCompStart)
      dom.removeEventListener('compositionend', onCompEnd)
      dom.removeEventListener('contextmenu', onContextMenu)
    }
  }, [editor, readOnly])

  // Re-measure edge handles on selection/doc changes, scroll (including horizontal table wrappers), and resize.
  useLayoutEffect(() => {
    if (!editor || editor.isDestroyed) return
    let frame = 0
    const scheduleMeasure = () => {
      if (frame) return
      frame = requestAnimationFrame(() => {
        frame = 0
        measureHandles()
      })
    }
    scheduleMeasure()
    editor.on('selectionUpdate', scheduleMeasure)
    editor.on('transaction', scheduleMeasure)
    const container = containerRef.current
    const surface = container?.querySelector('.mail-body-surface') ?? container?.querySelector('.mail-body-content')
    surface?.addEventListener('scroll', scheduleMeasure, { passive: true, capture: true })
    window.addEventListener('resize', scheduleMeasure)
    const ro = typeof ResizeObserver !== 'undefined' && container ? new ResizeObserver(scheduleMeasure) : null
    if (ro && container) ro.observe(container)
    return () => {
      if (frame) cancelAnimationFrame(frame)
      editor.off('selectionUpdate', scheduleMeasure)
      editor.off('transaction', scheduleMeasure)
      surface?.removeEventListener('scroll', scheduleMeasure, true)
      window.removeEventListener('resize', scheduleMeasure)
      ro?.disconnect()
    }
  }, [editor, containerRef, measureHandles])

  useEffect(() => {
    if (!menu) return
    const close = () => setMenu(null)
    window.addEventListener('scroll', close, true)
    window.addEventListener('resize', close)
    return () => {
      window.removeEventListener('scroll', close, true)
      window.removeEventListener('resize', close)
    }
  }, [menu])

  const anchor = useMemo(
    () => (menu ? { getBoundingClientRect: () => pointRect(menu.x, menu.y) } : null),
    [menu],
  )

  if (!editor || editor.isDestroyed || readOnly) return null

  const runAction = (fn: () => void) => {
    setMenu(null)
    if (!editor.isDestroyed && editor.isEditable) {
      editor.view.focus()
      fn()
    }
  }

  const cellBgSubmenu = (
    <DropdownMenuSub>
      <DropdownMenuSubTrigger>
        <HugeiconsIcon icon={PaintBoardIcon} strokeWidth={1.8} aria-hidden="true" />
        <span>{t('composer:table.cellBackground')}</span>
      </DropdownMenuSubTrigger>
      <DropdownMenuSubContent className="min-w-36">
        <DropdownMenuItem onClick={() => runAction(() => { editor.commands.setMailCellBackground(null) })}>
          <span aria-hidden="true" className="mail-color-swatch" data-swatch-cell-bg="" />
          <span>{t('composer:toolbar.none')}</span>
          {!tableState?.bg.mixed && tableState?.bg.value === '' && (
            <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.8} className="ml-auto" aria-hidden="true" />
          )}
        </DropdownMenuItem>
        {MAIL_CELL_BACKGROUNDS.map((color) => {
          const checked = !tableState?.bg.mixed && tableState?.bg.value === color.name
          return (
            <DropdownMenuItem
              key={color.name}
              onClick={() => runAction(() => { editor.commands.setMailCellBackground(color.name as MailCellBg) })}
            >
              <span aria-hidden="true" className="mail-color-swatch" data-swatch-cell-bg={color.name} />
              <span>{color.label}</span>
              {checked && <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.8} className="ml-auto" aria-hidden="true" />}
            </DropdownMenuItem>
          )
        })}
      </DropdownMenuSubContent>
    </DropdownMenuSub>
  )

  return (
    <>
      {handles && !composing && (
        <div className="mail-table-handles" aria-hidden={false}>
          <button
            type="button"
            className="mail-table-handle mail-table-handle-col"
            data-table-handle="col"
            aria-label={t('composer:table.columnActions')}
            title={t('composer:table.columnActions')}
            style={{ left: `${handles.colLeft}px`, top: `${handles.colTop}px` }}
            onMouseDown={(e) => e.preventDefault()}
            onClick={(e) => {
              const rect = e.currentTarget.getBoundingClientRect()
              setMenu({ kind: 'col', x: rect.left, y: rect.bottom + 4 })
            }}
          >
            <HugeiconsIcon icon={MoreHorizontalIcon} strokeWidth={2} className="size-3" aria-hidden="true" />
          </button>
          <button
            type="button"
            className="mail-table-handle mail-table-handle-row"
            data-table-handle="row"
            aria-label={t('composer:table.rowActions')}
            title={t('composer:table.rowActions')}
            style={{ left: `${handles.rowLeft}px`, top: `${handles.rowTop}px` }}
            onMouseDown={(e) => e.preventDefault()}
            onClick={(e) => {
              const rect = e.currentTarget.getBoundingClientRect()
              setMenu({ kind: 'row', x: rect.right + 4, y: rect.top })
            }}
          >
            <HugeiconsIcon icon={MoreHorizontalIcon} strokeWidth={2} className="size-3 rotate-90" aria-hidden="true" />
          </button>
          <button
            type="button"
            className="mail-table-handle mail-table-handle-add"
            data-table-handle="add-col"
            aria-label={t('composer:table.addColAfter')}
            title={t('composer:table.addColAfter')}
            style={{ left: `${handles.addColLeft}px`, top: `${handles.addColTop}px` }}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => runAction(() => {
              focusLastRowOrColumnCell(editor, 'lastCol')
              editor.commands.addMailColumnAfter()
            })}
          >
            <HugeiconsIcon icon={Add01Icon} strokeWidth={2} className="size-3" aria-hidden="true" />
          </button>
          <button
            type="button"
            className="mail-table-handle mail-table-handle-add"
            data-table-handle="add-row"
            aria-label={t('composer:table.addRowAfter')}
            title={t('composer:table.addRowAfter')}
            style={{ left: `${handles.addRowLeft}px`, top: `${handles.addRowTop}px` }}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => runAction(() => {
              focusLastRowOrColumnCell(editor, 'lastRow')
              editor.commands.addMailRowAfter()
            })}
          >
            <HugeiconsIcon icon={Add01Icon} strokeWidth={2} className="size-3" aria-hidden="true" />
          </button>
        </div>
      )}

      <DropdownMenu
        open={menu !== null && tableState !== null}
        modal={false}
        onOpenChange={(next) => {
          if (!next) setMenu(null)
        }}
      >
        <DropdownMenuContent
          anchor={anchor}
          align="start"
          side="bottom"
          sideOffset={0}
          alignOffset={0}
          aria-label={t('composer:table.menu')}
          className="w-auto min-w-44 max-w-60"
        >
          {menu?.kind !== 'col' && (
            <>
              <DropdownMenuItem onClick={() => runAction(() => { editor.commands.addMailRowBefore() })}>
                <HugeiconsIcon icon={RowInsertIcon} strokeWidth={1.8} aria-hidden="true" />
                <span>{t('composer:table.addRowBefore')}</span>
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => runAction(() => { editor.commands.addMailRowAfter() })}>
                <HugeiconsIcon icon={RowInsertIcon} strokeWidth={1.8} aria-hidden="true" />
                <span>{t('composer:table.addRowAfter')}</span>
              </DropdownMenuItem>
            </>
          )}
          {menu?.kind !== 'row' && (
            <>
              <DropdownMenuItem onClick={() => runAction(() => { editor.commands.addMailColumnBefore() })}>
                <HugeiconsIcon icon={ColumnInsertIcon} strokeWidth={1.8} aria-hidden="true" />
                <span>{t('composer:table.addColBefore')}</span>
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => runAction(() => { editor.commands.addMailColumnAfter() })}>
                <HugeiconsIcon icon={ColumnInsertIcon} strokeWidth={1.8} aria-hidden="true" />
                <span>{t('composer:table.addColAfter')}</span>
              </DropdownMenuItem>
            </>
          )}

          <DropdownMenuSeparator />

          {menu?.kind === 'context' && (
            <>
              <DropdownMenuItem
                disabled={!tableState?.canMerge}
                onClick={() => runAction(() => { editor.commands.mergeMailCells() })}
              >
                <HugeiconsIcon icon={TableCellsMergeIcon} strokeWidth={1.8} aria-hidden="true" />
                <span>{t('composer:table.mergeCells')}</span>
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={!tableState?.canSplit}
                onClick={() => runAction(() => { editor.commands.splitMailCell() })}
              >
                <HugeiconsIcon icon={TableCellsSplitIcon} strokeWidth={1.8} aria-hidden="true" />
                <span>{t('composer:table.splitCell')}</span>
              </DropdownMenuItem>
            </>
          )}
          {menu?.kind !== 'col' && (
            <DropdownMenuItem onClick={() => runAction(() => { editor.commands.toggleMailHeaderRow() })}>
              <HugeiconsIcon icon={Table01Icon} strokeWidth={1.8} aria-hidden="true" />
              <span>{t('composer:table.toggleHeaderRow')}</span>
            </DropdownMenuItem>
          )}
          {menu?.kind !== 'row' && (
            <DropdownMenuItem onClick={() => runAction(() => { editor.commands.toggleMailHeaderColumn() })}>
              <HugeiconsIcon icon={Table01Icon} strokeWidth={1.8} aria-hidden="true" />
              <span>{t('composer:table.toggleHeaderCol')}</span>
            </DropdownMenuItem>
          )}
          {cellBgSubmenu}
          {menu?.kind === 'context' && tableState?.inLink && onOpenLink && (
            <DropdownMenuItem onClick={() => { setMenu(null); onOpenLink() }}>
              <HugeiconsIcon icon={Link01Icon} strokeWidth={1.8} aria-hidden="true" />
              <span>{t('composer:toolbar.editLink')}</span>
            </DropdownMenuItem>
          )}

          <DropdownMenuSeparator />

          {menu?.kind !== 'col' && (
            <DropdownMenuItem variant="destructive" onClick={() => runAction(() => { editor.commands.deleteMailRow() })}>
              <HugeiconsIcon icon={RowDeleteIcon} strokeWidth={1.8} aria-hidden="true" />
              <span>{t('composer:table.deleteRow')}</span>
            </DropdownMenuItem>
          )}
          {menu?.kind !== 'row' && (
            <DropdownMenuItem variant="destructive" onClick={() => runAction(() => { editor.commands.deleteMailColumn() })}>
              <HugeiconsIcon icon={ColumnDeleteIcon} strokeWidth={1.8} aria-hidden="true" />
              <span>{t('composer:table.deleteCol')}</span>
            </DropdownMenuItem>
          )}
          {menu?.kind === 'context' && (
            <DropdownMenuItem variant="destructive" onClick={() => runAction(() => { editor.commands.deleteMailTable() })}>
              <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.8} aria-hidden="true" />
              <span>{t('composer:table.deleteTable')}</span>
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
    </>
  )
}
