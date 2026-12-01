import type { DraftKind } from '@/generated/accounts'

const isSignature = (node: Node | undefined) => node instanceof HTMLElement && node.matches('div[data-mailx-signature]')
const html = (nodes: Node[]) => nodes.map((node) => (node instanceof Element ? node.outerHTML : node.textContent ?? '')).join('')

/** Top-level nodes and where what the user writes ends: the first signature block, else the quote. */
function split(body: string, kind: DraftKind): { nodes: Node[]; end: number } {
  const template = document.createElement('template')
  template.innerHTML = body
  const nodes = Array.from(template.content.childNodes)
  let end = nodes.findIndex(isSignature)
  if (end < 0) {
    end = nodes.length
    if (kind === 'reply' || kind === 'replyAll') {
      const quote = nodes.map((node) => node.nodeName).lastIndexOf('BLOCKQUOTE')
      if (quote >= 0) end = quote > 0 && nodes[quote - 1].nodeName === 'P' && nodes[quote - 1].textContent?.trim() ? quote - 1 : quote
    } else if (kind === 'forward') {
      const divider = nodes.findIndex((node) => /^-{10} .+ -{10}$/.test(node.textContent?.trim() ?? ''))
      if (divider >= 0) end = divider
    }
  }
  return { nodes, end }
}

/**
 * Browser-preview approximation of the core's `replace_user_region` (core/src/drafts/body.rs). Production drafts
 * are rewritten by Rust.
 */
export function mockReplaceUserRegion(body: string, templateHtml: string | null, kind: DraftKind): string {
  const { nodes, end } = split(body, kind)
  const head = templateHtml?.trim()
    ? `${templateHtml.trim()}${end < nodes.length ? '<p></p>' : ''}`
    : `<p></p>${isSignature(nodes[end]) ? '<p></p>' : ''}`
  return head + html(nodes.slice(end))
}

/** Browser-preview approximation of the core's `user_region_html`. */
export function mockUserRegion(body: string, kind: DraftKind): string {
  const { nodes, end } = split(body, kind)
  let last = end
  while (last > 0 && nodes[last - 1].nodeName === 'P' && !nodes[last - 1].textContent?.trim() && !(nodes[last - 1] as Element).querySelector?.('img')) last -= 1
  return html(nodes.slice(0, last))
}
