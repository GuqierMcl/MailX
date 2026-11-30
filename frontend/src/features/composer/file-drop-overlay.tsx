import { createPortal } from 'react-dom'
import { HugeiconsIcon } from '@hugeicons/react'
import { Attachment01Icon, Image01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { FileDropPreview } from './use-file-drop'

/**
 * Shows what releasing an OS file drag would do: the whole composer dims under "松开以添加附件", or a caret marks
 * where the images go in the body. It never takes pointer events; the drag belongs to the OS.
 */
export function FileDropOverlay({ preview }: { preview: FileDropPreview | null }) {
  if (!preview) return null
  if (preview.kind === 'attachment') {
    return (
      <div data-slot="file-drop-overlay" aria-hidden="true"
        className="pointer-events-none absolute inset-1 z-30 flex animate-in items-center justify-center rounded-xl bg-background/80 duration-100 fade-in-0 motion-reduce:animate-none">
        <span className="flex items-center gap-2 rounded-full bg-muted px-4 py-2 text-sm">
          <HugeiconsIcon icon={Attachment01Icon} className="size-4" />
          {t('composer:attachment.dropHere')}
        </span>
      </div>
    )
  }
  const { left, top, height } = preview.caret
  // The caret is in viewport pixels; a transformed ancestor (the inline composer fades in) would shift `fixed`.
  return createPortal(
    <div data-slot="file-drop-caret" aria-hidden="true" className="pointer-events-none fixed z-50" style={{ left, top }}>
      <div className="w-0.5 rounded-full bg-primary" style={{ height }} />
      <span className="absolute top-full left-0 mt-1 flex items-center gap-1.5 whitespace-nowrap rounded-full bg-primary px-2.5 py-1 text-xs text-primary-foreground shadow-sm">
        <HugeiconsIcon icon={Image01Icon} className="size-3.5" />
        {t('composer:attachment.dropInline')}
      </span>
    </div>,
    document.body,
  )
}
