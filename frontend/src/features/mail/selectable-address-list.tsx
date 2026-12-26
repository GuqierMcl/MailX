import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type FocusEvent, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon } from '@hugeicons/core-free-icons'
import type { MailAddress } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/toast'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { formatAddressList } from '@/features/composer/address-parse'
import { t } from '@/i18n'
import { writeClipboardText } from '@/lib/clipboard'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { AddressBoundary, AddressChip, type AddressActions } from './address-popover'
import { IS_MAC } from './shortcuts'

const EMPTY_SELECTION: ReadonlySet<number> = new Set()
const MARQUEE_THRESHOLD = 4
const CLICK_GRACE_MS = 300
const MODIFIER_CLICK_DEDUP_MS = 1000

type ChipBox = { index: number; left: number; top: number; right: number; bottom: number }
type AreaBox = { left: number; top: number; right: number; bottom: number }

type MarqueeGesture = {
  pointerId: number
  startX: number
  startY: number
  area: AreaBox
  chips: ChipBox[]
  additive: boolean
  base: ReadonlySet<number>
  active: boolean
  applied: ReadonlySet<number> | null
}

function sameSelection(a: ReadonlySet<number>, b: ReadonlySet<number>): boolean {
  if (a.size !== b.size) return false
  for (const index of a) if (!b.has(index)) return false
  return true
}

function addressListCount(text: string): number {
  return text ? text.split(', ').length : 0
}

function isSelectionModifier(event: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean; altKey: boolean }): boolean {
  return !event.altKey && (event.shiftKey || event.metaKey || (!IS_MAC && event.ctrlKey))
}

function rangeTouchesNode(range: Range, node: Node): boolean {
  if (typeof range.intersectsNode === 'function') {
    try {
      return range.intersectsNode(node)
    } catch {
      // A detached range cannot describe the current selection; fall back to containment.
    }
  }
  return node.contains(range.startContainer) || node.contains(range.endContainer) || node.contains(range.commonAncestorContainer)
}

/** Address chips whose text is touched by the current document selection in this row. */
function selectedAddressIndexes(row: HTMLElement | null, selection: Selection | null): ReadonlySet<number> {
  if (!row || !selection || selection.isCollapsed || selection.rangeCount === 0) return EMPTY_SELECTION
  const chips = Array.from(row.querySelectorAll<HTMLElement>('[data-reader-address-index]'))
  if (chips.length === 0) return EMPTY_SELECTION
  const hits = new Set<number>()
  for (let rangeIndex = 0; rangeIndex < selection.rangeCount; rangeIndex += 1) {
    const range = selection.getRangeAt(rangeIndex)
    // A selection crossing two rows belongs to neither row's local copy action; leave it native.
    if (!row.contains(range.commonAncestorContainer)) continue
    for (const chip of chips) {
      if (!rangeTouchesNode(range, chip)) continue
      const index = Number(chip.dataset.readerAddressIndex)
      if (Number.isInteger(index) && index >= 0) hits.add(index)
    }
  }
  return hits.size > 0 ? hits : EMPTY_SELECTION
}

/**
 * Expanded reader header row for To / Cc / Reply-To.
 *
 * The address text stays selectable as ordinary text and each chip keeps its
 * contact-card click and right-click menu. A mouse sweep from the row's blank
 * space, or Shift/Ctrl-click on a chip, also selects addresses for a clean
 * bare-address copy; the native copy event is canonicalized when it touches
 * these chips, so copying a multi-line visual selection still pastes into Compose.
 */
