import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react'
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
 * Native text selection stays available on the address text. Selected chips
 * highlight, the copy event turns any hit addresses into a bare comma-separated
 * list, and the existing address context menu gains a "Copy" item while a
 * selection is active. Single clicks keep opening the contact card.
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

  const [selected, setSelected] = useState<ReadonlySet<number>>(EMPTY_SELECTION)
  const selectedRef = useRef<ReadonlySet<number>>(EMPTY_SELECTION)
  const rowRef = useRef<HTMLDivElement | null>(null)
  const menuOpenRef = useRef(false)
  const menuSelectionRef = useRef<ReadonlySet<number>>(EMPTY_SELECTION)

  const applySelection = useCallback((next: ReadonlySet<number>) => {
    selectedRef.current = next
    setSelected(next)
  }, [])

  const syncSelection = useCallback(() => {
    if (menuOpenRef.current) return
    applySelection(selectedAddressIndexes(rowRef.current, window.getSelection?.() ?? null))
  }, [applySelection])

  useEffect(() => {
    document.addEventListener('selectionchange', syncSelection)
    return () => document.removeEventListener('selectionchange', syncSelection)
  }, [syncSelection])

  const itemsForIndexes = useCallback((indexes: ReadonlySet<number>) => (
    Array.from(indexes)
      .sort((a, b) => a - b)
      .map((index) => resolvedRef.current[index])
      .filter((address): address is MailAddress => Boolean(address))
  ), [])

  const copySelection = useCallback(async () => {
    const live = selectedAddressIndexes(rowRef.current, window.getSelection?.() ?? null)
    const indexes = live.size > 0
      ? live
      : menuSelectionRef.current.size > 0
        ? menuSelectionRef.current
        : selectedRef.current
    const text = formatAddressList(itemsForIndexes(indexes))
    if (!text) return
    if (!(await writeClipboardText(text))) toast.error(t('mail:copySelectedTextFailed'))
  }, [itemsForIndexes])

  const onMenuOpenChange = useCallback((open: boolean) => {
    menuOpenRef.current = open
    if (open) {
      const live = selectedAddressIndexes(rowRef.current, window.getSelection?.() ?? null)
      menuSelectionRef.current = live.size > 0 ? live : selectedRef.current
    } else {
      syncSelection()
    }
  }, [syncSelection])

  useEffect(() => {
    const onCopy = (event: ClipboardEvent) => {
      const hits = selectedAddressIndexes(rowRef.current, window.getSelection?.() ?? null)
      if (hits.size === 0) return
      const text = formatAddressList(itemsForIndexes(hits))
      if (!text) return
      event.preventDefault()
      event.clipboardData?.setData('text/plain', text)
    }
    document.addEventListener('copy', onCopy)
    return () => document.removeEventListener('copy', onCopy)
  }, [itemsForIndexes])

  const onAddressClickCapture = (event: ReactMouseEvent<HTMLSpanElement>) => {
    if (!event.currentTarget.contains(event.target as Node)) return
    if (selectedAddressIndexes(rowRef.current, window.getSelection?.() ?? null).size === 0) return
    event.preventDefault()
    event.stopPropagation()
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
          className="flex min-w-0 flex-wrap items-baseline gap-x-1 gap-y-1"
        >
          {resolvedAddresses.map((address, index) => (
            <Fragment key={`${address.address}:${index}`}>
              <span
                data-reader-address-index={index}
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
                    hasSelection={selected.size > 0}
                    onCopySelection={copySelection}
                    onMenuOpenChange={onMenuOpenChange}
                  />
                </AddressBoundary>
              </span>
              {index < resolvedAddresses.length - 1 && <span aria-hidden>{t('mail:addressSeparator')}</span>}
            </Fragment>
          ))}
          <span
            role="status"
            aria-live="polite"
            data-slot="reader-address-selection-live"
            className="sr-only"
          >
            {selected.size > 0 ? t('mail:addressSelectionStatus', { count: selected.size }) : ''}
          </span>
        </div>
      </dd>
    </>
  )
}
