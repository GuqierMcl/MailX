import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import type { Account } from '@/generated/accounts'
import type { MailBackupClient } from '@/lib/mail-backup'
import { BackupEditor } from './editor'
import type { MailxClient } from '@/lib/mailx-client'
import { Progress } from './progress'

function address(account: Account) {
  if ('ews' in account) return [account.ews.url, account.ews.username].join(' · ')
  const config = 'pop3' in account ? account.pop3 : 'imap' in account ? account.imap : null
  return config ? [config.host + ':' + config.port, config.username].join(' · ') : account.emailAddress
}

export function ConnectionBackup({ client, previous, current, api, recovered, done }: {
  client: MailxClient; previous: Account; current: Account; api: MailBackupClient; recovered: boolean; done: () => void
}) {
  const { t } = useTranslation('mail')
  const [automatic, setAutomatic] = useState(false)
  const [id, setId] = useState<string>()
  return <section className="space-y-4 px-6 pb-5 text-sm">
    <h3 className="font-medium">{t('backup.switched')}</h3>
    {recovered && <p role="status">{t('backup.sourceLost')}</p>}
    <p className="select-text wrap-anywhere"><bdi>{previous.emailAddress}</bdi> · <bdi>{address(previous)}</bdi> → <bdi>{address(current)}</bdi></p>
    <p>{t('backup.switchHint')}</p>
    <BackupEditor key={current.mailboxSourceId} accounts={[current]} client={client} api={api} automatic={automatic} setAutomatic={setAutomatic} onStarted={(_, run) => setId(run)} later={done} />
    {id && <Progress key={id} id={id} api={api} />}
    <Button size="sm" variant="outline" onClick={done}>{t('backup.finishSetup')}</Button>
  </section>
}
