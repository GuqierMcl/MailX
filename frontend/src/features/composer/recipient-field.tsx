import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { memo, useCallback, useEffect, useId, useImperativeHandle, useRef, useState, type ClipboardEvent, type FocusEvent, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode, type Ref } from 'react'
import { ContextMenu as ContextMenuPrimitive } from '@base-ui/react/context-menu'
import { useDraggable, useDroppable } from '@dnd-kit/react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight02Icon, Cancel01Icon, Copy01Icon } from '@hugeicons/core-free-icons'
import { ContextMenuContent, ContextMenuItem, ContextMenuSeparator } from '@/components/ui/context-menu'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { toast } from '@/components/ui/toast'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'
import { cn } from '@/lib/utils'
import { writeClipboardText } from '@/lib/clipboard'
import { IS_MAC, MOD_KEY } from '@/features/mail/shortcuts'
import { formatMailboxList, formatRecipient, isValidAddress, mergeRecipients, parseRecipients, splitRecipients, parseRecipient, type Recipient } from './address-parse'
import { SuggestionList } from './recipient-suggestions'
import { useContactSuggestions, type SuggestContacts } from './use-contact-suggestions'
import type { ContactSuggestion } from '@/generated/accounts'

/** The three recipient rows; chips move between them. */
export type RecipientRow = 'to' | 'cc' | 'bcc'

/** What a dragged chip carries, and what a row (or a collapsed row's toggle) accepts. */
export type RecipientDragData = { row: RecipientRow; index: number }
export type RecipientDropData = { row: RecipientRow }

const MOVE_LABEL: Record<RecipientRow, 'composer:recipient.moveToTo' | 'composer:recipient.moveToCc' | 'composer:recipient.moveToBcc'> = {
  to: 'composer:recipient.moveToTo', cc: 'composer:recipient.moveToCc', bcc: 'composer:recipient.moveToBcc',
}

export type RecipientFieldHandle = {
  focus: () => void
  /** Whether focus is anywhere in the row. */
  hasFocus: () => boolean
  /** Commits any un-tokenized input text immediately and returns the resulting recipients. */
  flush: () => Recipient[]
}

type RecipientFieldProps = {
  label: string
  value: Recipient[]
  onChange: (next: Recipient[]) => void
  /** Notify the editor before a partial address becomes a recipient. */
  onTextInput?: () => void
  disabled?: boolean
  autoFocus?: boolean
  /** Extra controls at the right edge of the row (the Cc / Bcc toggles). */
  trailing?: ReactNode
  /**
   * Which row this is. With it the row accepts dragged chips, its chips can be
   * dragged, and their menu offers moving to the other rows through `onMove`.
   */
  row?: RecipientRow
  onMove?: (index: number, to: RecipientRow) => void
  /** Focus entered (true) or left (false) the row as a whole. */
  onFocusChange?: (focused: boolean) => void
  fieldRef?: Ref<RecipientFieldHandle>
  /** Address suggestions as the user types (sending.md section 17.4). */
  suggest?: SuggestContacts
  /** Lowercase addresses already in any recipient row; they are never suggested. */
  exclude?: ReadonlySet<string>
}

const NONE: ReadonlySet<string> = new Set()

/** Rows register here so starting a selection in one row drops the others. */
const selectionClearers = new Set<() => void>()

function clearOtherRowSelections(self: () => void) {
  for (const clear of selectionClearers) if (clear !== self) clear()
}

const EMPTY_SELECTION: ReadonlySet<number> = new Set<number>()
/** Same distance the chip drag waits for, so a click never sweeps a marquee. */
const MARQUEE_THRESHOLD = 4
/** A drag that ends over a chip must not also edit or toggle it. */
const CLICK_GRACE_MS = 300

/** Shift or the platform primary modifier (`⌘` on macOS, `Ctrl` elsewhere; `metaKey` also accepted on non-Mac) selects chips instead of moving or editing them. */
function isRecipientSelectModifier(event: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean; altKey: boolean }): boolean {
  return !event.altKey && (event.shiftKey || event.metaKey || (!IS_MAC && event.ctrlKey))
}

type ChipBox = { index: number; left: number; top: number; right: number; bottom: number }
type AreaBox = { left: number; top: number; right: number; bottom: number }

