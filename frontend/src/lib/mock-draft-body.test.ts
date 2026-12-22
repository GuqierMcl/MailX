import { describe, expect, it } from 'vitest'
import { MAIL_COLORS, MAIL_FONT_SIZES, MAIL_FONTS, MAIL_HIGHLIGHTS } from '@/features/composer/mail-body-format'
import { mockDraftBody } from './mock-draft-body'

describe('mock draft rich formatting', () => {
  it('retains headings, per-paragraph alignment, and nested palette marks without CSS', () => {
    const html = '<h1 data-align="center">Title</h1><h2 data-align="right">Subtitle</h2><h3>Third</h3><p data-align="center"><span data-color="red"><mark data-highlight="yellow"><strong>Colored</strong></mark></span></p>'
    const body = mockDraftBody(html)
    expect(body.bodyHtml).toBe(html)
    expect(body.bodyText).toBe('Title\nSubtitle\nThird\nColored')
    expect(body.bodyHtml).not.toContain('style=')
  })

  it('supports every fixed palette name and does not add formatting to plain text', () => {
    for (const { name } of MAIL_COLORS) {
      const html = `<p><span data-color="${name}">Text</span></p>`
      expect(mockDraftBody(html)).toEqual({ bodyHtml: html, bodyText: 'Text' })
    }
    for (const { name } of MAIL_HIGHLIGHTS) {
      const html = `<p><mark data-highlight="${name}">Text</mark></p>`
      expect(mockDraftBody(html)).toEqual({ bodyHtml: html, bodyText: 'Text' })
    }
    for (const { name } of MAIL_FONTS) {
      const html = `<p><span data-font="${name}">Text</span></p>`
      expect(mockDraftBody(html)).toEqual({ bodyHtml: html, bodyText: 'Text' })
    }
    for (const { name } of MAIL_FONT_SIZES) {
      const html = `<p><span data-size="${name}">Text</span></p>`
      expect(mockDraftBody(html)).toEqual({ bodyHtml: html, bodyText: 'Text' })
    }
    expect(mockDraftBody('<p><span data-font="comic" data-size="99">Drop</span><span data-font="serif" data-size="20">Keep</span></p>'))
      .toEqual({ bodyHtml: '<p>Drop<span data-font="serif" data-size="20">Keep</span></p>', bodyText: 'DropKeep' })
    expect(mockDraftBody('<p>Run <code class="lang-sh" style="color:red">test</code></p><hr class="bad"><pre class="lang-js"><code>a\nb</code></pre>'))
      .toEqual({ bodyHtml: '<p>Run <code>test</code></p><hr><pre><code>a\nb</code></pre>', bodyText: 'Run test\n---\na\nb' })
  })

  it('keeps the controlled style of a horizontal rule and drops everything else', () => {
    const body = mockDraftBody('<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px" data-align="center" style="width:1px"><hr data-rule-color="red" data-rule-width="9000px" data-rule-height="0px"><p>a</p>')
    expect(body.bodyHtml).toBe('<hr data-align="center" data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px"><hr><p>a</p>')
    expect(body.bodyText).toBe('---\n---\na')
  })

  it('unwraps invalid color and highlight marks and strips mis-scoped or arbitrary attributes', () => {
    const body = mockDraftBody('<h1 data-align="left" style="text-align:center" onclick="bad()">A</h1><h2 data-align="justify" data-color="red">B</h2><p data-align="RIGHT"><span data-color="#dc2626">C</span><mark data-highlight="orange">D</mark><span class="red">E</span><mark>F</mark></p><span data-color="blue" data-align="right" data-highlight="yellow" style="color:red">G</span><mark data-highlight="gray" data-color="blue" id="x">H</mark>')
    expect(body.bodyHtml).toBe('<h1>A</h1><h2>B</h2><p>CDEF</p><span data-color="blue">G</span><mark data-highlight="gray">H</mark>')
    expect(body.bodyText).toBe('A\nB\nCDEF\nGH')
  })

  it('keeps the strict tag and URL boundary while permitting safe links and ordered starts', () => {
    const body = mockDraftBody('<script>secret</script><svg><text>foreign</text></svg><p><img src="https://tracker.invalid"><a href="javascript:bad()">bad</a><a href="https://">broken</a><a href=" https://example.com ">safe</a><a href="mailto:">empty</a></p><ol start="-2" data-align="center"><li><p data-align="right">Item</p></li></ol>')
    expect(body.bodyHtml).toBe('<p><a>bad</a><a>broken</a><a href="https://example.com">safe</a><a>empty</a></p><ol start="-2"><li><p data-align="right">Item</p></li></ol>')
    expect(body.bodyText).toContain('safe <https://example.com>')
    expect(body.bodyText).toContain('-2. Item')
    expect(body.bodyHtml).not.toMatch(/secret|foreign|tracker|javascript|style=/)
  })

  it('preserves valid block data-indent on paragraphs and headings while stripping invalid and list-nested values', () => {
    const body = mockDraftBody('<p data-indent="1">One</p><h2 data-align="center" data-indent="6">Head</h2><p data-indent="0">Zero</p><p data-indent="7">Seven</p><p data-indent="2em">Unit</p><ul><li><p data-indent="2">List</p></li></ul>')
    expect(body.bodyHtml).toBe('<p data-indent="1">One</p><h2 data-align="center" data-indent="6">Head</h2><p>Zero</p><p>Seven</p><p>Unit</p><ul><li><p>List</p></li></ul>')
    expect(body.bodyText).toBe('One\nHead\nZero\nSeven\nUnit\n- List')
  })

  it('retains composer data tables with controlled attributes and derives row-wise plain text', () => {
    const html = '<table><tbody><tr><th data-colwidth="120" data-bg="blue"><p>列一</p></th><th colspan="2" data-colwidth="100,150"><p>列二</p></th></tr><tr><td><p>甲</p></td><td><p>乙</p></td><td><p>丙</p></td></tr></tbody></table>'
    const body = mockDraftBody(html)
    expect(body.bodyHtml).toBe(html)
    expect(body.bodyText).toBe('列一 列二\n甲 乙 丙')
  })
})

