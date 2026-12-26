import { useQuery } from '@tanstack/react-query'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'

/**
 * The mail a tool step or a reply points to, from local data. A sync round refreshes it (`MAIL_AFTER_SYNC`);
 * a mail that cannot be loaded (gone, not on this device) is not retried.
 */
export function useAssistantEmail(client: MailxClient, emailId: string) {
  return useQuery({
    queryKey: mailKeys.assistantEmail(emailId),
    queryFn: () => client.getEmail(emailId),
    staleTime: 60_000,
    retry: false,
  })
}
