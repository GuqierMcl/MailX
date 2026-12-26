import { useMemo, useState, type KeyboardEvent, type ReactElement } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, MinusSignIcon, Tag01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import type { MailTag } from '@/generated/accounts'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import { TagDot } from './tag-badge'
import { nextTagColor, TAG_COLORS, TAG_STARTER_PRESETS, tagCheckState, tagColorStyle, type TagTarget } from './tag-utils'

export type TagPickerBodyProps = {
  tags: MailTag[]
  targets: readonly TagTarget[]
  busy?: boolean
  onToggleTag: (tagId: string, attach: boolean) => Promise<void>
  onCreateAndApply: (name: string, color: string) => Promise<void>
  onClose?: () => void
}

export function TagPickerBody({
  tags,
  targets,
  busy = false,
  onToggleTag,
  onCreateAndApply,
}: TagPickerBodyProps) {
  useTranslation()
  const [query, setQuery] = useState('')
  const [pickedColor, setPickedColor] = useState<string | null>(null)
  const [activeIndex, setActiveIndex] = useState(0)
  const [pendingKey, setPendingKey] = useState<string | null>(null)

  const trimmed = query.trim()
  const lowered = trimmed.toLowerCase()
  const filtered = useMemo(
    () => (lowered ? tags.filter((tag) => tag.name.toLowerCase().includes(lowered)) : tags),
    [tags, lowered],
  )
  const exactExists = useMemo(
    () => Boolean(lowered) && tags.some((tag) => tag.name.toLowerCase() === lowered),
    [tags, lowered],
  )
  const canCreate = trimmed.length > 0 && trimmed.length <= 64 && !exactExists
  const createColor = pickedColor ?? nextTagColor(tags)
  const showStarters = tags.length === 0 && trimmed.length === 0
  const itemCount = filtered.length + (canCreate ? 1 : 0)
  const clampedActive = itemCount > 0 ? Math.min(activeIndex, itemCount - 1) : -1
  const disabled = busy || pendingKey !== null

  const runToggle = (tag: MailTag) => {
    if (disabled || targets.length === 0) return
    const state = tagCheckState(tag.id, targets)
    const attach = state !== 'checked'
    setPendingKey(tag.id)
    void onToggleTag(tag.id, attach)
      .catch(() => undefined)
      .finally(() => setPendingKey(null))
  }

  const runCreate = (name: string, color: string) => {
    if (disabled || targets.length === 0) return
    setPendingKey(`create:${name}`)
    void onCreateAndApply(name, color)
      .then(() => {
        setQuery('')
        setPickedColor(null)
      })
      .catch(() => undefined)
      .finally(() => setPendingKey(null))
  }

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'ArrowDown' && itemCount > 0) {
      event.preventDefault()
      setActiveIndex((current) => (current + 1) % itemCount)
    } else if (event.key === 'ArrowUp' && itemCount > 0) {
      event.preventDefault()
      setActiveIndex((current) => (current - 1 + itemCount) % itemCount)
    } else if (event.key === 'Enter' && itemCount > 0) {
      event.preventDefault()
      if (clampedActive >= 0 && clampedActive < filtered.length) {
        runToggle(filtered[clampedActive])
      } else if (canCreate) {
        runCreate(trimmed, createColor)
      }
    }
  }

  return (
    <div data-slot="tag-picker" className="flex w-64 flex-col gap-2">
      <Input
        autoFocus
        value={query}
        maxLength={64}
        onChange={(event) => {
          setQuery(event.target.value)
          setActiveIndex(0)
        }}
        onKeyDown={handleKeyDown}
        placeholder={t('mail:tagPickerSearchPlaceholder')}
        aria-label={t('mail:tagPickerSearchPlaceholder')}
        className="h-8 text-xs"
      />

      {showStarters && (
        <div className="flex flex-col gap-1.5 px-0.5 py-1">
          <span className="text-[11px] text-muted-foreground">{t('mail:tagStarterHint')}</span>
          <div className="flex flex-wrap gap-1.5">
            {TAG_STARTER_PRESETS.map((preset) => (
              <button
                key={preset.key}
                type="button"
                disabled={disabled}
                onClick={() => runCreate(preset.name, preset.color)}
                style={tagColorStyle(preset.color)}
                className="mail-tag-pill inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2 py-1 text-xs font-medium outline-none transition-opacity hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
              >
                <TagDot color={preset.color} className="size-1.5" />
                <span>{preset.name}</span>
              </button>
            ))}
          </div>
          <span className="text-[11px] text-muted-foreground/80">{t('mail:tagStarterCustomHint')}</span>
        </div>
      )}

      {filtered.length > 0 && (
        <ul
          role="listbox"
          aria-label={t('mail:tagsGroup')}
          className="flex max-h-56 flex-col gap-0.5 overflow-y-auto"
        >
          {filtered.map((tag, index) => {
            const state = tagCheckState(tag.id, targets)
            const active = index === clampedActive
            return (
              <li key={tag.id} role="option" aria-selected={state === 'checked'}>
                <button
                  type="button"
                  disabled={disabled}
                  onMouseEnter={() => setActiveIndex(index)}
                  onClick={() => runToggle(tag)}
                  className={cn(
                    'flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs outline-none transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent disabled:opacity-50',
                    active && 'bg-accent text-accent-foreground',
                  )}
                >
                  <span
                    aria-hidden="true"
                    data-state={state}
                    className={cn(
                      'flex size-4 shrink-0 items-center justify-center rounded-[4px] border transition-colors',
                      state === 'unchecked'
                        ? 'border-input bg-background'
                        : 'border-primary bg-primary text-primary-foreground',
                    )}
                  >
                    {state === 'checked' && <HugeiconsIcon icon={Tick02Icon} className="size-3" />}
                    {state === 'indeterminate' && <HugeiconsIcon icon={MinusSignIcon} className="size-3" />}
                  </span>
                  <TagDot color={tag.color} />
                  <span className="min-w-0 flex-1 truncate">{tag.name}</span>
                </button>
              </li>
            )
          })}
        </ul>
      )}

      {!showStarters && filtered.length === 0 && !canCreate && (
        <p className="px-2 py-2 text-center text-xs text-muted-foreground">{t('mail:tagPickerEmpty')}</p>
      )}

      {canCreate && (
        <div className="flex flex-col gap-2 border-t border-border/50 pt-2">
          <div className="flex items-center justify-between gap-1 px-1">
            {TAG_COLORS.map((preset) => {
              const selected = preset.value === createColor.toLowerCase()
              return (
                <button
                  key={preset.value}
                  type="button"
                  aria-label={preset.name}
                  title={preset.name}
                  disabled={disabled}
                  onClick={() => setPickedColor(preset.value)}
                  style={{ backgroundColor: preset.value }}
                  className={cn(
                    'flex size-4 cursor-pointer items-center justify-center rounded-full text-white outline-none transition-transform hover:scale-110 focus-visible:ring-2 focus-visible:ring-ring',
                    selected && 'ring-2 ring-foreground/60 ring-offset-1 ring-offset-popover',
                  )}
                >
                  {selected && <HugeiconsIcon icon={Tick02Icon} className="size-2.5" aria-hidden="true" />}
                </button>
              )
            })}
            <CustomColorSwatch
              value={createColor.toLowerCase()}
              checked={!TAG_COLORS.some((preset) => preset.value === createColor.toLowerCase())}
              label={t('mail:tagCustomColorLabel')}
              disabled={disabled}
              className="relative flex size-4 items-center justify-center rounded-full outline-none ring-offset-1 ring-offset-popover focus-visible:ring-2 focus-visible:ring-ring"
              onChange={(next) => setPickedColor(next.toLowerCase())}
              onCommit={(next) => setPickedColor(next.toLowerCase())}
            />
          </div>
          <button
            type="button"
            disabled={disabled}
            onMouseEnter={() => setActiveIndex(filtered.length)}
            onClick={() => runCreate(trimmed, createColor)}
            className={cn(
              'flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs font-medium outline-none transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50',
              clampedActive === filtered.length && 'bg-accent text-accent-foreground',
            )}
          >
            <HugeiconsIcon icon={Add01Icon} className="size-3.5 shrink-0" aria-hidden="true" />
            <TagDot color={createColor} />
            <span className="min-w-0 flex-1 truncate">{t('mail:tagPickerCreate', { name: trimmed })}</span>
          </button>
        </div>
      )}
    </div>
  )
}

