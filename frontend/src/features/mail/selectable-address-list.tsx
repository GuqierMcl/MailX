import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { MailAddress } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { formatAddressList } from '@/features/composer/address-parse'
import { t } from '@/i18n'
import { writeClipboardText } from '@/lib/clipboard'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { AddressBoundary, AddressChip, type AddressActions } from './address-popover'

const EMPTY_SELECTION: ReadonlySet<number> = new Set()

type ScopeSelection = {
  /** Indexes selected inside the current row. */
  rowIndexes: ReadonlySet<number>
  /** All selected addresses across sibling address rows in the enclosing details `<dl>`, in DOM order. */
  scopeAddresses: readonly { address: string }[]
  /** True for the first hit address row in `<dl>`, which owns the `copy` handler and `sr-only` status count. */
  isPrimaryHitRow: boolean
}

const EMPTY_SCOPE_SELECTION: ScopeSelection = {
  rowIndexes: EMPTY_SELECTION,
  scopeAddresses: [],
  isPrimaryHitRow: false,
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

function rangeTouchesNonAddressDetail(range: Range, scope: Element): boolean {
  for (const dd of scope.querySelectorAll('dd')) {
    if (dd.querySelector('[data-slot="reader-address-row"]')) continue
    const selectableNodes = dd.classList.contains('select-text')
      ? [dd]
      : Array.from(dd.querySelectorAll('.select-text'))
    if (selectableNodes.some((node) => rangeTouchesNode(range, node))) return true
  }
  return false
}

/**
 * Inspects the active document selection relative to the enclosing expanded
 * header `<dl>`. Supports single-row selections (even when the drag slightly
 * overshoots onto `<dd>` / `<dt>` / `<dl>`) as well as cross-row drags across
 * To / Cc / Reply-To, while leaving selections that touch non-address detail
 * fields or content outside `<dl>` to native browser copy.
 */
function readScopeSelection(row: HTMLElement | null, selection: Selection | null): ScopeSelection {
  if (!row || !selection || selection.isCollapsed || selection.rangeCount === 0) return EMPTY_SCOPE_SELECTION
  const scope = row.closest('dl') ?? row
  const ranges: Range[] = []
  for (let rangeIndex = 0; rangeIndex < selection.rangeCount; rangeIndex += 1) {
    const range = selection.getRangeAt(rangeIndex)
    if (!scope.contains(range.commonAncestorContainer)) return EMPTY_SCOPE_SELECTION
    if (rangeTouchesNonAddressDetail(range, scope)) return EMPTY_SCOPE_SELECTION
    ranges.push(range)
  }

  const candidateRows = scope.matches('[data-slot="reader-address-row"]')
    ? [scope as HTMLElement]
    : Array.from(scope.querySelectorAll<HTMLElement>('[data-slot="reader-address-row"]'))
  if (candidateRows.length === 0) return EMPTY_SCOPE_SELECTION

  const rowIndexes = new Set<number>()
  const scopeAddresses: { address: string }[] = []
  let primaryRow: HTMLElement | null = null

  for (const candidateRow of candidateRows) {
    const chips = candidateRow.querySelectorAll<HTMLElement>('[data-reader-address-index]')
    for (const chip of chips) {
      if (!ranges.some((range) => rangeTouchesNode(range, chip))) continue
      scopeAddresses.push({ address: chip.dataset.readerAddress ?? '' })
      if (primaryRow === null) primaryRow = candidateRow
      if (candidateRow === row) {
        const index = Number(chip.dataset.readerAddressIndex)
        if (Number.isInteger(index) && index >= 0) rowIndexes.add(index)
      }
    }
  }

  if (scopeAddresses.length === 0) return EMPTY_SCOPE_SELECTION
  return {
    rowIndexes: rowIndexes.size > 0 ? rowIndexes : EMPTY_SELECTION,
    scopeAddresses,
    isPrimaryHitRow: primaryRow === row,
  }
}

/**
 * Expanded reader header row for To / Cc / Reply-To.
 *
 * Native text selection stays available on the address text (including across
 * wrapped lines and adjacent To / Cc / Reply-To rows). Selected chips highlight,
 * the copy event turns hit addresses into a deduplicated bare comma-separated
 * list, and right-clicking a selected address offers a "Copy" item. Single
 * clicks keep opening the contact card.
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

  const [selected, setSelected] = useState<ReadonlySet<number>>(EMPTY_SELECTION)
  const [liveStatusCount, setLiveStatusCount] = useState(0)
  const selectedRef = useRef<ReadonlySet<number>>(EMPTY_SELECTION)
  const scopeAddressesRef = useRef<readonly { address: string }[]>([])
  const menuAddressesRef = useRef<readonly { address: string }[]>([])
  const rowRef = useRef<HTMLDivElement | null>(null)

  const applySelection = useCallback((next: ScopeSelection) => {
    selectedRef.current = next.rowIndexes
    scopeAddressesRef.current = next.scopeAddresses
    setSelected(next.rowIndexes)
    setLiveStatusCount(next.isPrimaryHitRow ? next.scopeAddresses.length : 0)
  }, [])

  const syncSelection = useCallback(() => {
    const row = rowRef.current
    if (row) {
      const scope = row.closest('dl') ?? row
      if (scope.querySelector('[data-slot="reader-address-row"][data-menu-open]')) return
    }
    applySelection(readScopeSelection(row, window.getSelection?.() ?? null))
  }, [applySelection])

  useEffect(() => {
    document.addEventListener('selectionchange', syncSelection)
    return () => document.removeEventListener('selectionchange', syncSelection)
  }, [syncSelection])

  const copySelection = useCallback(async () => {
    const live = readScopeSelection(rowRef.current, window.getSelection?.() ?? null)
    const items = live.scopeAddresses.length > 0
      ? live.scopeAddresses
      : menuAddressesRef.current.length > 0
        ? menuAddressesRef.current
        : scopeAddressesRef.current
    const text = formatAddressList(items)
    if (!text) return
    if (!(await writeClipboardText(text))) toast.error(t('mail:copySelectedTextFailed'))
  }, [])

  const onChipMenuOpenChange = useCallback((index: number, open: boolean) => {
    const row = rowRef.current
    if (open) {
      const live = readScopeSelection(row, window.getSelection?.() ?? null)
      const chipIsSelected = live.rowIndexes.has(index) || selectedRef.current.has(index)
      if (chipIsSelected) {
        row?.setAttribute('data-menu-open', '')
        menuAddressesRef.current = live.scopeAddresses.length > 0 ? live.scopeAddresses : scopeAddressesRef.current
      } else {
        row?.removeAttribute('data-menu-open')
        menuAddressesRef.current = []
        window.getSelection?.()?.removeAllRanges()
        document.dispatchEvent(new Event('selectionchange'))
      }
    } else {
      row?.removeAttribute('data-menu-open')
      menuAddressesRef.current = []
      document.dispatchEvent(new Event('selectionchange'))
    }
  }, [])

  useEffect(() => {
    const onCopy = (event: ClipboardEvent) => {
      const hit = readScopeSelection(rowRef.current, window.getSelection?.() ?? null)
      if (!hit.isPrimaryHitRow) return
      const text = formatAddressList(hit.scopeAddresses)
      if (!text) return
      event.preventDefault()
      event.clipboardData?.setData('text/plain', text)
    }
    document.addEventListener('copy', onCopy)
    return () => document.removeEventListener('copy', onCopy)
  }, [])

  const onAddressClickCapture = (event: ReactMouseEvent<HTMLSpanElement>) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    const selection = window.getSelection?.() ?? null
    if (!selection || selection.isCollapsed) return
    event.preventDefault()
    event.stopPropagation()
  }

  if (addresses.length === 0) return null

  return (
    <>
      <dt className="shrink-0 text-muted-foreground">{label}</dt>
      <dd className={cn('min-w-0 text-foreground/85 [overflow-wrap:anywhere]', className)}>
        <div
          ref={rowRef}
          data-slot="reader-address-row"
          role="group"
          aria-label={label}
          className="flex min-w-0 flex-wrap items-baseline gap-x-1 gap-y-1 select-text"
        >
          {resolvedAddresses.map((address, index) => (
            <span
              key={`${address.address}:${index}`}
              className="inline-flex min-w-0 max-w-full items-baseline"
            >
              <span
                data-reader-address-index={index}
                data-reader-address={address.address}
                data-selected={selected.has(index) || undefined}
                className="inline-flex min-w-0 max-w-full items-baseline"
                onClickCapture={onAddressClickCapture}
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
                    selected={selected.has(index)}
                    hasSelection={selected.has(index)}
                    onCopySelection={copySelection}
                    onMenuOpenChange={(open) => onChipMenuOpenChange(index, open)}
                  />
                </AddressBoundary>
              </span>
              {index < resolvedAddresses.length - 1 && <span aria-hidden>{t('mail:addressSeparator')}</span>}
            </span>
          ))}
          <span
            role="status"
            aria-live="polite"
            data-slot="reader-address-selection-live"
            className="sr-only"
          >
            {liveStatusCount > 0 ? t('mail:addressSelectionStatus', { count: liveStatusCount }) : ''}
          </span>
        </div>
      </dd>
    </>
  )
}