/** One pointer sweep from a blank spot or a selected chip; only one row ever has one running. */
type MarqueeGesture = {
  pointerId: number
  startX: number
  startY: number
  /** Keep the chips selected before the sweep (Shift/Cmd/Ctrl, or a drag that started on a selected chip) and add to them. */
  additive: boolean
  base: ReadonlySet<number>
  /** What was selected before this gesture; restored when the pointer is cancelled. */
  before: ReadonlySet<number>
  chips: ChipBox[]
  area: AreaBox
  active: boolean
  applied: ReadonlySet<number> | null
}

function sameSelection(a: ReadonlySet<number> | null, b: ReadonlySet<number>): boolean {
  if (!a || a.size !== b.size) return false
  for (const index of a) if (!b.has(index)) return false
  return true
}

function hasNativeTextSelection(input: HTMLInputElement | null): boolean {
  if (input && document.activeElement === input && input.selectionStart !== input.selectionEnd) return true
  const selection = document.getSelection()
  return !!selection && !selection.isCollapsed && selection.toString().length > 0
}

/**
 * Tokenized address input. Enter, comma, semicolon or leaving the field turns the
 * text into chips; pasting "Name <a@b>, c@d" splits at once; Backspace on an empty
 * input removes the last chip. An address that does not parse stays as an error
 * chip (and blocks sending) so nothing the user typed disappears.
 *
 * Chips are separate components so the input stays the row's one text control;
 * suggestions (sending.md section 17.4) attach to that input.
 *
 * Chips can be selected together (rubber band from the row's blank space,
 * Shift/Cmd/Ctrl+click, Shift+Space, Cmd/Ctrl+A) and copied as RFC 5322 address text
 * (Cmd/Ctrl+C, the chip menu) or removed with Backspace/Delete. Esc or clicking blank
 * space / outside the row clears them.
 */
