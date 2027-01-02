import { useId } from 'react'
import { useTranslation } from 'react-i18next'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Label } from '@/components/ui/label'
import type { NotificationKind } from '@/features/web-auth/notification-api'
import { BarkFields } from './bark-fields'
import { destinationDraft } from './destination'
import { FeishuFields, WecomFields } from './group-bot-fields'
import { NtfyFields } from './ntfy-fields'
import type { DestinationProps } from './secret-field'
import { TelegramFields } from './telegram-fields'
import { WebhookFields } from './webhook-fields'

export function DestinationFields({ value, onChange, disabled }: DestinationProps<NotificationKind>) {
  const { t } = useTranslation('settings')
  const id = useId()
  const channels: Record<NotificationKind, string> = {
    webhook: t('externalNotifications.channels.webhook'),
    feishu: t('externalNotifications.channels.feishu'),
    wecom: t('externalNotifications.channels.wecom'),
    telegram: t('externalNotifications.channels.telegram'),
    bark: t('externalNotifications.channels.bark'),
    ntfy: t('externalNotifications.channels.ntfy'),
  }
  return <>
    <div className="grid gap-1.5">
      <Label htmlFor={id}>{t('externalNotifications.channel')}</Label>
      <Select value={value.kind} items={channels} disabled={disabled} onValueChange={(next: NotificationKind | null) => {
        if (next && next !== value.kind) onChange(destinationDraft(next))
      }}>
        <SelectTrigger id={id} className="w-full" aria-label={t('externalNotifications.channel')}><SelectValue /></SelectTrigger>
        <SelectContent>{Object.entries(channels).map(([kind, label]) => <SelectItem key={kind} value={kind}>{label}</SelectItem>)}</SelectContent>
      </Select>
    </div>
    {value.kind === 'webhook' && <WebhookFields value={value} onChange={onChange} disabled={disabled} />}
    {value.kind === 'feishu' && <FeishuFields value={value} onChange={onChange} disabled={disabled} />}
    {value.kind === 'wecom' && <WecomFields value={value} onChange={onChange} disabled={disabled} />}
    {value.kind === 'telegram' && <TelegramFields value={value} onChange={onChange} disabled={disabled} />}
    {value.kind === 'bark' && <BarkFields value={value} onChange={onChange} disabled={disabled} />}
    {value.kind === 'ntfy' && <NtfyFields value={value} onChange={onChange} disabled={disabled} />}
  </>
}
