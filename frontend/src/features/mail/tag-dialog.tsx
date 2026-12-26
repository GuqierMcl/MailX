import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Tick02Icon } from '@hugeicons/core-free-icons'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'
import { TAG_COLORS } from './tag-utils'

export function TagDialog({
  open,
  title,
  description,
  initialName = '',
  initialColor = TAG_COLORS[0].value,
  submitLabel,
  onClose,
  onSubmit,
}: {
  open: boolean
  title: string
  description?: string
  initialName?: string
  initialColor?: string
  submitLabel: string
  onClose: () => void
  onSubmit: (values: { name: string; color: string }) => Promise<void>
}) {
  useTranslation()
  const [name, setName] = useState(initialName)
  const [color, setColor] = useState(initialColor)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const normalizedColor = color.toLowerCase()
  const isCustomColor = !TAG_COLORS.some((preset) => preset.value === normalizedColor)

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault()
    const trimmed = name.trim()
    if (!trimmed || busy) return
    setBusy(true)
    setError(null)
    void onSubmit({ name: trimmed, color })
      .then(() => onClose())
      .catch((cause) => setError(errorText(cause)))
      .finally(() => setBusy(false))
  }

  return (
    <Dialog open={open} onOpenChange={(next) => !next && !busy && onClose()}>
      <DialogContent className="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          {description && <DialogDescription>{description}</DialogDescription>}
        </DialogHeader>
        <form onSubmit={handleSubmit} className="flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <Input
              autoFocus
              maxLength={64}
              value={name}
              onChange={(event) => {
                setName(event.target.value)
                if (error) setError(null)
              }}
              placeholder={t('mail:tagNamePlaceholder')}
              aria-label={t('mail:tagNamePlaceholder')}
              aria-invalid={error ? true : undefined}
              disabled={busy}
            />
            {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
          </div>
          <div className="flex flex-col gap-2">
            <span className="text-xs text-muted-foreground">{t('mail:tagColorLabel')}</span>
            <div className="flex flex-wrap items-center gap-2" role="radiogroup" aria-label={t('mail:tagColorLabel')}>
              {TAG_COLORS.map((preset) => {
                const selected = preset.value === normalizedColor
                return (
                  <button
                    key={preset.value}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    aria-label={preset.name}
                    title={preset.name}
                    disabled={busy}
                    onClick={() => setColor(preset.value)}
                    style={{ backgroundColor: preset.value }}
                    className={cn(
                      'flex size-6 items-center justify-center rounded-full text-white outline-none transition-transform hover:scale-105 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2',
                      selected && 'ring-2 ring-foreground/60 ring-offset-2 ring-offset-background',
                    )}
                  >
                    {selected && <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />}
                  </button>
                )
              })}
              <span className="h-4 w-px bg-border" aria-hidden="true" />
              <CustomColorSwatch
                value={normalizedColor}
                checked={isCustomColor}
                label={t('mail:tagCustomColorLabel')}
                disabled={busy}
                className="relative flex size-6 items-center justify-center rounded-full outline-none ring-offset-2 ring-offset-background transition-shadow focus-visible:ring-2 focus-visible:ring-ring"
                onChange={(next) => setColor(next.toLowerCase())}
                onCommit={(next) => setColor(next.toLowerCase())}
              />
            </div>
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t('mail:cancel')}
            </Button>
            <Button type="submit" disabled={busy || !name.trim()}>
              {submitLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