export function RecipientField({ label, value, onChange, onTextInput, disabled, autoFocus, trailing, row, onMove, onFocusChange, fieldRef, suggest, exclude = NONE }: RecipientFieldProps) {
  useTranslation('composer')
  const [text, setText] = useState('')
  const inputRef = useRef<HTMLInputElement>(null)
  const id = useId()
  const invalidCount = value.filter((item) => !item.valid).length
  const { ref: dropRef, isDropTarget } = useDroppable<RecipientDropData>({ id: `recipient-row-${row ?? id}`, data: { row: row ?? 'to' }, disabled: !row || disabled })
  const rowRef = useRef<HTMLDivElement | null>(null)
  const [chipArea, setChipArea] = useState<HTMLDivElement | null>(null)
  const chipAreaRef = useRef<HTMLDivElement | null>(null)
  const marqueeRef = useRef<HTMLDivElement | null>(null)
  const composing = useRef(false)
  const suggestions = useContactSuggestions(suggest, exclude)
  const listId = `${id}-suggestions`
  const optionId = useCallback((index: number) => `${id}-suggestion-${index}`, [id])

  // Selected chips, by index into `value`. At most one row keeps a selection.
  const [selected, setSelected] = useState<ReadonlySet<number>>(EMPTY_SELECTION)
  const selectedRef = useRef<ReadonlySet<number>>(EMPTY_SELECTION)
  const setSelection = useCallback((next: ReadonlySet<number>) => {
    selectedRef.current = next
    setSelected(next)
  }, [])
  const clearSelf = useCallback(() => setSelection(EMPTY_SELECTION), [setSelection])
  const gestureRef = useRef<MarqueeGesture | null>(null)
  const detachGesture = useRef<(() => void) | null>(null)
  const suppressClickUntil = useRef(0)
  const openMenuChipRef = useRef<number | null>(null)
  const onMenuOpenChange = useCallback((chipIndex: number, open: boolean) => {
    if (open) openMenuChipRef.current = chipIndex
    else if (openMenuChipRef.current === chipIndex) openMenuChipRef.current = null
  }, [])
  const setChipAreaNode = useCallback((element: HTMLDivElement | null) => {
    chipAreaRef.current = element
    setChipArea(element)
  }, [])

  useEffect(() => {
    selectionClearers.add(clearSelf)
    return () => {
      selectionClearers.delete(clearSelf)
      detachGesture.current?.()
      detachGesture.current = null
      gestureRef.current = null
    }
  }, [clearSelf])

  // Adding, removing, editing or moving recipients retires the selection.
  const listKey = value.map((item) => `${item.valid ? '1' : '0'}\u0000${item.name ?? ''}\u0000${item.address}`).join('\u0001')
  useEffect(() => {
    openMenuChipRef.current = null
    if (selectedRef.current.size > 0) clearSelf()
  }, [listKey, clearSelf])

  // Clicking outside this row (except its chip context menu) dismisses the selection.
  useEffect(() => {
    if (selected.size === 0) return
    const onDocumentPointerDown = (native: PointerEvent) => {
      const target = native.target instanceof Element ? native.target : null
      if (!target || rowRef.current?.contains(target)) return
      if (target.closest('[data-slot="context-menu-content"], [role="menu"]')) return
      clearSelf()
    }
    document.addEventListener('pointerdown', onDocumentPointerDown, true)
    return () => document.removeEventListener('pointerdown', onDocumentPointerDown, true)
  }, [selected.size, clearSelf])

  useImperativeHandle(fieldRef, () => ({
    focus: () => inputRef.current?.focus(),
    hasFocus: () => rowRef.current?.contains(document.activeElement) ?? false,
    flush: () => {
      suggestions.close()
      const parsed = parseRecipients(text)
      if (text) setText('')
      if (!parsed.length) return value
      const next = mergeRecipients(value, parsed)
      onChange(next)
      return next
    },
  }), [onChange, suggestions, text, value])

  const commit = (incoming: Recipient[]) => {
    if (incoming.length) onChange(mergeRecipients(value, incoming))
  }

  const commitText = () => {
    suggestions.close()
    const parsed = parseRecipients(text)
    if (text) setText('')
    commit(parsed)
  }

  const onInput = (next: string) => {
    onTextInput?.()
    if (selectedRef.current.size > 0) clearSelf()
    const { segments, trailing: rest } = splitRecipients(next)
    if (segments.length === 0) {
      setText(next)
      // Mid-composition text is not what the user means yet; ask once it ends.
      if (!composing.current) suggestions.request(next)
      return
    }
    commit(segments.flatMap((segment) => parseRecipient(segment) ?? []))
    setText(rest.trimStart())
    suggestions.request(rest)
  }

  const pick = (item: ContactSuggestion) => {
    suggestions.close()
    setText('')
    if (item.groupId) {
      // Expand only members not already present in any recipient row.
      const fresh = (item.groupMembers ?? []).filter((member) => !exclude.has(member.address.trim().toLowerCase()))
      if (fresh.length > 0) {
        commit(fresh.map((member) => ({
          name: member.name ?? null,
          address: member.address,
          valid: isValidAddress(member.address),
        })))
      }
    } else if (item.address) {
      commit([{ name: item.name, address: item.address, valid: isValidAddress(item.address) }])
    }
    inputRef.current?.focus()
  }

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    // keyCode 229: some WebViews report the key that ends a composition without `isComposing`.
    if (event.nativeEvent.isComposing || composing.current || event.keyCode === 229) return
    if (suggestions.open) {
      const plain = !event.metaKey && !event.ctrlKey && !event.altKey
      if (plain && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
        event.preventDefault()
        suggestions.move(event.key === 'ArrowDown' ? 1 : -1)
        return
      }
      if (plain && !event.shiftKey && (event.key === 'Enter' || event.key === 'Tab')) {
        event.preventDefault()
        pick(suggestions.items[suggestions.active])
        return
      }
      if (event.key === 'Escape') {
        // Only the list closes: the typed text stays, and nothing else (the send button's confirmation or a parent modal Dialog) sees this Esc.
        event.preventDefault()
        event.stopPropagation()
        event.nativeEvent.stopPropagation()
        suggestions.close()
        return
      }
    }
    if (event.key === 'Enter') {
      if (text.trim()) {
        // Cmd/Ctrl+Enter also sends (see SendButton): the typed address must be a chip by then.
        if (!(event.metaKey || event.ctrlKey)) event.preventDefault()
        commitText()
      }
    } else if ((event.key === 'Backspace' || event.key === 'Delete') && text === '' && selectedRef.current.size > 0 && !event.metaKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault()
      removeSelected()
    } else if (event.key === 'Backspace' && text === '' && value.length > 0) {
      event.preventDefault()
      onChange(value.slice(0, -1))
    }
  }

  const onPaste = (event: ClipboardEvent<HTMLInputElement>) => {
    const pasted = event.clipboardData.getData('text')
    if (!/[,;，；\n\r]/.test(pasted)) return
    event.preventDefault()
    commit(parseRecipients(text + pasted))
    setText('')
  }

  const edit = useCallback((index: number) => {
    const item = value[index]
    if (!item) return
    clearSelf()
    onChange(value.filter((_, position) => position !== index))
    setText(formatRecipient(item))
    inputRef.current?.focus()
  }, [clearSelf, onChange, value])

  const remove = useCallback((index: number) => {
    clearSelf()
    onChange(value.filter((_, position) => position !== index))
  }, [clearSelf, onChange, value])

  const removeSelected = useCallback((): boolean => {
    const picked = selectedRef.current
    if (picked.size === 0) return false
    clearSelf()
    onChange(value.filter((_, position) => !picked.has(position)))
    inputRef.current?.focus()
    return true
  }, [clearSelf, onChange, value])

  const moveChip = useCallback((index: number, to: RecipientRow) => {
    clearSelf()
    onMove?.(index, to)
  }, [clearSelf, onMove])

  const toggleSelection = useCallback((index: number) => {
    clearOtherRowSelections(clearSelf)
    const next = new Set(selectedRef.current)
    if (next.has(index)) next.delete(index)
    else next.add(index)
    setSelection(next.size > 0 ? next : EMPTY_SELECTION)
  }, [clearSelf, setSelection])

  const pickSelected = useCallback((): Recipient[] => {
    const items: Recipient[] = []
    for (const index of [...selectedRef.current].sort((a, b) => a - b)) {
      const item = value[index]
      if (item) items.push(item)
    }
    return items
  }, [value])

  const copySelection = useCallback(async () => {
    const items = pickSelected()
    if (items.length === 0) return
    if (!(await writeClipboardText(formatMailboxList(items)))) toast.error(t('composer:recipient.copyFailed'))
  }, [pickSelected])

  const applyGesture = useCallback((gesture: MarqueeGesture, clientX: number, clientY: number) => {
    const dx = clientX - gesture.startX
    const dy = clientY - gesture.startY
    if (!gesture.active) {
      if (dx * dx + dy * dy < MARQUEE_THRESHOLD * MARQUEE_THRESHOLD) return
      gesture.active = true
    }
    const { area } = gesture
    const left = Math.max(area.left, Math.min(gesture.startX, clientX))
    const right = Math.min(area.right, Math.max(gesture.startX, clientX))
    const top = Math.max(area.top, Math.min(gesture.startY, clientY))
    const bottom = Math.min(area.bottom, Math.max(gesture.startY, clientY))
    const marquee = marqueeRef.current
    if (marquee) {
      marquee.style.display = 'block'
      marquee.style.left = `${left - area.left}px`
      marquee.style.top = `${top - area.top}px`
      marquee.style.width = `${Math.max(0, right - left)}px`
      marquee.style.height = `${Math.max(0, bottom - top)}px`
    }
    const hits = new Set<number>()
    for (const chip of gesture.chips) {
      if (chip.right > left && chip.left < right && chip.bottom > top && chip.top < bottom) hits.add(chip.index)
    }
    const next: ReadonlySet<number> = gesture.additive ? new Set([...gesture.base, ...hits]) : hits
    if (!sameSelection(gesture.applied, next)) {
      gesture.applied = next
      setSelection(next)
    }
  }, [setSelection])

  const finishGesture = useCallback((result: 'commit' | 'cancel' | 'clear') => {
    const gesture = gestureRef.current
    if (!gesture) return
    gestureRef.current = null
    detachGesture.current?.()
    detachGesture.current = null
    const marquee = marqueeRef.current
    if (marquee) marquee.style.display = 'none'
    if (result === 'clear') setSelection(EMPTY_SELECTION)
    else if (result === 'cancel') setSelection(gesture.before)
    if (gesture.active) suppressClickUntil.current = Date.now() + CLICK_GRACE_MS
  }, [setSelection])

  const beginGesture = useCallback((event: ReactPointerEvent<HTMLDivElement>, additive: boolean) => {
    const area = chipAreaRef.current
    if (!area || gestureRef.current) return
    const box = area.getBoundingClientRect()
    const chips: ChipBox[] = []
    for (const element of area.querySelectorAll<HTMLElement>('[data-recipient-chip]')) {
      const index = Number(element.dataset.index)
      if (!Number.isInteger(index)) continue
      const rect = element.getBoundingClientRect()
      chips.push({ index, left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom })
    }
    const before = selectedRef.current
    const gesture: MarqueeGesture = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      additive,
      base: additive ? before : EMPTY_SELECTION,
      before,
      chips,
      area: { left: box.left, top: box.top, right: box.right, bottom: box.bottom },
      active: false,
      applied: null,
    }
    gestureRef.current = gesture
    const move = (native: PointerEvent) => {
      if (native.pointerId === gesture.pointerId) applyGesture(gesture, native.clientX, native.clientY)
    }
    const up = (native: PointerEvent) => {
      if (native.pointerId === gesture.pointerId) finishGesture('commit')
    }
    const cancel = (native: PointerEvent) => {
      if (native.pointerId === gesture.pointerId) finishGesture('cancel')
    }
    const key = (native: globalThis.KeyboardEvent) => {
      if (native.key !== 'Escape' || native.isComposing || native.keyCode === 229) return
      native.preventDefault()
      native.stopPropagation()
      finishGesture('clear')
    }
    const blur = () => finishGesture('cancel')
    window.addEventListener('pointermove', move, true)
    window.addEventListener('pointerup', up, true)
    window.addEventListener('pointercancel', cancel, true)
    window.addEventListener('keydown', key, true)
    window.addEventListener('blur', blur)
    detachGesture.current = () => {
      window.removeEventListener('pointermove', move, true)
      window.removeEventListener('pointerup', up, true)
      window.removeEventListener('pointercancel', cancel, true)
      window.removeEventListener('keydown', key, true)
      window.removeEventListener('blur', blur)
    }
  }, [applyGesture, finishGesture])

  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (disabled || event.button !== 0 || !event.isPrimary || event.pointerType === 'touch') return
    if (IS_MAC && event.ctrlKey && !event.metaKey) return
    const target = event.target as HTMLElement
    // Menus and other poppers are rendered inside this component tree but outside the row in the DOM.
    if (!rowRef.current?.contains(target)) return
    clearOtherRowSelections(clearSelf)
    const chipElement = target.closest<HTMLElement>('[data-recipient-chip]')
    if (chipElement) {
      if (target.closest('[data-chip-remove]')) return
      // A drag that starts on a selected chip (or with Shift/Cmd/Ctrl) sweeps the selection; the chip's
      // own drag is disabled while selected, so one gesture never moves chips and selects at once.
      if (isRecipientSelectModifier(event) || selectedRef.current.has(Number(chipElement.dataset.index))) beginGesture(event, true)
      return
    }
    if (target.closest('button, a, [role="button"], label')) return
    const input = inputRef.current
    if (target === input && input.value !== '') return
    // The blank part of the row (an empty input included): a click clears the selection and
    // focuses the input, a drag from here paints the marquee.
    event.preventDefault()
    input?.focus()
    if (value.length === 0) return
    if (isRecipientSelectModifier(event)) beginGesture(event, true)
    else {
      setSelection(EMPTY_SELECTION)
      beginGesture(event, false)
    }
  }

  // Capture: a chip's focus-opened tooltip consumes Escape on its own bubble keydown, while
  // the suggestion list still closes first when open on the input; stopping native propagation
  // keeps Escape from leaking to window listeners (such as SendButton confirmation or a Dialog).
  const onFieldKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (disabled || event.nativeEvent.isComposing || composing.current || event.keyCode === 229) return
    const target = event.target as Node
    if (!rowRef.current?.contains(target)) return
    const mod = (event.metaKey || event.ctrlKey) && !event.altKey
    if (event.key === 'Escape' && !mod && !event.altKey) {
      if (suggestions.open && target === inputRef.current) return
      if (selectedRef.current.size === 0) return
      event.preventDefault()
      event.stopPropagation()
      event.nativeEvent.stopPropagation()
      clearSelf()
      return
    }
    if (!mod && !event.altKey && (event.key === 'Backspace' || event.key === 'Delete')) {
      if (selectedRef.current.size === 0) return
      if (target === inputRef.current && inputRef.current && inputRef.current.value !== '') return
      event.preventDefault()
      event.stopPropagation()
      removeSelected()
      return
    }
    if (!mod || event.shiftKey) return
    const key = event.key.toLowerCase()
    if (key === 'a') {
      if (value.length === 0) return
      const input = inputRef.current
      // With typed text the input's own select-all stays native; otherwise Cmd/Ctrl+A picks this row only.
      if (event.target === input && input && input.value !== '') return
      event.preventDefault()
      clearOtherRowSelections(clearSelf)
      setSelection(new Set(value.keys()))
    } else if (key === 'c') {
      if (selectedRef.current.size === 0 || hasNativeTextSelection(inputRef.current)) return
      event.preventDefault()
      void copySelection()
    }
  }

  // Native Copy (Edit menu, context menu, the Copy key): the selected chips stand in for text.
  const onCopy = (event: ClipboardEvent<HTMLDivElement>) => {
    if (disabled || selectedRef.current.size === 0 || hasNativeTextSelection(inputRef.current)) return
    const items = pickSelected()
    if (items.length === 0) return
    event.preventDefault()
    event.clipboardData.setData('text/plain', formatMailboxList(items))
  }

  // Focus moving between the input and the chips is not leaving the row.
  const focusLeaves = (event: FocusEvent<HTMLDivElement>) => !event.currentTarget.contains(event.relatedTarget as Node | null)
  const selectedCount = selected.size
  const showCopySelection = selectedCount > 1

  return (
    <div
      ref={(element) => { rowRef.current = element; dropRef(element) }}
      data-slot="recipient-field"
      data-drop-target={isDropTarget || undefined}
      className="group/field flex items-start gap-2 rounded-lg px-2 py-1 transition-colors focus-within:bg-muted/50 hover:bg-muted/30 data-drop-target:bg-muted/60 motion-reduce:transition-none"
      onFocus={(event) => { if (focusLeaves(event)) onFocusChange?.(true) }}
      onBlur={(event) => {
        if (focusLeaves(event)) {
          onFocusChange?.(false)
          const next = event.relatedTarget instanceof Element ? event.relatedTarget : null
          if (next && openMenuChipRef.current === null && !next.closest('[data-slot="context-menu-content"], [role="menu"]')) {
            clearSelf()
          }
        }
      }}
      onPointerDown={onPointerDown}
      onKeyDownCapture={onFieldKeyDown}
      onCopy={onCopy}
      onMouseDown={(event) => {
        // Clicking the empty part of the row (or of the chip area) focuses the input, not the chips.
        const slot = (event.target as HTMLElement).dataset.slot
        if (event.target === event.currentTarget || slot === 'recipient-chips' || slot === 'recipient-input-slot') {
          event.preventDefault()
          inputRef.current?.focus()
        }
      }}
    >
      <label htmlFor={id} className="w-14 shrink-0 text-xs leading-6 text-muted-foreground">{label}</label>
      <div ref={setChipAreaNode} data-slot="recipient-chips" className="relative flex min-w-0 flex-1 flex-wrap items-center gap-1">
        <div ref={marqueeRef} aria-hidden="true" style={{ display: 'none' }} data-slot="recipient-marquee"
          className="pointer-events-none absolute z-10 rounded-xs border border-[var(--mail-selection-accent)] bg-[var(--mail-selection)]" />
        {value.map((item, index) => (
          <RecipientChip
            key={`${item.address}-${index}`}
            item={item}
            index={index}
            row={row}
            disabled={disabled}
            selected={selected.has(index)}
            showCopySelected={showCopySelection && selected.has(index)}
            suppressClickUntil={suppressClickUntil}
            onEdit={edit}
            onRemove={remove}
            onMove={onMove ? moveChip : undefined}
            onToggleSelect={toggleSelection}
            onCopySelected={copySelection}
            onMenuOpenChange={onMenuOpenChange}
          />
        ))}
        {/* Unfocused it takes only what is left of the last line, so full chips never leave an empty
            line under them; focused (or with a selection) it shares one non-wrapping trailing slot with
            the hint so showing the hint never wraps onto a new line mid-drag. */}
        <div
          data-slot="recipient-input-slot"
          className={cn(
            'flex h-6 min-w-0 flex-1 basis-0 items-center gap-1 focus-within:min-w-16 focus-within:basis-16',
            selectedCount > 0 && 'min-w-16 basis-16',
          )}
        >
          <input
            id={id}
            ref={inputRef}
            value={text}
            disabled={disabled}
            autoFocus={autoFocus}
            aria-invalid={invalidCount > 0 || undefined}
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={suggestions.open}
            aria-controls={suggestions.open ? listId : undefined}
            aria-activedescendant={suggestions.open ? optionId(suggestions.active) : undefined}
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            onChange={(event) => onInput(event.target.value)}
            onKeyDown={onKeyDown}
            onPaste={onPaste}
            onBlur={commitText}
            onCompositionStart={() => { composing.current = true }}
            onCompositionEnd={(event) => {
              composing.current = false
              suggestions.request(splitRecipients(event.currentTarget.value).trailing)
            }}
            className="h-6 w-0 min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted-foreground disabled:cursor-not-allowed"
          />
          {selectedCount > 0 && (
            <span
              role="status"
              aria-live="polite"
              data-slot="recipient-selection-hint"
              className="pointer-events-none ml-auto inline-flex h-6 min-w-0 max-w-full shrink items-center rounded-md bg-muted px-1.5 text-xs text-muted-foreground"
            >
              <span className="truncate">
                {t('composer:recipient.selectionHint', { count: selectedCount, shortcut: `${MOD_KEY}+C` })}
              </span>
            </span>
          )}
        </div>
      </div>
      {trailing && <div className="flex h-6 shrink-0 items-center gap-0.5">{trailing}</div>}
      {suggestions.open && (
        <SuggestionList id={listId} anchor={chipArea} items={suggestions.items} active={suggestions.active} query={text}
          resolvedQuery={suggestions.resolvedQuery} optionId={optionId} onHover={suggestions.setActive} onPick={pick} />
      )}
    </div>
  )
}

