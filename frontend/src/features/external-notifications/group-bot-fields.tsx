import { useTranslation } from 'react-i18next'
import { resetCredential } from './destination'
import { SecretField, type DestinationProps } from './secret-field'

export function FeishuFields({ value, onChange, disabled }: DestinationProps<'feishu'>) {
  const { t } = useTranslation('settings')
  const { url, signingKey } = value
  return <>
    <SecretField label={t('externalNotifications.feishuUrl')} value={url} disabled={disabled}
      placeholder="https://open.feishu.cn/open-apis/bot/v2/hook/…"
      onChange={url => onChange({ ...value, url, signingKey: resetCredential(signingKey) })} />
    <SecretField label={t('externalNotifications.signingKey')} value={signingKey} disabled={disabled}
      clearLabel={t('externalNotifications.clearKey')} onChange={signingKey => onChange({ ...value, signingKey })} />
    {signingKey.action === 'replace' && url.action === 'replace' && !signingKey.value &&
      <p className="text-muted-foreground">{t('externalNotifications.changeKey')}</p>}
  </>
}

export function WecomFields({ value, onChange, disabled }: DestinationProps<'wecom'>) {
  const { t } = useTranslation('settings')
  return <SecretField label={t('externalNotifications.wecomUrl')} value={value.url} disabled={disabled}
    placeholder="https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=…" onChange={url => onChange({ ...value, url })} />
}
