import { useRef, useState, type ChangeEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ImageUploadIcon, RotateLeft01Icon } from '@hugeicons/core-free-icons'
import type { AccountIcon, AccountIconInput } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { ErrorNotice } from '@/components/error-notice'
import { cn } from '@/lib/utils'
import { PRESET_ACCOUNT_ICONS, QUICK_EMOJI_ICONS } from './account-icon-presets'

const MAX_UPLOAD_BYTES = 2 * 1024 * 1024

type PickerTab = 'preset' | 'emoji' | 'upload'

function bytesToBase64(bytes: Uint8Array): string {
  let binary = ''
  const chunk = 0x8000
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk))
  }
  return btoa(binary)
}

export function AccountIconPicker({
  icon,
  disabled = false,
  busy = false,
  onSelect,
  triggerLabel,
}: {
  icon?: AccountIcon | null
  disabled?: boolean
  busy?: boolean
  onSelect: (next: AccountIconInput | null) => Promise<void> | void
  triggerLabel?: string
}) {
  const { t } = useTranslation(['accounts'])
  const [open, setOpen] = useState(false)
  const [tab, setTab] = useState<PickerTab>(() =>
    icon?.kind === 'emoji' ? 'emoji' : icon?.kind === 'custom' ? 'upload' : 'preset',
  )
  const [emojiInput, setEmojiInput] = useState(icon?.kind === 'emoji' ? icon.value : '')
  const [error, setError] = useState<string | null>(null)
  const fileInputRef = useRef<HTMLInputElement | null>(null)

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen)
    if (nextOpen) {
      setError(null)
      setEmojiInput(icon?.kind === 'emoji' ? icon.value : '')
      setTab(icon?.kind === 'emoji' ? 'emoji' : icon?.kind === 'custom' ? 'upload' : 'preset')
    }
  }

  const commit = async (next: AccountIconInput | null, failureMessage = t('accounts:accountIconUploadFailed')) => {
    setError(null)
    try {
      await onSelect(next)
      setOpen(false)
    } catch {
      setError(failureMessage)
    }
  }

  const handleFileChange = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0]
    event.target.value = ''
    if (!file) return
    if (file.size > MAX_UPLOAD_BYTES) {
      setError(t('accounts:accountIconUploadTooLarge'))
      return
    }
    try {
      const buffer = await file.arrayBuffer()
      const dataBase64 = bytesToBase64(new Uint8Array(buffer))
      await commit({ kind: 'upload', dataBase64 })
    } catch {
      setError(t('accounts:accountIconUploadFailed'))
    }
  }

  const tabs: { id: PickerTab; label: string }[] = [
    { id: 'preset', label: t('accounts:accountIconTabPreset') },
    { id: 'emoji', label: t('accounts:accountIconTabEmoji') },
    { id: 'upload', label: t('accounts:accountIconTabUpload') },
  ]

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger
        render={
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={disabled || busy}
            className="h-7 px-2.5 text-xs"
          />
        }
      >
        {triggerLabel ?? t('accounts:accountIconChange')}
      </PopoverTrigger>
      <PopoverContent align="start" className="w-72 p-3">
        <div role="tablist" className="mb-2.5 grid grid-cols-3 gap-1 rounded-md bg-muted/70 p-0.5">
          {tabs.map((item) => (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={tab === item.id}
              onClick={() => {
                setTab(item.id)
                setError(null)
              }}
              className={cn(
                'rounded px-2 py-1 text-xs font-medium transition-colors',
                tab === item.id
                  ? 'bg-background text-foreground shadow-xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {item.label}
            </button>
          ))}
        </div>

        {tab === 'preset' && (
          <div className="grid grid-cols-8 gap-1">
            {PRESET_ACCOUNT_ICONS.map((entry) => {
              const selected = icon?.kind === 'preset' && icon.id === entry.id
              return (
                <button
                  key={entry.id}
                  type="button"
                  disabled={busy}
                  aria-label={entry.id}
                  aria-pressed={selected}
                  onClick={() => { void commit({ kind: 'preset', id: entry.id }) }}
                  className={cn(
                    'flex size-7 items-center justify-center rounded-md transition-colors hover:bg-accent hover:text-accent-foreground',
                    selected && 'bg-primary text-primary-foreground hover:bg-primary hover:text-primary-foreground',
                  )}
                >
                  <HugeiconsIcon icon={entry.icon} className="size-4" strokeWidth={1.9} />
                </button>
              )
            })}
          </div>
        )}

        {tab === 'emoji' && (
          <div className="flex flex-col gap-2.5">
            <div className="grid max-h-40 grid-cols-8 gap-1 overflow-y-auto pr-0.5">
              {QUICK_EMOJI_ICONS.map((emoji) => {
                const selected = icon?.kind === 'emoji' && icon.value === emoji
                return (
                  <button
                    key={emoji}
                    type="button"
                    disabled={busy}
                    aria-pressed={selected}
                    onClick={() => { void commit({ kind: 'emoji', value: emoji }) }}
                    className={cn(
                      'flex size-7 items-center justify-center rounded-md text-base leading-none transition-colors hover:bg-accent',
                      selected && 'bg-accent ring-1 ring-primary',
                    )}
                  >
                    {emoji}
                  </button>
                )
              })}
            </div>
            <form
              className="flex items-center gap-1.5"
              onSubmit={(event) => {
                event.preventDefault()
                event.stopPropagation()
                const value = emojiInput.trim()
                if (value) void commit({ kind: 'emoji', value }, t('accounts:accountIconEmojiInvalid'))
              }}
            >
              <Input
                value={emojiInput}
                disabled={busy}
                maxLength={16}
                placeholder={t('accounts:accountIconEmojiPlaceholder')}
                className="h-7 text-xs"
                onChange={(event) => {
                  setEmojiInput(event.target.value)
                  setError(null)
                }}
              />
              <Button
                type="submit"
                size="sm"
                variant="secondary"
                disabled={busy || !emojiInput.trim()}
                className="h-7 shrink-0 px-2.5 text-xs"
              >
                {t('accounts:accountIconEmojiApply')}
              </Button>
            </form>
          </div>
        )}

        {tab === 'upload' && (
          <div className="flex flex-col gap-2">
            <input
              ref={fileInputRef}
              type="file"
              accept="image/png,image/jpeg,image/webp,image/gif,image/bmp,image/x-icon,image/svg+xml"
              className="hidden"
              onChange={(event) => { void handleFileChange(event) }}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              className="h-8 w-full gap-1.5 text-xs"
              onClick={() => fileInputRef.current?.click()}
            >
              <HugeiconsIcon icon={ImageUploadIcon} className="size-3.5" strokeWidth={1.9} />
              {t('accounts:accountIconUploadButton')}
            </Button>
            <p className="text-[11px] leading-relaxed text-muted-foreground">
              {t('accounts:accountIconUploadHint')}
            </p>
          </div>
        )}

        {error && (
          <div className="mt-2">
            <ErrorNotice layout="inline" message={error} />
          </div>
        )}

        {icon && (
          <div className="mt-2.5 border-t border-border/60 pt-2">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={busy}
              className="h-7 w-full justify-center gap-1.5 text-xs text-muted-foreground hover:text-foreground"
              onClick={() => { void commit(null) }}
            >
              <HugeiconsIcon icon={RotateLeft01Icon} className="size-3.5" strokeWidth={1.9} />
              {t('accounts:accountIconReset')}
            </Button>
          </div>
        )}
      </PopoverContent>
    </Popover>
  )
}
