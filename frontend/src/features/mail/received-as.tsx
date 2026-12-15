import { useTranslation } from 'react-i18next'
import { FailureBoundary } from '@/components/failure-boundary'
import type { EmailDetail } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'

function ReceivedAsHint({ email }: { email: EmailDetail }) {
  const { t } = useTranslation('mail')
  const address = email.receivedAs
  if (typeof address !== 'string' || !address.trim()) return null
  return <div className="break-all text-xs text-muted-foreground select-text">{t('receivedAs', { address })}</div>
}

export function ReceivedAs({ email, client }: { email: EmailDetail; client: MailxClient }) {
  return (
    <FailureBoundary area="readingPane" resetKey={email.summary.id} onFailure={reportFailureTo(client)}>
      <ReceivedAsHint email={email} />
    </FailureBoundary>
  )
}
