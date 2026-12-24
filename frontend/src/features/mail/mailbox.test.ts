import { afterEach, describe, expect, it } from 'vitest'
import type { Folder, FolderRole } from '@/generated/accounts'
import { i18n } from '@/i18n'
import { folderLabel } from './mailbox'

function folder(role: FolderRole, name: string): Folder {
  return {
    id: role, accountId: 'account', parentId: null, name, role, selectable: true, countsKnown: true,
    unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
  }
}

afterEach(async () => { await i18n.changeLanguage('zh-CN') })

// The server's names are always in the other language, so a raw name can't pass for a label.
const CASES = {
  'zh-CN': {
    inbox: ['INBOX', '收件箱'],
    drafts: ['Drafts', '草稿'],
    sent: ['Sent Messages', '已发送'],
    archive: ['Archive', '归档'],
    junk: ['Junk', '垃圾邮件'],
    trash: ['Deleted Messages', '已删除'],
  },
  en: {
    inbox: ['收件箱', 'Inbox'],
    drafts: ['草稿箱', 'Drafts'],
    sent: ['已发送邮件', 'Sent'],
    archive: ['存档', 'Archive'],
    junk: ['垃圾箱', 'Junk'],
    trash: ['已删除邮件', 'Trash'],
  },
} satisfies Record<string, Record<Exclude<FolderRole, 'other'>, [string, string]>>

describe.each(Object.entries(CASES))('folderLabel in %s', (language, roles) => {
  it.each(Object.entries(roles))('names the %s folder in the interface language', async (role, [serverName, label]) => {
    await i18n.changeLanguage(language)
    expect(folderLabel(folder(role as FolderRole, serverName))).toBe(label)
  })

  it('keeps the server name of an ordinary folder, even one called like a system folder', async () => {
    await i18n.changeLanguage(language)
    for (const name of ['Archive', '存档', 'Projects']) expect(folderLabel(folder('other', name))).toBe(name)
  })
})
