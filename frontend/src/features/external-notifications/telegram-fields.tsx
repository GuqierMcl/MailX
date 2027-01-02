import { useTranslation } from 'react-i18next'
import { emptySecret } from './destination'
import { SecretField, type DestinationProps } from './secret-field'

export function TelegramFields({ value, onChange, disabled }: DestinationProps<'telegram'>) {
  const { t } = useTranslation('settings')
  return <>
    <p className="text-muted-foreground">{t('externalNotifications.telegramSetup')}</p>
    <SecretField label={t('externalNotifications.chatId')} value={value.chatId} disabled={disabled}
      onChange={chatId => onChange({ ...value, chatId, token: emptySecret })} />
    <SecretField label={t('externalNotifications.botToken')} value={value.token} disabled={disabled}
      onChange={token => onChange({ ...value, token })} />
  </>
}
