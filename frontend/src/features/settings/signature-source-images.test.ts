import { describe, expect, it } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import type { SaveSignatureRequest, SignatureImage, StagedSignatureImage } from '@/generated/accounts'
import { stageSourceSignatureImages } from './signature-source-images'

const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x01, 0x02])
const jpeg = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46])
function base64(bytes: Uint8Array): string {
  let binary = ''
  for (let index = 0; index < bytes.length; index += 0x8000) binary += String.fromCharCode(...bytes.subarray(index, index + 0x8000))
  return btoa(binary)
}
const dataUri = (mediaType: string, bytes: Uint8Array) => `data:${mediaType};base64,${base64(bytes)}`

function request(bodyHtml: string, overrides: Partial<SaveSignatureRequest> = {}): SaveSignatureRequest {
  return { id: null, name: '签名', bodyHtml, editorMode: 'source', stagedImages: [], ...overrides }
}

function stagedImage(contentId: string, size: number): StagedSignatureImage {
  return { id: `id-${contentId}`, fileName: 'signature.png', mediaType: 'image/png', size, contentId, blobHash: contentId }
}

function existingImage(contentId: string, size: number): SignatureImage {
  return { id: `stored-${contentId}`, fileName: 'signature.png', mediaType: 'image/png', size, contentId }
}

