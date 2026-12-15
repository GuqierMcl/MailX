import type { SaveSignatureRequest, SignatureImage } from '@/generated/accounts'
import { MailxClientError, type MailxClient } from '@/lib/mailx-client'

/** The core's limits for a signature's inline images (core/src/drafts/signatures.rs). */
const MAX_IMAGES = 10
const MAX_IMAGE_BYTES = 5 * 1024 * 1024
const EXTENSIONS: Record<string, string> = {
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/gif': 'gif',
  'image/webp': 'webp',
  'image/avif': 'avif',
  'image/bmp': 'bmp',
  'image/x-icon': 'ico',
}

function unsupportedImage(): MailxClientError {
  return new MailxClientError({ code: 'unsupportedImage', message: '无法作为内嵌图片插入，请改为添加为普通附件。', field: null })
}

function tooLarge(): MailxClientError {
  return new MailxClientError({ code: 'attachmentTooLarge', message: '内嵌图片超过大小上限。', field: null })
}

function tooMany(): MailxClientError {
  return new MailxClientError({ code: 'tooManyAttachments', message: '内嵌图片数量超过上限。', field: null })
}

/** The image formats the core accepts, recognized from their bytes, never from the data URI's name. */
function sniffImage(bytes: Uint8Array): string | null {
  const starts = (...signature: number[]) => signature.every((byte, index) => bytes[index] === byte)
  if (starts(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a)) return 'image/png'
  if (starts(0xff, 0xd8, 0xff)) return 'image/jpeg'
  if (starts(0x47, 0x49, 0x46, 0x38)) return 'image/gif'
  if (bytes.length >= 12 && starts(0x52, 0x49, 0x46, 0x46) && bytes[8] === 0x57 && bytes[9] === 0x45 && bytes[10] === 0x42 && bytes[11] === 0x50) return 'image/webp'
  if (starts(0x42, 0x4d)) return 'image/bmp'
  if (bytes.length >= 22 && bytes[0] === 0 && bytes[1] === 0 && (bytes[2] === 1 || bytes[2] === 2) && bytes[3] === 0) {
    const count = bytes[4] | (bytes[5] << 8)
    if (count >= 1 && count <= 256) return 'image/x-icon'
  }
  if (bytes.length >= 16 && bytes[4] === 0x66 && bytes[5] === 0x74 && bytes[6] === 0x79 && bytes[7] === 0x70) {
    const boxSize = ((bytes[0] << 24) | (bytes[1] << 16) | (bytes[2] << 8) | bytes[3]) >>> 0
    let payloadStart = 0
    let end = 0
    if (boxSize === 0) {
      payloadStart = 8
      end = bytes.length
    } else if (boxSize === 1) {
      if (bytes.length >= 24) {
        const hi = ((bytes[8] << 24) | (bytes[9] << 16) | (bytes[10] << 8) | bytes[11]) >>> 0
        const lo = ((bytes[12] << 24) | (bytes[13] << 16) | (bytes[14] << 8) | bytes[15]) >>> 0
        const largeSize = hi * 0x1_0000_0000 + lo
        if (largeSize >= 24) {
          payloadStart = 16
          end = Math.min(bytes.length, largeSize)
        }
      }
    } else if (boxSize >= 16) {
      payloadStart = 8
      end = Math.min(bytes.length, boxSize)
    }
    if (payloadStart > 0 && end >= payloadStart + 8) {
      const brandAt = (offset: number) => offset + 4 <= end
        ? String.fromCharCode(bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3])
        : ''
      const major = brandAt(payloadStart)
      if (major === 'avif' || major === 'avis') return 'image/avif'
      if (major === 'mif1' || major === 'msf1') {
        for (let offset = payloadStart + 8; offset + 4 <= end; offset += 4) {
          const brand = brandAt(offset)
          if (brand === 'avif' || brand === 'avis') return 'image/avif'
        }
      }
    }
  }
  return null
}

/**
 * Decodes one `data:image/…;base64,…` URI. The core only accepts staged images, so a source
 * signature's embedded picture is validated here and uploaded before the save.
 */
