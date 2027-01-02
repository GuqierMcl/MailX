import { useId } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Input } from '@/components/ui/input'
import type { SecretOp } from '@/features/web-auth/auth-api'
import type { NotificationDestination, NotificationKind } from '@/features/web-auth/notification-api'

export type DestinationProps<Kind extends NotificationKind> = {
  value: Extract<NotificationDestination, { kind: Kind }>
  onChange: (next: NotificationDestination) => void
  disabled: boolean
}

export function SecretField({ label, value, onChange, disabled, placeholder, clearLabel }: {
  label: string
  value: SecretOp
  onChange: (next: SecretOp) => void
  disabled: boolean
  placeholder?: string
  clearLabel?: string
}) {
  const id = useId()
  const { t } = useTranslation('settings')
  return <div className="grid gap-1.5">
    <Label htmlFor={id}>{label}</Label>
    <Input id={id} type="password" autoComplete="new-password" disabled={disabled} required={value.action === 'replace'}
      value={value.action === 'replace' ? value.value : ''}
      placeholder={value.action === 'keep' ? t('externalNotifications.keep') : placeholder}
      onChange={event => onChange({ action: 'replace', value: event.target.value })} />
    {clearLabel && value.action !== 'clear' && <Button type="button" variant="link" size="sm" className="justify-self-start px-0"
      disabled={disabled} onClick={() => onChange({ action: 'clear' })}>
      {clearLabel}
    </Button>}
  </div>
}