export function SelectableAddressList({
  label,
  addresses,
  client,
  accountId,
  actions,
  onOpen,
  resetKey,
  className,
}: {
  label: string
  addresses: MailAddress[]
  client: MailxClient
  accountId: string
  actions?: AddressActions
  onOpen?: () => void
  resetKey?: string | null
  className?: string
}) {
  useTranslation()
  const contactDirectory = useContactDirectory()
  const resolvedAddresses = useMemo(
    () => addresses.map((address) => withContactName(contactDirectory, address)),
    [addresses, contactDirectory],
  )
  const resolvedRef = useRef(resolvedAddresses)
  useEffect(() => {
    resolvedRef.current = resolvedAddresses
  }, [resolvedAddresses])
  const allAddressesText = useMemo(() => formatAddressList(resolvedAddresses), [resolvedAddresses])
  const allAddressesCount = addressListCount(allAddressesText)

  const [selected, setSelected] = useState<ReadonlySet<number>>(EMPTY_SELECTION)
  const selectedRef = useRef<ReadonlySet<number>>(EMPTY_SELECTION)
  const [textSelected, setTextSelected] = useState<ReadonlySet<number>>(EMPTY_SELECTION)
  const textSelectedRef = useRef<ReadonlySet<number>>(EMPTY_SELECTION)
  const anchorRef = useRef<number | null>(null)
  const rowRef = useRef<HTMLDivElement | null>(null)
  const marqueeRef = useRef<HTMLDivElement | null>(null)
  const gestureRef = useRef<MarqueeGesture | null>(null)
  const detachGestureRef = useRef<(() => void) | null>(null)
  const suppressClickUntil = useRef(0)
  const modifierHandled = useRef<{ index: number; at: number } | null>(null)

  const setSelectedIndexes = useCallback((next: ReadonlySet<number>) => {
    selectedRef.current = next
    setSelected(next)
  }, [])

  const setTextSelectedIndexes = useCallback((next: ReadonlySet<number>) => {
    if (sameSelection(textSelectedRef.current, next)) return
    textSelectedRef.current = next
    setTextSelected(next)
  }, [])

  const activeSelected = useMemo(() => {
    if (selected.size === 0) return textSelected
    if (textSelected.size === 0) return selected
    return new Set([...selected, ...textSelected])
  }, [selected, textSelected])

  const currentSelectedIndexes = useCallback((): ReadonlySet<number> => {
    if (selectedRef.current.size === 0) return textSelectedRef.current
    if (textSelectedRef.current.size === 0) return selectedRef.current
    return new Set([...selectedRef.current, ...textSelectedRef.current])
  }, [])

  const clearNativeSelection = useCallback(() => {
    const row = rowRef.current
    const selection = window.getSelection?.()
    if (!row || !selection || selection.rangeCount === 0) return
    const touchesRow = Boolean(
      (selection.anchorNode && row.contains(selection.anchorNode))
      || (selection.focusNode && row.contains(selection.focusNode)),
    )
    if (touchesRow) selection.removeAllRanges()
  }, [])

  const clearAllSelection = useCallback(() => {
    setSelectedIndexes(EMPTY_SELECTION)
    setTextSelectedIndexes(EMPTY_SELECTION)
    clearNativeSelection()
    anchorRef.current = null
  }, [clearNativeSelection, setSelectedIndexes, setTextSelectedIndexes])

  const copyIndexes = useCallback(async (indexes: ReadonlySet<number>) => {
    const items = Array.from(indexes)
      .sort((a, b) => a - b)
      .map((index) => resolvedRef.current[index])
      .filter((address): address is MailAddress => Boolean(address))
    const text = formatAddressList(items)
    const count = addressListCount(text)
    if (count === 0) return
    if (await writeClipboardText(text)) {
      toast.success(t('mail:addressesCopied', { count }))
    } else {
      toast.error(t('mail:copyAddressesFailed'))
    }
  }, [])

  const copyAll = useCallback(() => {
    void copyIndexes(new Set(resolvedAddresses.map((_, index) => index)))
  }, [copyIndexes, resolvedAddresses])

  const copySelected = useCallback(() => {
    void copyIndexes(currentSelectedIndexes())
  }, [copyIndexes, currentSelectedIndexes])

  useEffect(() => {
    const syncTextSelection = () => {
      const hits = selectedAddressIndexes(rowRef.current, window.getSelection?.() ?? null)
      if (hits.size > 0 && selectedRef.current.size > 0) setSelectedIndexes(EMPTY_SELECTION)
      setTextSelectedIndexes(hits)
    }
    document.addEventListener('selectionchange', syncTextSelection)
    return () => document.removeEventListener('selectionchange', syncTextSelection)
  }, [setSelectedIndexes, setTextSelectedIndexes])

  useEffect(() => {
    const onCopy = (event: ClipboardEvent) => {
      const row = rowRef.current
      if (!row) return
      const nativeHits = selectedAddressIndexes(row, window.getSelection?.() ?? null)
      const focusedInRow = document.activeElement instanceof Node && row.contains(document.activeElement)
      const hits = nativeHits.size > 0 ? nativeHits : focusedInRow ? selectedRef.current : EMPTY_SELECTION
      if (hits.size === 0) return
      const items = Array.from(hits)
        .sort((a, b) => a - b)
        .map((index) => resolvedRef.current[index])
        .filter((address): address is MailAddress => Boolean(address))
      const text = formatAddressList(items)
      const count = addressListCount(text)
      if (count === 0) return
      event.preventDefault()
      event.clipboardData?.setData('text/plain', text)
      toast.success(t('mail:addressesCopied', { count }))
    }
    document.addEventListener('copy', onCopy)
    return () => document.removeEventListener('copy', onCopy)
  }, [])

  const selectedCount = activeSelected.size

  useEffect(() => {
    if (selectedCount === 0) return
    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 0) return
      const target = event.target instanceof Node ? event.target : null
      const row = rowRef.current
      if (!target || !row || row.contains(target)) return
      if (target instanceof Element && target.closest('[data-slot="context-menu-content"], [data-slot="popover-content"], [role="menu"]')) return
      clearAllSelection()
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    return () => document.removeEventListener('pointerdown', onPointerDown, true)
  }, [clearAllSelection, selectedCount])

  useEffect(() => {
    if (selectedCount === 0) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229 || event.defaultPrevented) return
      if (gestureRef.current) return
      const target = event.target instanceof Element ? event.target : null
      if (target?.closest('[data-slot="context-menu-content"], [data-slot="popover-content"], [role="menu"], [role="dialog"]')) return
      event.preventDefault()
      event.stopPropagation()
      clearAllSelection()
    }
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [clearAllSelection, selectedCount])

  useEffect(() => () => {
    detachGestureRef.current?.()
    detachGestureRef.current = null
    gestureRef.current = null
  }, [])

  const toggleIndex = useCallback((index: number) => {
    const next = new Set(selectedRef.current)
    if (next.has(index)) next.delete(index)
    else next.add(index)
    anchorRef.current = index
    setSelectedIndexes(next)
  }, [setSelectedIndexes])

  const extendToIndex = useCallback((index: number) => {
    const next = new Set(selectedRef.current)
    const anchor = anchorRef.current
    if (anchor === null) {
      next.add(index)
      anchorRef.current = index
    } else {
      for (let current = Math.min(anchor, index); current <= Math.max(anchor, index); current += 1) next.add(current)
    }
    setSelectedIndexes(next)
  }, [setSelectedIndexes])

  const focusAddress = useCallback((index: number) => {
    const trigger = rowRef.current?.querySelector<HTMLElement>(`[data-reader-address-index="${index}"] [role="button"]`)
    trigger?.focus({ preventScroll: true })
  }, [])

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
    if (!gesture.applied || !sameSelection(gesture.applied, next)) {
      gesture.applied = next
      setSelectedIndexes(next)
    }
  }, [setSelectedIndexes])

  const finishGesture = useCallback((result: 'commit' | 'cancel', eventTime: number) => {
    const gesture = gestureRef.current
    if (!gesture) return
    gestureRef.current = null
    detachGestureRef.current?.()
    detachGestureRef.current = null
    const marquee = marqueeRef.current
    if (marquee) marquee.style.display = 'none'
    if (result === 'cancel') setSelectedIndexes(EMPTY_SELECTION)
    if (gesture.active && eventTime > 0) suppressClickUntil.current = eventTime + CLICK_GRACE_MS
  }, [setSelectedIndexes])

  const beginGesture = useCallback((event: ReactPointerEvent<HTMLDivElement>, additive: boolean) => {
    const area = rowRef.current
    if (!area || gestureRef.current) return
    const box = area.getBoundingClientRect()
    const chips: ChipBox[] = []
    for (const element of area.querySelectorAll<HTMLElement>('[data-reader-address-index]')) {
      const index = Number(element.dataset.readerAddressIndex)
      if (!Number.isInteger(index)) continue
      const rect = element.getBoundingClientRect()
      chips.push({ index, left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom })
    }
    const gesture: MarqueeGesture = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      area: { left: box.left, top: box.top, right: box.right, bottom: box.bottom },
      chips,
      additive,
      base: additive ? selectedRef.current : EMPTY_SELECTION,
      active: false,
      applied: null,
    }
    gestureRef.current = gesture
    suppressClickUntil.current = 0
    if (!additive) setSelectedIndexes(EMPTY_SELECTION)
    clearNativeSelection()
    area.focus({ preventScroll: true })
    const move = (native: PointerEvent) => {
      if (native.pointerId === gesture.pointerId) applyGesture(gesture, native.clientX, native.clientY)
    }
    const up = (native: PointerEvent) => {
      if (native.pointerId === gesture.pointerId) finishGesture('commit', native.timeStamp)
    }
    const cancel = (native: PointerEvent) => {
      if (native.pointerId === gesture.pointerId) finishGesture('cancel', native.timeStamp)
    }
    const key = (native: KeyboardEvent) => {
      if (native.key !== 'Escape' || native.isComposing || native.keyCode === 229) return
      native.preventDefault()
      native.stopPropagation()
      finishGesture('cancel', native.timeStamp)
    }
    const blur = () => finishGesture('cancel', 0)
    window.addEventListener('pointermove', move, true)
    window.addEventListener('pointerup', up, true)
    window.addEventListener('pointercancel', cancel, true)
    window.addEventListener('keydown', key, true)
    window.addEventListener('blur', blur)
    detachGestureRef.current = () => {
      window.removeEventListener('pointermove', move, true)
      window.removeEventListener('pointerup', up, true)
      window.removeEventListener('pointercancel', cancel, true)
      window.removeEventListener('keydown', key, true)
      window.removeEventListener('blur', blur)
    }
  }, [applyGesture, clearNativeSelection, finishGesture, setSelectedIndexes])

  const onRowPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    if (event.button !== 0 || event.isPrimary === false || event.pointerType === 'touch') return
    if (IS_MAC && event.ctrlKey && !event.metaKey) return
    const target = event.target instanceof Element ? event.target : null
    if (target?.closest('[data-reader-address-index], button, a, [role="button"], input, label')) return
    event.preventDefault()
    beginGesture(event, isSelectionModifier(event))
  }

  const onAddressPointerDownCapture = (event: ReactPointerEvent<HTMLSpanElement>, index: number) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    if (event.button !== 0 || event.isPrimary === false || event.pointerType === 'touch') return
    const toggleModifier = !event.altKey && (event.metaKey || (!IS_MAC && event.ctrlKey))
    const rangeModifier = event.shiftKey && !event.altKey
    if (!toggleModifier && !rangeModifier) return
    event.preventDefault()
    event.stopPropagation()
    clearNativeSelection()
    focusAddress(index)
    if (rangeModifier) extendToIndex(index)
    else toggleIndex(index)
    modifierHandled.current = { index, at: event.timeStamp }
  }

  const onAddressMouseDownCapture = (event: ReactMouseEvent<HTMLSpanElement>, index: number) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    const handled = modifierHandled.current
    if (event.button === 0 && handled?.index === index && event.timeStamp - handled.at < MODIFIER_CLICK_DEDUP_MS && isSelectionModifier(event)) {
      event.preventDefault()
    }
  }

  const onAddressClickCapture = (event: ReactMouseEvent<HTMLSpanElement>, index: number) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    const toggleModifier = !event.altKey && (event.metaKey || (!IS_MAC && event.ctrlKey))
    const rangeModifier = event.shiftKey && !event.altKey
    if (toggleModifier || rangeModifier) {
      event.preventDefault()
      event.stopPropagation()
      const handled = modifierHandled.current
      if (handled?.index === index && event.timeStamp - handled.at < MODIFIER_CLICK_DEDUP_MS) {
        modifierHandled.current = null
        return
      }
      modifierHandled.current = null
      clearNativeSelection()
      focusAddress(index)
      if (rangeModifier) extendToIndex(index)
      else toggleIndex(index)
      return
    }
    const row = rowRef.current
    if (event.timeStamp < suppressClickUntil.current || (row && selectedAddressIndexes(row, window.getSelection?.() ?? null).size > 0)) {
      event.preventDefault()
      event.stopPropagation()
      return
    }
    if (selectedRef.current.size > 0) setSelectedIndexes(EMPTY_SELECTION)
  }

  const onRowKeyDownCapture = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    if (event.key === 'Escape' && currentSelectedIndexes().size > 0) {
      event.preventDefault()
      event.stopPropagation()
      clearAllSelection()
      return
    }
    const target = event.target instanceof Element ? event.target : null
    if (event.key === ' ' && event.shiftKey && !event.metaKey && !event.ctrlKey && !event.altKey) {
      const item = target?.closest<HTMLElement>('[data-reader-address-index]')
      if (item && rowRef.current?.contains(item)) {
        event.preventDefault()
        event.stopPropagation()
        clearNativeSelection()
        toggleIndex(Number(item.dataset.readerAddressIndex))
        return
      }
    }
    const mod = (event.metaKey || event.ctrlKey) && !event.altKey
    if (mod && event.key.toLowerCase() === 'c' && selectedRef.current.size > 0 && textSelectedRef.current.size === 0) {
      event.preventDefault()
      event.stopPropagation()
      copySelected()
    }
  }

  const onRowBlur = (event: FocusEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    const next = event.relatedTarget as Node | null
    if (next && event.currentTarget.contains(next)) return
    if (next instanceof Element && next.closest('[data-slot="context-menu-content"], [data-slot="popover-content"], [role="menu"], [role="dialog"]')) return
    clearAllSelection()
  }

  if (addresses.length === 0) return null

  return (
    <>
      <dt className="shrink-0 text-muted-foreground">{label}</dt>
      <dd className={cn('min-w-0 text-foreground/85 select-text [overflow-wrap:anywhere]', className)}>
        <div
          ref={rowRef}
          data-slot="reader-address-row"
          role="group"
          aria-label={label}
          tabIndex={-1}
          className="relative flex min-w-0 flex-wrap items-baseline gap-x-1 gap-y-1 rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
          onPointerDown={onRowPointerDown}
          onBlur={onRowBlur}
          onKeyDownCapture={onRowKeyDownCapture}
        >
          {resolvedAddresses.map((address, index) => (
            <Fragment key={`${address.address}:${index}`}>
              <span
                data-reader-address-index={index}
                data-selected={activeSelected.has(index) || undefined}
                className="inline-flex min-w-0 max-w-full items-baseline"
                onPointerDownCapture={(event) => onAddressPointerDownCapture(event, index)}
                onMouseDownCapture={(event) => onAddressMouseDownCapture(event, index)}
                onClickCapture={(event) => onAddressClickCapture(event, index)}
              >
                <AddressBoundary client={client} address={address} resetKey={resetKey}>
                  <AddressChip
                    client={client}
                    accountId={accountId}
                    address={address}
                    originalName={addresses[index]?.name}
                    actions={actions}
                    onOpen={onOpen}
                    selectable
                    selected={activeSelected.has(index)}
                  />
                </AddressBoundary>
              </span>
              {index < resolvedAddresses.length - 1 && <span aria-hidden>{t('mail:addressSeparator')}</span>}
            </Fragment>
          ))}
          <span className="ml-auto inline-flex min-w-0 flex-wrap items-center justify-end gap-1 self-center">
            <span
              role="status"
              aria-live="polite"
              data-slot="reader-address-selection-status"
              className={selectedCount > 0 ? 'text-[11px] text-muted-foreground' : 'sr-only'}
            >
              {selectedCount > 0 ? t('mail:addressSelectionStatus', { count: selectedCount }) : ''}
            </span>
            {selectedCount > 0 && (
              <Button
                type="button"
                variant="ghost"
                size="xs"
                className="text-muted-foreground hover:text-foreground"
                aria-label={t('mail:copySelectedAddressesLabel', { count: selectedCount, label })}
                onMouseDown={(event) => event.preventDefault()}
                onClick={copySelected}
              >
                <HugeiconsIcon icon={Copy01Icon} className="size-3" aria-hidden="true" />
                <span>{t('mail:copySelectedAddresses', { count: selectedCount })}</span>
              </Button>
            )}
            <Button
              type="button"
              variant="ghost"
              size="xs"
              className="text-muted-foreground hover:text-foreground"
              aria-label={t('mail:copyAllAddressesLabel', { count: allAddressesCount, label })}
              onClick={copyAll}
            >
              <HugeiconsIcon icon={Copy01Icon} className="size-3" aria-hidden="true" />
              <span>{t('mail:copyAllAddresses', { count: allAddressesCount })}</span>
            </Button>
          </span>
          <div
            ref={marqueeRef}
            aria-hidden="true"
            data-slot="reader-address-marquee"
            style={{ display: 'none' }}
            className="pointer-events-none absolute z-10 rounded-xs border border-[var(--mail-selection-accent)] bg-[var(--mail-selection)]"
          />
        </div>
      </dd>
    </>
  )
}
