/**
 * Spreadsheets (Excel, WPS, Numbers) place both an HTML `<table>` and a PNG preview image
 * on the clipboard. Prefer HTML paste whenever the clipboard carries a table or structured
 * non-image content so spreadsheets paste as editable tables rather than screenshots.
 */
export function shouldPreferHtmlPaste(clipboardData: DataTransfer | null): boolean {
  const html = clipboardData?.getData('text/html')?.trim()
  if (!html) return false
  const template = document.createElement('template')
  template.innerHTML = html
  if (template.content.querySelector('table')) return true
  // Pure image copies (browser "Copy Image", screenshots) wrap only an <img> with no text.
  template.content.querySelectorAll('script,style,meta,link,img,title,noscript').forEach((el) => el.remove())
  return Boolean(template.content.textContent?.trim())
}

/**
 * Whether a paste event may carry copied OS files or clipboard file/image items,
 * while keeping rich HTML / spreadsheet tables and ordinary plain-text paste
 * completely synchronous and untouched.
 */
export function clipboardMayContainFiles(
  clipboardData: DataTransfer | null,
  checkOsClipboard: boolean,
): boolean {
  if (!clipboardData || shouldPreferHtmlPaste(clipboardData)) return false
  if ((clipboardData.files?.length ?? 0) > 0) return true
  const types = Array.from(clipboardData.types ?? [])
  if (types.includes('Files') || types.includes('text/uri-list')) return true
  if (checkOsClipboard && !clipboardData.getData('text/html') && !clipboardData.getData('text/plain')) {
    return true
  }
  return false
}