describe('mock signature blocks', () => {
  const sourceId = '5c0b0a54-4b0a-4f0b-9a9e-5c1a2b3c4d5e'

  it('keeps a source signature’s tables, layout and controlled styles through the preview sanitizer', () => {
    const block = `<div data-mailx-signature="${sourceId}" data-mailx-signature-mode="source"><div style="text-align:center"><table border="1" cellpadding="4" width="100%"><tbody><tr><td style="color:#2563eb;font-family:Inter" colspan="2" valign="middle"><font color="red" face="Arial">你好</font></td><td style="position:absolute;overflow:hidden" onclick="bad()" class="cell"><span data-mailx-var="myName">林薇</span><img src="https://tracker.invalid/a.png"><img src="cid:logo@x.test" alt="Logo" width="60"></td></tr></tbody></table></div></div>`
    const body = mockDraftBody(`<p>Hi</p>${block}<p>After</p>`)
    expect(body.bodyHtml).toContain(`<div data-mailx-signature="${sourceId}" data-mailx-signature-mode="source">`)
    expect(body.bodyHtml).toContain('<table border="1" cellpadding="4" width="100%">')
    expect(body.bodyHtml).toContain('<td style="color:#2563eb;font-family:Inter" colspan="2" valign="middle">')
    expect(body.bodyHtml).toContain('<font color="red" face="Arial">你好</font>')
    expect(body.bodyHtml).toContain('<div style="text-align:center">')
    expect(body.bodyHtml).toContain('<img src="cid:logo@x.test" alt="Logo" width="60">')
    // Active and unknown content never survives: no handler, class, variable chip, positioning,
    // overflow or remote picture.
    expect(body.bodyHtml).not.toMatch(/onclick|class=|data-mailx-var|position|overflow|tracker/)
    expect(body.bodyHtml).toContain('</table></div></div><p>After</p>')
    expect(body.bodyText).toContain('你好')
    expect(body.bodyText).toContain('After')
  })

  it('mirrors the core’s source-signature style rules', () => {
    const body = mockDraftBody(`<div data-mailx-signature="${sourceId}" data-mailx-signature-mode="source"><p style="unicode-bidi:bidi-override;direction:foo;margin-top:-3000px;color:red !important;letter-spacing:-0.2px">x</p><hr style="height:1px;width:210px;background-color:rgb(181, 196, 223)"></div>`)
    expect(body.bodyHtml).toContain('color:red')
    expect(body.bodyHtml).toContain('letter-spacing:-0.2px')
    expect(body.bodyHtml).toContain('<hr style="height:1px;width:210px;background-color:rgb(181, 196, 223)">')
    expect(body.bodyHtml).not.toContain('unicode-bidi')
    expect(body.bodyHtml).not.toContain('direction:foo')
    expect(body.bodyHtml).not.toContain('margin-top')
    expect(body.bodyHtml).not.toContain('!important')
  })

  it('keeps the strict composer profile for a visual signature block', () => {
    const body = mockDraftBody(`<div data-mailx-signature="${sourceId}" data-mailx-signature-mode="visual"><p style="color:red" onclick="bad()">Plain</p><table><tbody><tr><td>Cell</td></tr></tbody></table></div>`)
    expect(body.bodyHtml).toBe(`<div data-mailx-signature="${sourceId}" data-mailx-signature-mode="visual"><p>Plain</p>Cell</div>`)
  })

  it('treats an empty signature id as an ordinary div, without the signature profile', () => {
    const body = mockDraftBody('<div data-mailx-signature=""><p style="color:red">Plain</p><table><tbody><tr><td>Cell</td></tr></tbody></table></div>')
    expect(body.bodyHtml).toBe('<p>Plain</p>Cell')
    expect(body.bodyHtml).not.toContain('data-mailx-signature')
  })
})