describe('source signature embedded images', () => {
  it('stages a data: image and rewrites it to a cid reference', async () => {
    const client = testClient([])
    client.addSignatureImageBytes.mockResolvedValue(stagedImage('logo@signature.mailx.local', png.byteLength))
    const uri = dataUri('image/png', png)
    const saved = await stageSourceSignatureImages(client, request(`<table><tbody><tr><td><img src="${uri}" alt="Logo"></td></tr></tbody></table>`))

    expect(client.addSignatureImageBytes).toHaveBeenCalledTimes(1)
    const [fileName, bytes] = client.addSignatureImageBytes.mock.calls[0]
    expect(fileName).toBe('signature-1.png')
    expect([...(bytes as Uint8Array)]).toEqual([...png])
    expect(saved.bodyHtml).toContain('src="cid:logo@signature.mailx.local"')
    expect(saved.bodyHtml).not.toContain('data:image')
    expect(saved.stagedImages).toEqual([stagedImage('logo@signature.mailx.local', png.byteLength)])
  })

  it('uploads an identical picture only once and reuses its Content-ID', async () => {
    const client = testClient([])
    client.addSignatureImageBytes.mockResolvedValue(stagedImage('same@signature.mailx.local', jpeg.byteLength))
    const uri = dataUri('image/jpeg', jpeg)
    const saved = await stageSourceSignatureImages(client, request(`<p><img src="${uri}"><img src="${uri}"></p>`))
    expect(client.addSignatureImageBytes).toHaveBeenCalledTimes(1)
    expect(saved.bodyHtml.match(/src="cid:same@signature\.mailx\.local"/g)).toHaveLength(2)
    expect(saved.stagedImages).toHaveLength(1)
  })

  it('leaves remote pictures for the core to strip and sends visual signatures untouched', async () => {
    const client = testClient([])
    const withRemote = request('<p><img src="https://example.com/a.png"></p>')
    await expect(stageSourceSignatureImages(client, withRemote)).resolves.toBe(withRemote)
    const visual = request('<p>Plain</p>', { editorMode: 'visual' })
    await expect(stageSourceSignatureImages(client, visual)).resolves.toBe(visual)
    expect(client.addSignatureImageBytes).not.toHaveBeenCalled()
  })

  it('rejects an unsupported or malformed embedded picture before uploading anything', async () => {
    const client = testClient([])
    const svg = request(`<p><img src="${dataUri('image/svg+xml', new TextEncoder().encode('<svg/>'))}"></p>`)
    await expect(stageSourceSignatureImages(client, svg)).rejects.toMatchObject({ failure: { code: 'unsupportedImage' } })
    // A declared image whose bytes are not one of the four accepted formats.
    const fake = request('<p><img src="data:image/png;base64,AAAA"></p>')
    await expect(stageSourceSignatureImages(client, fake)).rejects.toMatchObject({ failure: { code: 'unsupportedImage' } })
    const notBase64 = request('<p><img src="data:image/png,abc"></p>')
    await expect(stageSourceSignatureImages(client, notBase64)).rejects.toMatchObject({ failure: { code: 'unsupportedImage' } })
    expect(client.addSignatureImageBytes).not.toHaveBeenCalled()
  })

  it('refuses a picture over the single-image limit', async () => {
    const client = testClient([])
    const bytes = new Uint8Array(5 * 1024 * 1024 + 1)
    bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
    const big = request(`<p><img src="${dataUri('image/png', bytes)}"></p>`)
    await expect(stageSourceSignatureImages(client, big)).rejects.toMatchObject({ failure: { code: 'attachmentTooLarge' } })
    expect(client.addSignatureImageBytes).not.toHaveBeenCalled()
  })

  it('refuses more than ten images and a total over five MiB before uploading anything', async () => {
    const client = testClient([])
    client.addSignatureImageBytes.mockResolvedValue(stagedImage('unused', 1024))
    const eleven = `<p>${Array.from({ length: 11 }, (_, index) => `<img src="${dataUri('image/png', new Uint8Array([...png, index]))}">`).join('')}</p>`
    await expect(stageSourceSignatureImages(client, request(eleven))).rejects.toMatchObject({ failure: { code: 'tooManyAttachments' } })
    expect(client.addSignatureImageBytes).not.toHaveBeenCalled()

    const threeMiB = (last: number) => {
      const bytes = new Uint8Array(3 * 1024 * 1024)
      bytes.set([...png, last])
      return dataUri('image/png', bytes)
    }
    const total = `<p><img src="${threeMiB(30)}"><img src="${threeMiB(31)}"></p>`
    await expect(stageSourceSignatureImages(client, request(total))).rejects.toMatchObject({ failure: { code: 'attachmentTooLarge' } })
    expect(client.addSignatureImageBytes).not.toHaveBeenCalled()
  })

  it('accepts a picture exactly at the five MiB limit', async () => {
    const client = testClient([])
    const bytes = new Uint8Array(5 * 1024 * 1024)
    bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
    client.addSignatureImageBytes.mockResolvedValue(stagedImage('limit@signature.mailx.local', bytes.byteLength))
    const saved = await stageSourceSignatureImages(client, request(`<p><img src="${dataUri('image/png', bytes)}"></p>`))
    expect(client.addSignatureImageBytes).toHaveBeenCalledTimes(1)
    expect(saved.bodyHtml).toContain('src="cid:limit@signature.mailx.local"')
  })

  it('counts stored pictures toward the limits before uploading', async () => {
    const client = testClient([])
    client.addSignatureImageBytes.mockResolvedValue(stagedImage('new@signature.mailx.local', png.byteLength))
    const ten = Array.from({ length: 10 }, (_, index) => existingImage(`old-${index}@signature.mailx.local`, 4))
    const withEleven = `<p>${ten.map((image) => `<img src="cid:${image.contentId}">`).join('')}<img src="${dataUri('image/png', png)}"></p>`
    await expect(stageSourceSignatureImages(client, request(withEleven), ten))
      .rejects.toMatchObject({ failure: { code: 'tooManyAttachments' } })

    const heavy = [existingImage('a@signature.mailx.local', 3 * 1024 * 1024), existingImage('b@signature.mailx.local', 3 * 1024 * 1024)]
    const withHeavy = `<p>${heavy.map((image) => `<img src="cid:${image.contentId}">`).join('')}<img src="${dataUri('image/png', png)}"></p>`
    await expect(stageSourceSignatureImages(client, request(withHeavy), heavy))
      .rejects.toMatchObject({ failure: { code: 'attachmentTooLarge' } })
    expect(client.addSignatureImageBytes).not.toHaveBeenCalled()
  })

  it('keeps stored pictures referenced by the fragment alongside a newly imported one', async () => {
    const client = testClient([])
    client.addSignatureImageBytes.mockResolvedValue(stagedImage('new@signature.mailx.local', png.byteLength))
    const stored = existingImage('stored@signature.mailx.local', 4)
    const saved = await stageSourceSignatureImages(
      client,
      request(`<p><img src="cid:${stored.contentId}"><img src="${dataUri('image/png', png)}"></p>`),
      [stored, existingImage('unused@signature.mailx.local', 4)],
    )
    expect(client.addSignatureImageBytes).toHaveBeenCalledTimes(1)
    expect(saved.stagedImages).toEqual([stagedImage('new@signature.mailx.local', png.byteLength)])
    expect(saved.bodyHtml).toContain(`src="cid:${stored.contentId}"`)
  })

  it('stages a 64-bit ftyp AVIF data: image', async () => {
    const client = testClient([])
    // ISOBMFF 64-bit ftyp box: size=1, type="ftyp", largesize=28, major="mif1", minor=0, compat="avif".
    const avif64 = new Uint8Array([
      0x00, 0x00, 0x00, 0x01, 0x66, 0x74, 0x79, 0x70,
      0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1c,
      0x6d, 0x69, 0x66, 0x31, 0x00, 0x00, 0x00, 0x00,
      0x61, 0x76, 0x69, 0x66,
    ])
    client.addSignatureImageBytes.mockResolvedValue({
      ...stagedImage('avif@signature.mailx.local', avif64.byteLength),
      fileName: 'signature-1.avif',
      mediaType: 'image/avif',
    })
    const saved = await stageSourceSignatureImages(client, request(`<p><img src="${dataUri('image/avif', avif64)}"></p>`))
    expect(client.addSignatureImageBytes).toHaveBeenCalledTimes(1)
    expect(client.addSignatureImageBytes.mock.calls[0][0]).toBe('signature-1.avif')
    expect(saved.bodyHtml).toContain('src="cid:avif@signature.mailx.local"')
  })

  it('passes a signature with no embedded pictures straight through', async () => {
    const client = testClient([])
    const unused = stagedImage('unused@signature.mailx.local', 4)
    const kept = stagedImage('kept@signature.mailx.local', 4)
    const requestWithCids = request('<p><img src="cid:kept@signature.mailx.local"></p>', { stagedImages: [unused, kept] })
    await expect(stageSourceSignatureImages(client, requestWithCids)).resolves.toBe(requestWithCids)
    expect(client.addSignatureImageBytes).not.toHaveBeenCalled()
  })
})