function decodeDataImage(uri: string): Uint8Array {
  const match = /^data:([^;,]+)((?:;[^,]*)?),(.*)$/is.exec(uri)
  if (!match) throw unsupportedImage()
  const [, declared, parameters, payload] = match
  if (!/^image\/(?:png|jpeg|gif|webp|avif|bmp|x-icon|vnd\.microsoft\.icon)$/i.test(declared.trim()) || !/;\s*base64/i.test(parameters)) throw unsupportedImage()
  const data = payload.replace(/\s+/g, '')
  if (!data || !/^[a-z0-9+/]*={0,2}$/i.test(data)) throw unsupportedImage()
  // Reject an absurd payload before allocating it. Base64 is 4 characters per 3 bytes, but the
  // final quantum may drop up to two bytes; subtracting them keeps an exactly-at-limit picture
  // from being rejected by the estimate. The exact decoded length is checked below.
  if (data.length * 3 / 4 - 2 > MAX_IMAGE_BYTES) throw tooLarge()
  let binary: string
  try {
    binary = atob(data)
  } catch {
    throw unsupportedImage()
  }
  const bytes = new Uint8Array(binary.length)
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index)
  if (bytes.byteLength > MAX_IMAGE_BYTES) throw tooLarge()
  if (!sniffImage(bytes)) throw unsupportedImage()
  return bytes
}

/**
 * Prepares a source signature for saving: every embedded `data:` image is uploaded through the
 * host's staging command and rewritten to its `cid:` Content-ID, so the core (which only accepts
 * `cid:` references) keeps it. Identical pictures are uploaded once. A remote `http(s)` picture is
 * left alone; the core strips it when saving. Uploaded bytes that this pass does not end up
 * referencing become orphans until the next startup GC, which is acceptable here.
 *
 * `existingImages` are the signature's already-stored pictures; together with `stagedImages` they
 * count toward the limits, exactly as the core counts them. Both the count and total size are
 * checked before the first upload, so a refused save leaves no orphan blobs behind.
 */
export async function stageSourceSignatureImages(
  client: MailxClient,
  request: SaveSignatureRequest,
  existingImages: SignatureImage[] = [],
): Promise<SaveSignatureRequest> {
  if (request.editorMode !== 'source') return request
  const template = document.createElement('template')
  template.innerHTML = request.bodyHtml
  const images = Array.from(template.content.querySelectorAll('img[src]'))
    .filter((image) => /^\s*data:/i.test(image.getAttribute('src') ?? ''))
  if (!images.length) return request

  // Validate every embedded picture before uploading any, so a bad one leaves no half-staged state.
  const decoded = images.map((image) => {
    const uri = (image.getAttribute('src') ?? '').trim()
    const bytes = decodeDataImage(uri)
    const payload = uri.slice(uri.indexOf(',') + 1).replace(/\s+/g, '')
    return { image, payload, bytes, mediaType: sniffImage(bytes)! }
  })
  // One upload per distinct picture, in document order.
  const unique = new Map<string, { bytes: Uint8Array; mediaType: string }>()
  for (const { payload, bytes, mediaType } of decoded) {
    if (!unique.has(payload)) unique.set(payload, { bytes, mediaType })
  }

  // The core keeps only the images the saved HTML references. Count referenced stored images plus
  // the distinct embedded ones, and refuse before uploading when either limit is already exceeded.
  const sizes = new Map<string, number>()
  for (const image of existingImages) sizes.set(image.contentId, image.size)
  for (const image of request.stagedImages ?? []) sizes.set(image.contentId, image.size)
  const referenced = new Set<string>()
  for (const image of Array.from(template.content.querySelectorAll('img[src]'))) {
    const src = (image.getAttribute('src') ?? '').trim()
    if (/^cid:/i.test(src)) referenced.add(src.slice('cid:'.length))
  }
  const keptStored = [...referenced].filter((cid) => sizes.has(cid))
  const count = keptStored.length + unique.size
  if (count > MAX_IMAGES) throw tooMany()
  const total = keptStored.reduce((sum, cid) => sum + (sizes.get(cid) ?? 0), 0)
    + [...unique.values()].reduce((sum, item) => sum + item.bytes.byteLength, 0)
  if (total > MAX_IMAGE_BYTES) throw tooLarge()

  const staged = [...(request.stagedImages ?? [])]
  const contentIds = new Map<string, string>()
  for (const [payload, { bytes, mediaType }] of unique) {
    const result = await client.addSignatureImageBytes(`signature-${contentIds.size + 1}.${EXTENSIONS[mediaType]}`, bytes)
    contentIds.set(payload, result.contentId)
    if (!staged.some((image) => image.contentId === result.contentId)) staged.push(result)
  }
  for (const { image, payload } of decoded) image.setAttribute('src', `cid:${contentIds.get(payload)!}`)

  // Mirror the core: keep only images the final HTML references.
  const finalCids = new Set<string>()
  for (const image of Array.from(template.content.querySelectorAll('img[src]'))) {
    const src = (image.getAttribute('src') ?? '').trim()
    if (/^cid:/i.test(src)) finalCids.add(src.slice('cid:'.length))
  }
  const kept = staged.filter((image) => finalCids.has(image.contentId))
  return { ...request, bodyHtml: template.innerHTML, stagedImages: kept }
}
