// Clipboard API writes do not dispatch DOM copy events. Claim the next write
// when the user acts, before any code lookup, and observe native selections too.
let pendingCopy: AbortController | undefined

function cancelPendingCopy() {
  pendingCopy?.abort()
}

export function beginClipboardCopy(controller: AbortController) {
  controller.signal.throwIfAborted()
  cancelPendingCopy()
  pendingCopy = controller
  const page = globalThis.document
  page?.addEventListener('copy', cancelPendingCopy, true)
  page?.addEventListener('cut', cancelPendingCopy, true)
  function stop() {
    controller.signal.removeEventListener('abort', stop)
    if (pendingCopy !== controller) return
    pendingCopy = undefined
    page?.removeEventListener('copy', cancelPendingCopy, true)
    page?.removeEventListener('cut', cancelPendingCopy, true)
  }
  controller.signal.addEventListener('abort', stop, { once: true })
  return stop
}

/**
 * Copies plain text to the clipboard.
 *
 * The async Clipboard API is only exposed in secure contexts, so plain HTTP
 * LAN/private-network deployments fall back to a hidden textarea plus
 * `document.execCommand('copy')`. Returns whether the copy succeeded.
 */
export async function writeClipboardText(text: string): Promise<boolean> {
  const controller = new AbortController()
  const stop = beginClipboardCopy(controller)
  try {
    const clipboard = globalThis.navigator?.clipboard
    if (typeof clipboard?.writeText === 'function') {
      await clipboard.writeText(text)
      return true
    }
  } catch {
    // Some browsers expose the API but reject the write.
  } finally {
    stop()
  }
  return !controller.signal.aborted && writeClipboardTextFallback(text)
}

// Start a deferred write inside the page click for browsers that require
// transient user activation. A denied async write must never trigger a later
// DOM copy, which could overwrite a newer selection after the user left.
export async function writePushClipboard(text: Promise<string>, fromWorker: boolean) {
  let clipboard: Clipboard | undefined
  try {
    clipboard = navigator.clipboard
  } catch {
    // The text promise still needs to settle if the API is blocked.
  }
  if (fromWorker || !clipboard?.write || typeof ClipboardItem !== 'function') {
    const value = await text
    try {
      if (!clipboard?.writeText) return false
      await clipboard.writeText(value)
      return true
    } catch {
      return false
    }
  }
  const content = text.then(value => new Blob([value], { type: 'text/plain' }))
  const write = async () => clipboard.write([new ClipboardItem({ 'text/plain': content })])
  const [lookup, result] = await Promise.allSettled([content, write()])
  if (lookup.status === 'rejected') throw lookup.reason
  return result.status === 'fulfilled'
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