export function TagPickerPopover({
  trigger,
  disabled = false,
  label,
  tip,
  buttonSize = 'icon',
  buttonClassName,
  tags,
  targets,
  busy,
  onToggleTag,
  onCreateAndApply,
  align = 'end',
  open: controlledOpen,
  onOpenChange: controlledOnOpenChange,
}: TagPickerBodyProps & {
  trigger?: ReactElement
  disabled?: boolean
  label?: string
  tip?: string
  buttonSize?: 'icon' | 'icon-sm' | 'icon-xs'
  buttonClassName?: string
  align?: 'start' | 'center' | 'end'
  open?: boolean
  onOpenChange?: (open: boolean) => void
}) {
  useTranslation()
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false)
  const open = controlledOpen ?? uncontrolledOpen
  const setOpen = (next: boolean) => {
    if (disabled && next) return
    if (controlledOpen === undefined) setUncontrolledOpen(next)
    controlledOnOpenChange?.(next)
  }
  const accessibleLabel = label ?? t('mail:tagsAction')
  const tooltipText = tip ?? accessibleLabel
  const hasAnyTag = targets.some((target) => (target.tagIds?.length ?? 0) > 0)

  return (
    <Popover open={open && !disabled} onOpenChange={setOpen}>
      {trigger ? (
        <PopoverTrigger render={trigger} />
      ) : (
        <Tooltip key={disabled ? 'disabled' : hasAnyTag ? 'tagged' : 'untagged'}>
          {disabled ? (
            <TooltipTrigger render={<span tabIndex={0} className="inline-flex rounded-md focus-visible:ring-3 focus-visible:ring-ring/50 focus-visible:outline-none" />}>
              <Button
                type="button"
                variant="ghost"
                size={buttonSize}
                disabled
                aria-label={accessibleLabel}
                className={buttonClassName}
                onClick={(event) => event.stopPropagation()}
              >
                <HugeiconsIcon icon={Tag01Icon} />
              </Button>
            </TooltipTrigger>
          ) : (
            <TooltipTrigger
              render={(
                <PopoverTrigger
                  render={(
                    <Button
                      type="button"
                      variant="ghost"
                      size={buttonSize}
                      aria-label={accessibleLabel}
                      className={cn(hasAnyTag && 'text-primary hover:text-primary', buttonClassName)}
                      onClick={(event) => event.stopPropagation()}
                    />
                  )}
                />
              )}
            >
              <HugeiconsIcon icon={Tag01Icon} />
            </TooltipTrigger>
          )}
          <TooltipContent>{tooltipText}</TooltipContent>
        </Tooltip>
      )}
      <PopoverContent align={align} className="w-auto p-2.5">
        {open && !disabled && (
          <TagPickerBody
            tags={tags}
            targets={targets}
            busy={busy}
            onToggleTag={onToggleTag}
            onCreateAndApply={onCreateAndApply}
            onClose={() => setOpen(false)}
          />
        )}
      </PopoverContent>
    </Popover>
  )
}

export function TagPickerDialog({
  open,
  onOpenChange,
  title,
  tags,
  targets,
  busy,
  onToggleTag,
  onCreateAndApply,
}: TagPickerBodyProps & {
  open: boolean
  onOpenChange: (open: boolean) => void
  title?: string
}) {
  useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="w-auto max-w-xs p-4">
        <DialogHeader>
          <DialogTitle className="text-sm">{title ?? t('mail:tagsAction')}</DialogTitle>
          <DialogDescription className="sr-only">{t('mail:tagPickerSearchPlaceholder')}</DialogDescription>
        </DialogHeader>
        {open && (
          <TagPickerBody
            tags={tags}
            targets={targets}
            busy={busy}
            onToggleTag={onToggleTag}
            onCreateAndApply={onCreateAndApply}
            onClose={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}
