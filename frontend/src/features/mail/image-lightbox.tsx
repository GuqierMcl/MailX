import { useCallback, useEffect, useEffectEvent, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft01Icon,
  ArrowRight01Icon,
  Cancel01Icon,
  Download04Icon,
  RefreshIcon,
  ZoomInIcon,
  ZoomOutIcon,
} from '@hugeicons/core-free-icons'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { Spinner } from '@/components/ui/spinner'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'

export type LightboxImageItem = {
  id: string
  label: string
  canSave?: boolean
}

const MIN_ZOOM = 0.5
const MAX_ZOOM = 3
const ZOOM_STEP = 0.25

function clampZoom(value: number): number {
  return Math.round(Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, value)) * 100) / 100
}

/**
 * In-app lightbox for validated raster images (attachments and inline body images).
 * Decodes bytes via `URL.createObjectURL(new Blob([bytes]))` under `img-src blob:`
 * and always revokes object URLs on item change or unmount.
 */
export function ImageLightbox<T extends LightboxImageItem>({
  open,
  onOpenChange,
  items,
  initialIndex = 0,
  loadBytes,
  onSaveItem,
  loadingPercent = null,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  items: T[]
  initialIndex?: number
  loadBytes: (item: T) => Promise<ArrayBuffer>
  onSaveItem?: (item: T) => void | Promise<void>
  loadingPercent?: number | null
}) {
  useTranslation()
  const safeInitial = items.length > 0 ? Math.min(Math.max(initialIndex, 0), items.length - 1) : 0
  const [index, setIndex] = useState(safeInitial)
  const [zoom, setZoom] = useState(1)
  const [saving, setSaving] = useState(false)
  const [openCount, setOpenCount] = useState(open ? 1 : 0)
  const [navCount, setNavCount] = useState(0)
  const [loaded, setLoaded] = useState<
    | { key: string; kind: 'ready'; url: string }
    | { key: string; kind: 'error'; message: string }
    | null
  >(null)

  const [prevOpen, setPrevOpen] = useState(open)
  const [prevInitial, setPrevInitial] = useState(safeInitial)
  if (open !== prevOpen || (open && safeInitial !== prevInitial)) {
    setPrevOpen(open)
    setPrevInitial(safeInitial)
    if (open) {
      setOpenCount((count) => count + 1)
      setIndex(safeInitial)
      setZoom(1)
    }
  }

  const clampedIndex = items.length > 0 ? Math.min(Math.max(index, 0), items.length - 1) : 0
  const current = open ? items[clampedIndex] ?? null : null
  const currentId = current?.id ?? null
  const requestKey = open && currentId ? `${openCount}:${navCount}:${currentId}` : null
  const state = requestKey && loaded?.key === requestKey ? loaded : { kind: 'loading' as const }

  const loadCurrentBytes = useEffectEvent(() => {
    if (!current) return Promise.reject(new Error('missing'))
    return loadBytes(current)
  })

  useEffect(() => {
    if (!requestKey) return
    let active = true
    let objectUrl: string | null = null
    void loadCurrentBytes().then(
      (bytes) => {
        if (!active) return
        objectUrl = URL.createObjectURL(new Blob([bytes]))
        setLoaded({ key: requestKey, kind: 'ready', url: objectUrl })
      },
      (cause: unknown) => {
        if (!active) return
        setLoaded({ key: requestKey, kind: 'error', message: errorText(cause) })
      },
    )
    return () => {
      active = false
      if (objectUrl) URL.revokeObjectURL(objectUrl)
    }
  }, [requestKey])

  const hasMultiple = items.length > 1
  const goPrev = useCallback(() => {
    if (items.length <= 1) return
    setZoom(1)
    setNavCount((count) => count + 1)
    setIndex((curr) => (curr - 1 + items.length) % items.length)
  }, [items.length])

  const goNext = useCallback(() => {
    if (items.length <= 1) return
    setZoom(1)
    setNavCount((count) => count + 1)
    setIndex((curr) => (curr + 1) % items.length)
  }, [items.length])

  useEffect(() => {
    if (!open) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey) return
      if (event.key === 'ArrowLeft') {
        event.preventDefault()
        goPrev()
      } else if (event.key === 'ArrowRight') {
        event.preventDefault()
        goNext()
      } else if (event.key === '+' || event.key === '=') {
        event.preventDefault()
        setZoom((z) => clampZoom(z + ZOOM_STEP))
      } else if (event.key === '-') {
        event.preventDefault()
        setZoom((z) => clampZoom(z - ZOOM_STEP))
      } else if (event.key === '0') {
        event.preventDefault()
        setZoom(1)
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [open, goPrev, goNext])

  const handleSave = async () => {
    if (!current || !onSaveItem || saving) return
    setSaving(true)
    try {
      await onSaveItem(current)
    } finally {
      setSaving(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="flex h-[min(86vh,780px)] w-[min(92vw,1040px)] max-w-none flex-col gap-0 overflow-hidden bg-background/95 p-0 backdrop-blur-md sm:max-w-none"
      >
        <DialogTitle className="sr-only">
          {current?.label || t('mail:imagePreviewTitle')}
        </DialogTitle>

        {/* Quiet top control bar */}
        <div className="flex h-12 shrink-0 items-center justify-between gap-3 px-4">
          <div className="flex min-w-0 items-center gap-2 text-sm">
            <span className={cn('truncate font-medium', current?.label && 'select-text')} title={current?.label}>
              {current?.label || t('mail:imagePreviewTitle')}
            </span>
            {hasMultiple && (
              <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                {clampedIndex + 1} / {items.length}
              </span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t('mail:zoomOut')}
              title={t('mail:zoomOut')}
              disabled={zoom <= MIN_ZOOM}
              onClick={() => setZoom((z) => clampZoom(z - ZOOM_STEP))}
            >
              <HugeiconsIcon icon={ZoomOutIcon} className="size-4" />
            </Button>
            <button
              type="button"
              aria-label={t('mail:resetZoom')}
              title={t('mail:resetZoom')}
              onClick={() => setZoom(1)}
              className="min-w-11 rounded-md px-1.5 py-1 text-center text-xs text-muted-foreground tabular-nums transition-colors hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
            >
              {Math.round(zoom * 100)}%
            </button>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t('mail:zoomIn')}
              title={t('mail:zoomIn')}
              disabled={zoom >= MAX_ZOOM}
              onClick={() => setZoom((z) => clampZoom(z + ZOOM_STEP))}
            >
              <HugeiconsIcon icon={ZoomInIcon} className="size-4" />
            </Button>
            {zoom !== 1 && (
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t('mail:resetZoom')}
                title={t('mail:resetZoom')}
                onClick={() => setZoom(1)}
              >
                <HugeiconsIcon icon={RefreshIcon} className="size-3.5" />
              </Button>
            )}
            {current?.canSave && onSaveItem && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="ml-1 h-7 gap-1.5 px-2.5 text-xs"
                disabled={saving}
                onClick={() => void handleSave()}
              >
                <HugeiconsIcon icon={Download04Icon} className="size-3.5" />
                <span>{t('mail:save')}</span>
              </Button>
            )}
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="ml-1"
              aria-label={t('mail:closeImagePreview')}
              title={t('mail:closeImagePreview')}
              onClick={() => onOpenChange(false)}
            >
              <HugeiconsIcon icon={Cancel01Icon} className="size-4" />
            </Button>
          </div>
        </div>

        {/* Viewport stage */}
        <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-auto bg-muted/30 p-6">
          {hasMultiple && (
            <>
              <Button
                type="button"
                variant="secondary"
                size="icon"
                aria-label={t('mail:previousImage')}
                title={t('mail:previousImage')}
                onClick={goPrev}
                className="absolute left-3 z-10 size-9 rounded-full shadow-sm"
              >
                <HugeiconsIcon icon={ArrowLeft01Icon} className="size-4" />
              </Button>
              <Button
                type="button"
                variant="secondary"
                size="icon"
                aria-label={t('mail:nextImage')}
                title={t('mail:nextImage')}
                onClick={goNext}
                className="absolute right-3 z-10 size-9 rounded-full shadow-sm"
              >
                <HugeiconsIcon icon={ArrowRight01Icon} className="size-4" />
              </Button>
            </>
          )}

          {state.kind === 'loading' ? (
            <div role="status" aria-label={t('mail:loadingImage')} className="flex flex-col items-center justify-center gap-2">
              <Spinner className="size-6 text-muted-foreground" />
              {loadingPercent != null && (
                <span className="text-xs text-muted-foreground tabular-nums select-none">{loadingPercent}%</span>
              )}
            </div>
          ) : state.kind === 'error' ? (
            <ErrorNotice layout="centered" message={t('mail:imageLoadFailed')} detail={state.message} />
          ) : (
            <img
              src={state.url}
              alt={current?.label || t('mail:imagePreviewTitle')}
              onDoubleClick={() => setZoom((z) => (z === 1 ? 2 : 1))}
              onError={() => {
                if (requestKey) {
                  setLoaded({ key: requestKey, kind: 'error', message: t('mail:unsupportedImageFormat') })
                }
              }}
              style={zoom === 1 ? undefined : { transform: `scale(${zoom})`, transformOrigin: 'center center' }}
              className={cn(
                'max-h-full max-w-full rounded-md object-contain shadow-sm transition-transform duration-150 select-none',
                zoom === 1 ? 'cursor-zoom-in' : 'cursor-zoom-out',
              )}
            />
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