type RecipientChipProps = {
  item: Recipient
  index: number
  row?: RecipientRow
  disabled?: boolean
  selected: boolean
  /** The chip is part of a multi-selection: its menu offers copying the whole selection. */
  showCopySelected: boolean
  /** Set when a marquee drag ended, so the click that follows it does not edit the chip. */
  suppressClickUntil: { current: number }
  onEdit: (index: number) => void
  onRemove: (index: number) => void
  onMove?: (index: number, to: RecipientRow) => void
  onToggleSelect: (index: number) => void
  onCopySelected: () => void
  onMenuOpenChange: (index: number, open: boolean) => void
}

/**
 * One address. Click edits it, the × removes it; a drag (pointer only, after a
 * few pixels so a click stays a click) moves it to another row, and the context
 * menu (right click, the menu key or Shift+F10) offers the same by keyboard.
 * Shift/Cmd/Ctrl+click or Shift+Space selects it instead of editing; a selected chip
 * drags the row's selection rather than moving itself.
 */
const RecipientChip = memo(function RecipientChip({ item, index, row, disabled, selected, showCopySelected, suppressClickUntil, onEdit, onRemove, onMove, onToggleSelect, onCopySelected, onMenuOpenChange }: RecipientChipProps) {
  const chip = useRef<HTMLSpanElement | null>(null)
  const draggedAt = useRef(0)
  const { ref, handleRef, isDragging } = useDraggable<RecipientDragData>({
    id: `recipient-${row ?? 'none'}-${index}-${item.address}`,
    data: { row: row ?? 'to', index },
    // A selected chip starts a selection sweep instead of a chip move.
    disabled: !row || disabled || selected,
  })
  // A drag that ends over the chip must not also start editing it.
  useEffect(() => { if (!isDragging) return; return () => { draggedAt.current = Date.now() } }, [isDragging])
  const full = item.valid ? formatRecipient(item) : t('composer:recipient.invalid', { address: item.address })
  const targets = row && onMove ? (['to', 'cc', 'bcc'] as const).filter((target) => target !== row) : []

  return (
    <ContextMenuPrimitive.Root disabled={disabled} onOpenChange={(open) => onMenuOpenChange(index, open)}>
      <ContextMenuPrimitive.Trigger
        render={<span ref={(element: HTMLSpanElement | null) => { chip.current = element; ref(element) }} />}
        data-recipient-chip=""
        data-index={index}
        data-invalid={!item.valid || undefined}
        data-selected={selected || undefined}
        data-dragging={isDragging || undefined}
        className={cn(
          'inline-flex h-5 max-w-full items-center gap-0.5 rounded-md pr-0.5 pl-2 text-xs select-none',
          item.valid
            ? 'bg-secondary text-secondary-foreground data-selected:bg-[var(--mail-selection)] data-selected:text-foreground data-selected:ring-2 data-selected:ring-[var(--mail-selection-accent)] data-selected:ring-inset'
            : 'bg-destructive/10 text-destructive ring-1 ring-destructive/60 ring-inset data-selected:bg-destructive/20',
          'data-dragging:shadow-md',
        )}
        onContextMenu={(event) => { if (chip.current) anchorContextMenuAt(event, chip.current) }}
      >
        <Tooltip disabled={isDragging}>
          <TooltipTrigger
            render={(
              <button
                ref={handleRef}
                type="button"
                disabled={disabled}
                aria-pressed={selected}
                onClick={(event) => {
                  if (Date.now() - draggedAt.current < CLICK_GRACE_MS || Date.now() < suppressClickUntil.current) return
                  if (isRecipientSelectModifier(event)) {
                    onToggleSelect(index)
                    return
                  }
                  onEdit(index)
                }}
                onKeyDown={(event) => {
                  // Shift+Space selects the chip without entering edit mode.
                  if (event.key === ' ' && event.shiftKey && !event.metaKey && !event.ctrlKey && !event.altKey) {
                    event.preventDefault()
                    event.stopPropagation()
                    onToggleSelect(index)
                  }
                }}
                aria-label={item.valid ? undefined : t('composer:recipient.editInvalid', { address: item.address })}
                className="min-w-0 truncate rounded-sm outline-hidden focus-visible:ring-2 focus-visible:ring-ring/50"
              />
            )}
          >
            {item.valid ? item.name || item.address : item.address}
          </TooltipTrigger>
          <TooltipContent>{full}</TooltipContent>
        </Tooltip>
        {!disabled && (
          <button
            type="button"
            data-chip-remove=""
            aria-label={t('composer:recipient.remove', { address: item.address })}
            onClick={() => onRemove(index)}
            className="flex size-4 shrink-0 items-center justify-center rounded-sm opacity-60 outline-hidden hover:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <HugeiconsIcon icon={Cancel01Icon} className="size-3" strokeWidth={2} />
          </button>
        )}
      </ContextMenuPrimitive.Trigger>
      <ContextMenuContent aria-label={t('composer:recipient.menu', { address: item.address })} className="min-w-36">
        {showCopySelected && (
          <>
            <ContextMenuItem onClick={() => void onCopySelected()}>
              <HugeiconsIcon icon={Copy01Icon} />
              {t('composer:recipient.copySelected')}
            </ContextMenuItem>
            <ContextMenuSeparator />
          </>
        )}
        {targets.map((target) => (
          <ContextMenuItem key={target} onClick={() => onMove?.(index, target)}>
            <HugeiconsIcon icon={ArrowRight02Icon} />
            {t(MOVE_LABEL[target])}
          </ContextMenuItem>
        ))}
        {targets.length > 0 && <ContextMenuSeparator />}
        <ContextMenuItem onClick={async () => {
          if (!(await writeClipboardText(item.address))) toast.error(t('mail:copyEmailAddressFailed'))
        }}>
          <HugeiconsIcon icon={Copy01Icon} />
          {t('composer:recipient.copy')}
        </ContextMenuItem>
        <ContextMenuItem variant="destructive" onClick={() => onRemove(index)}>
          <HugeiconsIcon icon={Cancel01Icon} />
          {t('composer:recipient.removeShort')}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenuPrimitive.Root>
  )
})
