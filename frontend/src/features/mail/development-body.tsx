import { useEffect, useEffectEvent, useRef, useState } from 'react'
import type { TranslationComparisonStyle } from '@/generated/accounts'
import { bodyAutoSizeEnabled } from '@/lib/host'
import { FALLBACK_AUTO_HEIGHT, registerBodyHeightListener } from './body-height'

// Synthetic browser-only preview. This module is eliminated from production
// and is never a fallback for desktop mail or protocol failures.
const STYLE = 'body{font:16px/1.8 sans-serif;color:#222;margin:0}main{padding:24px}aside{padding:16px;background:#f3f4f6}p{margin:0 0 12px}h1{margin-top:0}'
const ORIGINAL = {
  title: '项目进展',
  lead: '这是用于界面开发的合成邮件。',
  aside: '会议纪要与下一步安排将在本周更新。',
  paragraph: (n: number) => `第 ${n} 段：用于撑高页面的合成文字，便于检查滚动位置是否保持。`,
}
const TRANSLATED = {
  title: 'Project progress',
  lead: 'This is a synthetic message used for interface development.',
  aside: 'Meeting notes and next steps will be updated this week.',
  paragraph: (n: number) => `Paragraph ${n}: synthetic filler text that makes the page tall enough to check that the scroll position is kept.`,
}

const DEV_MEASURE_SCRIPT = `<script>(function(){function report(){var r=document.body&&document.body.firstElementChild;if(!r)return;var h=Math.ceil(Math.max(r.getBoundingClientRect().height,r.scrollHeight));window.parent.postMessage({type:'mailx:body-height',height:h,clamped:false},'*');}function focus(){window.parent.postMessage({type:'mailx:body-focus'},'*');}document.addEventListener('pointerdown',focus,true);window.addEventListener('focus',focus);window.addEventListener('load',report);if(typeof ResizeObserver==='function'){document.addEventListener('DOMContentLoaded',function(){var r=document.body&&document.body.firstElementChild;if(r)new ResizeObserver(report).observe(r);report();});}})();</script>`

const BILINGUAL_STYLE = '.mailx-tr{display:block;margin-top:4px}.mailx-tr--quote{border-left:2px solid rgba(37,99,235,0.55);padding-left:8px}.mailx-tr--dashed{text-decoration-line:underline;text-decoration-style:dashed;text-decoration-thickness:1px;text-underline-offset:4px;text-decoration-color:rgba(37,99,235,0.45)}.mailx-tr--tint{background:rgba(37,99,235,0.07);border-radius:4px;padding:3px 8px}.mailx-tr--plain{opacity:0.86}'

function sampleDocument(translated: boolean, autoHeight: boolean, bilingualStyle?: TranslationComparisonStyle) {
  const text = translated ? TRANSLATED : ORIGINAL
  const count = autoHeight ? 6 : 24
  const body = bilingualStyle
    ? `<h1>${ORIGINAL.title}<span class="mailx-tr mailx-tr--${bilingualStyle}">${TRANSLATED.title}</span></h1>`
      + `<p>${ORIGINAL.lead}<span class="mailx-tr mailx-tr--${bilingualStyle}">${TRANSLATED.lead}</span></p>`
      + `<aside>${ORIGINAL.aside}<span class="mailx-tr mailx-tr--${bilingualStyle}">${TRANSLATED.aside}</span></aside>`
      + Array.from({ length: count }, (_, index) => `<p>${ORIGINAL.paragraph(index + 1)}<span class="mailx-tr mailx-tr--${bilingualStyle}">${TRANSLATED.paragraph(index + 1)}</span></p>`).join('')
    : `<h1>${text.title}</h1><p>${text.lead}</p><aside>${text.aside}</aside>`
      + Array.from({ length: count }, (_, index) => `<p>${text.paragraph(index + 1)}</p>`).join('')
  const csp = autoHeight
    ? "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'"
    : "default-src 'none'; style-src 'unsafe-inline'"
  return `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="${csp}"><meta charset="utf-8"><style>${STYLE}${BILINGUAL_STYLE}${autoHeight ? 'html,body{overflow:hidden}' : ''}</style>${autoHeight ? DEV_MEASURE_SCRIPT : ''}</head><body><main>${body}</main></body></html>`
}

export default function DevelopmentBody({ translated = false, bilingualStyle, autoHeight = false, onHeightChange, onFocus }: {
  translated?: boolean
  bilingualStyle?: TranslationComparisonStyle
  autoHeight?: boolean
  onHeightChange?: (height: number) => void
  onFocus?: () => void
}) {
  const effectiveAutoHeight = autoHeight && bodyAutoSizeEnabled()
  const iframeRef = useRef<HTMLIFrameElement | null>(null)
  const [height, setHeight] = useState(FALLBACK_AUTO_HEIGHT)
  const notify = useEffectEvent((value: number) => { onHeightChange?.(value) })
  const notifyFocus = useEffectEvent(() => { onFocus?.() })
  useEffect(() => {
    if (!effectiveAutoHeight) return
    const source = iframeRef.current?.contentWindow
    if (!source) return
    return registerBodyHeightListener(source, {
      onHeight: ({ height: next }) => {
        setHeight(next)
        notify(next)
      },
      onFocus: () => { notifyFocus() },
    })
  }, [effectiveAutoHeight])

  return <div className={autoHeight ? 'flex flex-col gap-2' : 'flex min-h-0 flex-1 flex-col gap-2'}>
    <p className="text-xs text-muted-foreground">开发预览 · 合成 HTML 样本{translated ? '（译文）' : ''}</p>
    <iframe
      ref={iframeRef}
      title={translated ? '开发预览 HTML 正文（译文）' : '开发预览 HTML 正文'}
      sandbox={effectiveAutoHeight ? 'allow-scripts' : ''}
      referrerPolicy="no-referrer"
      scrolling={effectiveAutoHeight ? 'no' : undefined}
      style={effectiveAutoHeight ? { height: `${height}px` } : undefined}
      className={effectiveAutoHeight ? 'block w-full border-0 bg-white' : autoHeight ? 'block h-[min(65vh,520px)] w-full border-0 bg-white' : 'min-h-0 w-full flex-1 border-0 bg-white'}
      srcDoc={sampleDocument(translated, effectiveAutoHeight, bilingualStyle)}
    />
  </div>
}
