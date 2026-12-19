/**
 * Copies an HTML fragment through the browser's own copy command so the clipboard carries
 * both `text/html` and a plain-text flavour. The reader's context menu sends the selection's
 * sanitized markup with its payload (it lives in the body iframe); the copy command only
 * works on content in the main document, so the fragment sits in a hidden holder for the
 * length of the command.
 */
export function copySelectionHtml(html: string): boolean {
  if (!html || typeof document.execCommand !== 'function') return false
  const holder = document.createElement('div')
  holder.setAttribute('data-mailx-copy-buffer', '')
  holder.setAttribute('aria-hidden', 'true')
  holder.style.position = 'fixed'
  holder.style.left = '-10000px'
  holder.style.top = '0'
  holder.style.width = '1px'
  holder.style.height = '1px'
  holder.style.overflow = 'hidden'
  holder.innerHTML = passiveMarkup(html)
  document.body.appendChild(holder)
  const selection = window.getSelection()
  const previous = selection
    ? Array.from({ length: selection.rangeCount }, (_, index) => selection.getRangeAt(index).cloneRange())
    : []
  const range = document.createRange()
  range.selectNodeContents(holder)
  selection?.removeAllRanges()
  selection?.addRange(range)
  let copied: boolean
  try {
    copied = document.execCommand('copy')
  } catch {
    copied = false
  }
  selection?.removeAllRanges()
  for (const saved of previous) selection?.addRange(saved)
  holder.remove()
  return copied
}

/** The reader only hands over sanitized markup; drop anything active before it touches the main document. */
function passiveMarkup(html: string): string {
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('script,style,iframe,object,embed,link,meta,noscript,template').forEach((element) => element.remove())
  for (const element of Array.from(template.content.querySelectorAll('*'))) {
    for (const attribute of Array.from(element.attributes)) {
      if (attribute.name.toLowerCase().startsWith('on')) element.removeAttribute(attribute.name)
    }
  }
  return template.innerHTML
}
