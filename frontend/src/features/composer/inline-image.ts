import { t } from '@/i18n'
import type { DraftAttachmentSummary } from '@/generated/accounts'
import { mergeAttributes, Node } from '@tiptap/core'

/** Previews stay in memory for as long as the editor is mounted; the draft's own bytes live in the core. */
type PreviewLoader = (attachmentId: string) => Promise<ArrayBuffer>

/**
 * Resolves `cid:` references in the body to displayable object URLs. The cache is keyed by attachment id, so the
 * same image shown twice (or re-rendered after an edit) is fetched once. `release` revokes every URL created.
 */
export class InlineImageController {
  private byContentId = new Map<string, string>()
  private cache = new Map<string, Promise<string | null>>()
  private urls = new Set<string>()
  private listeners = new Set<() => void>()
  private generation = 0
  private readonly onUnload = () => this.release()

  private loadPreview: PreviewLoader = () => Promise.reject(new Error('no preview loader'))

  setLoader(loadPreview: PreviewLoader) {
    this.loadPreview = loadPreview
  }

  /** Ties the cache to a mounted editor and to the window's lifetime. */
  attach() {
    window.addEventListener('pagehide', this.onUnload)
  }

  /** Called whenever the draft's attachment list changes. */
  update(attachments: readonly DraftAttachmentSummary[]) {
    const next = new Map<string, string>()
    for (const attachment of attachments) if (attachment.inline && attachment.contentId) next.set(attachment.contentId, attachment.id)
    const live = new Set(next.values())
    let changed = next.size !== this.byContentId.size
    for (const [contentId, id] of next) if (this.byContentId.get(contentId) !== id) changed = true
    this.byContentId = next
    // A removed attachment's preview is no longer reachable from the body.
    for (const [id, pending] of this.cache) {
      if (live.has(id)) continue
      this.cache.delete(id)
      void pending.then((url) => { if (url) this.revoke(url) })
    }
    if (changed) for (const listener of [...this.listeners]) listener()
  }

  has(contentId: string): boolean {
    return this.byContentId.has(contentId)
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => { this.listeners.delete(listener) }
  }

  /** An object URL for the image, or `null` when no inline attachment has that Content-ID or the preview is gone. */
  load(contentId: string): Promise<string | null> {
    const id = this.byContentId.get(contentId)
    if (!id) return Promise.resolve(null)
    const cached = this.cache.get(id)
    if (cached) return cached
    const generation = this.generation
    const pending = this.loadPreview(id).then(
      (bytes) => {
        const url = URL.createObjectURL(new Blob([bytes]))
        if (generation !== this.generation) { URL.revokeObjectURL(url); return null }
        this.urls.add(url)
        return url
      },
      (cause: unknown) => {
        // A missing attachment stays missing; other failures may succeed on the next render.
        if ((cause as { code?: unknown } | null)?.code !== 'notFound' && this.cache.get(id) === pending) this.cache.delete(id)
        return null
      },
    )
    this.cache.set(id, pending)
    return pending
  }

  /** Revokes every object URL. The controller stays usable; later loads fetch again. */
  release() {
    this.generation += 1
    for (const url of this.urls) URL.revokeObjectURL(url)
    this.urls.clear()
    this.cache.clear()
  }

  /** Unmount: revokes every URL and stops listening for window unload. */
  detach() {
    window.removeEventListener('pagehide', this.onUnload)
    this.release()
  }

  private revoke(url: string) {
    if (this.urls.delete(url)) URL.revokeObjectURL(url)
  }
}

const MAX_IMAGE_EDGE = 10_000
const MIN_RESIZE_WIDTH = 16

function dimension(value: string | null): number | null {
  const parsed = value && /^\d{1,5}$/.test(value) ? Number(value) : 0
  return parsed > 0 && parsed <= MAX_IMAGE_EDGE ? parsed : null
}

function edge(value: unknown): number | null {
  if (typeof value === 'number') return Number.isInteger(value) && value >= 1 && value <= MAX_IMAGE_EDGE ? value : null
  if (typeof value === 'string') return dimension(value)
  return null
}

/** The largest width that can still show in the image's current block, capped by the core's attribute limit. */
function maxWidthFor(element: HTMLElement): number {
  for (let parent = element.parentElement; parent; parent = parent.parentElement) {
    if (parent.clientWidth > 0) return Math.min(MAX_IMAGE_EDGE, Math.floor(parent.clientWidth))
  }
  return MAX_IMAGE_EDGE
}

