/**
 * Copies plain text to the clipboard.
 *
 * The async Clipboard API is only exposed in secure contexts, so plain HTTP
 * LAN/private-network deployments fall back to a hidden textarea plus
 * `document.execCommand('copy')`. Returns whether the copy succeeded.
 */
export async function writeClipboardText(text: string): Promise<boolean> {
  try {
    const clipboard = globalThis.navigator?.clipboard
    if (typeof clipboard?.writeText === 'function') {
      await clipboard.writeText(text)
      return true
    }
  } catch {
    // Some browsers expose the API but reject the write.
  }
  return writeClipboardTextFallback(text)
}

function writeClipboardTextFallback(text: string): boolean {
  if (typeof document === 'undefined' || !document.body || typeof document.execCommand !== 'function') return false
  const active = document.activeElement
  const input = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? active : null
  const start = input?.selectionStart
  const end = input?.selectionEnd
  const direction = input?.selectionDirection
  const selection = document.getSelection()
  const ranges = selection
    ? Array.from({ length: selection.rangeCount }, (_, i) => selection.getRangeAt(i).cloneRange())
    : []
  const backwards = selection && ranges.length === 1 && !selection.isCollapsed
    && selection.anchorNode === ranges[0].endContainer && selection.anchorOffset === ranges[0].endOffset

  const textarea = document.createElement('textarea')
  textarea.value = text
  textarea.setAttribute('readonly', '')
  textarea.style.position = 'fixed'
  textarea.style.top = '0'
  textarea.style.left = '-9999px'
  // Modal focus traps can redirect focus away from an element outside the dialog.
  const container = active?.closest('dialog, [role="dialog"], [role="alertdialog"]') ?? document.body
  try {
    container.appendChild(textarea)
    textarea.focus({ preventScroll: true })
    textarea.select()
    return document.activeElement === textarea && document.execCommand('copy')
  } catch {
    return false
  } finally {
    textarea.remove()
    if (active instanceof HTMLElement && active.isConnected) active.focus({ preventScroll: true })
    if (input?.isConnected && input.selectionStart != null && start != null && end != null) {
      input.setSelectionRange(start, end, direction ?? undefined)
    } else if (selection && backwards) {
      const range = ranges[0]
      selection.setBaseAndExtent(range.endContainer, range.endOffset, range.startContainer, range.startOffset)
    } else if (selection) {
      selection.removeAllRanges()
      for (const range of ranges) selection.addRange(range)
    }
  }
}
