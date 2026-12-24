import { screen } from '@/test/render'
import userEvent from '@testing-library/user-event'
import type { FolderRole } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'

/** Gives the mock's server drafts and archive folders English names, as QQ Mail and iCloud do. */
export function withEnglishServerFolders(client: MailxClient): MailxClient {
  const names: Partial<Record<FolderRole, string>> = { drafts: 'Drafts', archive: 'Archive' }
  const listFolders = client.listFolders
  client.listFolders = async (accountId) =>
    (await listFolders(accountId)).map((folder) => ({ ...folder, name: names[folder.role] ?? folder.name }))
  return client
}

/** Account folder trees start collapsed; open one (if it is not open already) so its folders can be queried. */
export async function expandAccount(name: string) {
  const row = await screen.findByRole('button', { name })
  if (row.getAttribute('aria-expanded') !== 'true') await userEvent.click(row)
}