function clampedSize(width: number, ratio: number, maxWidth: number, minWidth = 1) {
  const safeRatio = Number.isFinite(ratio) && ratio > 0 ? ratio : 1
  // Keep the proportional height within the same 1–10000 range the core accepts.
  const upper = Math.max(1, Math.min(maxWidth, Math.floor(MAX_IMAGE_EDGE * safeRatio)))
  const nextWidth = Math.max(Math.min(minWidth, upper), Math.min(upper, Math.round(width)))
  const nextHeight = Math.max(1, Math.min(MAX_IMAGE_EDGE, Math.round(nextWidth / safeRatio)))
  return { width: nextWidth, height: nextHeight }
}

export type InlineImageOptions = { controller: InlineImageController | null }

/**
 * An image the body references as `cid:<Content-ID>`. Any other `<img>` (remote URLs, data URIs) is not part of the
 * editing schema, so it never enters the editor; the core applies the same rule when saving.
 */
export const InlineImageNode = Node.create<InlineImageOptions>({
  name: 'inlineImage',
  group: 'inline',
  inline: true,
  atom: true,
  draggable: false,
  selectable: true,

  addOptions() {
    return { controller: null }
  },

  addAttributes() {
    return {
      cid: {
        default: '',
        parseHTML: (element) => (element.getAttribute('src') ?? '').slice('cid:'.length),
        renderHTML: (attributes) => ({ src: `cid:${String(attributes.cid)}` }),
      },
      alt: {
        default: null,
        parseHTML: (element) => element.getAttribute('alt'),
        renderHTML: (attributes) => (attributes.alt ? { alt: String(attributes.alt) } : {}),
      },
      width: {
        default: null,
        parseHTML: (element) => dimension(element.getAttribute('width')),
        renderHTML: (attributes) => (attributes.width ? { width: String(attributes.width) } : {}),
      },
      height: {
        default: null,
        parseHTML: (element) => dimension(element.getAttribute('height')),
        renderHTML: (attributes) => (attributes.height ? { height: String(attributes.height) } : {}),
      },
    }
  },

  parseHTML() {
    return [{ tag: 'img[src^="cid:"]' }]
  },

  renderHTML({ HTMLAttributes }) {
    return ['img', mergeAttributes(HTMLAttributes)]
  },

  addNodeView() {
    const controller = this.options.controller
    return ({ node, editor, getPos }) => {
      let current = node
      let token = 0
      let stopDrag: (() => void) | null = null
      const dom = document.createElement('span')
      dom.className = 'mail-inline-image'
      dom.contentEditable = 'false'

      const image = document.createElement('img')
      image.className = 'mail-inline-image-preview'
      image.draggable = false
      image.hidden = true

      const placeholder = document.createElement('span')
      placeholder.className = 'mail-inline-image-missing'
      placeholder.hidden = true
      placeholder.setAttribute('role', 'img')
      placeholder.textContent = t('composer:inlineImage.missing')
      placeholder.setAttribute('aria-label', t('composer:inlineImage.missing'))

      const resize = document.createElement('button')
      resize.type = 'button'
      resize.className = 'mail-inline-image-resize'
      resize.hidden = true
      resize.setAttribute('aria-label', t('composer:inlineImage.resize'))
      resize.title = t('composer:inlineImage.resizeHint')

      dom.append(image, placeholder, resize)

      const applyDimensions = () => {
        const width = edge(current.attrs.width)
        const height = edge(current.attrs.height)
        image.alt = String(current.attrs.alt ?? '')
        if (width) image.width = width
        else image.removeAttribute('width')
        if (height) image.height = height
        else image.removeAttribute('height')
      }

      const showMissing = () => {
        token += 1
        image.hidden = true
        image.removeAttribute('src')
        resize.hidden = true
        placeholder.hidden = false
      }
      const render = () => {
        const mine = ++token
        const cid = String(current.attrs.cid)
        if (!controller || !controller.has(cid)) { showMissing(); return }
        void controller.load(cid).then((url) => {
          if (mine !== token) return
          if (!url) { showMissing(); return }
          applyDimensions()
          image.src = url
          image.hidden = false
          placeholder.hidden = true
          resize.hidden = false
        })
      }

      const ratio = () => {
        if (image.naturalWidth > 0 && image.naturalHeight > 0) return image.naturalWidth / image.naturalHeight
        const width = edge(current.attrs.width)
        const height = edge(current.attrs.height)
        return width && height ? width / height : 1
      }

      const displayedWidth = () => {
        const rendered = image.getBoundingClientRect().width
        if (rendered > 0) return Math.max(1, Math.round(rendered))
        return edge(current.attrs.width) ?? (image.naturalWidth || 300)
      }

      const commitWidth = (width: number, minWidth = 1) => {
        if (editor.isDestroyed || !editor.isEditable) return
        const pos = getPos()
        if (pos === undefined) return
        const at = editor.state.doc.nodeAt(pos)
        if (!at || at.type.name !== 'inlineImage' || at.attrs.cid !== current.attrs.cid) return
        const next = clampedSize(width, ratio(), maxWidthFor(dom), minWidth)
        if (at.attrs.width === next.width && at.attrs.height === next.height) return
        editor.view.dispatch(editor.state.tr.setNodeMarkup(pos, undefined, { ...at.attrs, ...next }))
      }

      const onResizePointerDown = (event: PointerEvent) => {
        if (editor.isDestroyed || !editor.isEditable || image.hidden) return
        event.preventDefault()
        event.stopPropagation()
        const pointer = (event as PointerEvent & { pointerId?: number }).pointerId
        const startX = event.clientX
        const startWidth = displayedWidth()
        const minWidth = Math.min(MIN_RESIZE_WIDTH, startWidth)
        const maxWidth = maxWidthFor(dom)
        const aspect = ratio()
        let width = startWidth
        let moved = false
        const samePointer = (move: PointerEvent) => pointer === undefined || move.pointerId === undefined || move.pointerId === pointer
        const cleanup = () => {
          window.removeEventListener('pointermove', onMove)
          window.removeEventListener('pointerup', onUp)
          window.removeEventListener('pointercancel', onCancel)
          dom.classList.remove('mail-inline-image-resizing')
          document.body.classList.remove('mail-inline-image-resizing')
          if (stopDrag === cancel) stopDrag = null
        }
        const onMove = (move: PointerEvent) => {
          if (!samePointer(move)) return
          const size = clampedSize(startWidth + move.clientX - startX, aspect, maxWidth, minWidth)
          width = size.width
          moved = width !== startWidth
          image.width = size.width
          image.height = size.height
        }
        const onUp = (up: PointerEvent) => {
          if (!samePointer(up)) return
          cleanup()
          if (moved) commitWidth(width, minWidth)
          // If the commit was refused (for example the draft became read-only), restore the saved size.
          applyDimensions()
        }
        const cancel = () => {
          cleanup()
          applyDimensions()
        }
        const onCancel = (cancelEvent: PointerEvent) => {
          if (samePointer(cancelEvent)) cancel()
        }
        stopDrag = cancel
        window.addEventListener('pointermove', onMove)
        window.addEventListener('pointerup', onUp)
        window.addEventListener('pointercancel', onCancel)
        dom.classList.add('mail-inline-image-resizing')
        document.body.classList.add('mail-inline-image-resizing')
      }

      const onResizeKeyDown = (event: KeyboardEvent) => {
        if (editor.isDestroyed || !editor.isEditable || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight')) return
        event.preventDefault()
        event.stopPropagation()
        const width = displayedWidth()
        const step = event.shiftKey ? 50 : 10
        const minWidth = Math.min(MIN_RESIZE_WIDTH, width)
        commitWidth(width + (event.key === 'ArrowLeft' ? -step : step), minWidth)
      }

      resize.addEventListener('pointerdown', onResizePointerDown)
      resize.addEventListener('mousedown', (event) => { event.preventDefault(); event.stopPropagation() })
      resize.addEventListener('click', (event) => { event.preventDefault(); event.stopPropagation() })
      resize.addEventListener('keydown', onResizeKeyDown)

      render()
      const unsubscribe = controller?.subscribe(render)

      return {
        dom,
        update(next) {
          if (next.type !== current.type) return false
          const cidChanged = next.attrs.cid !== current.attrs.cid
          const dimensionsChanged = next.attrs.width !== current.attrs.width || next.attrs.height !== current.attrs.height
          const altChanged = next.attrs.alt !== current.attrs.alt
          current = next
          if (cidChanged) {
            stopDrag?.()
            render()
          }
          else if (dimensionsChanged || altChanged) applyDimensions()
          return true
        },
        selectNode() { dom.classList.add('mail-inline-image-selected', 'ProseMirror-selectednode') },
        deselectNode() { dom.classList.remove('mail-inline-image-selected', 'ProseMirror-selectednode') },
        stopEvent(event) { return event.target === resize },
        ignoreMutation: () => true,
        destroy() {
          token += 1
          stopDrag?.()
          unsubscribe?.()
        },
      }
    }
  },
})
