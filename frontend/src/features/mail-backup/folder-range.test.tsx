import { useState } from 'react'
import { describe, expect, it } from 'vitest'
import { render, screen } from '@/test/render'
import userEvent from '@testing-library/user-event'
import type { Folder, FolderRole } from '@/generated/accounts'
import { applyFolders, folderRange, groupBranches, selectedPaths } from './folder-range'
import { FolderTypes } from './folder-picker'
import { folderOptions } from './folders'

function folder(id: string, role: FolderRole = 'other', parentId: string | null = null): Folder {
  return { id, accountId: 'a', name: id, role, parentId, selectable: true, origin: 'remote', countsKnown: false,
    totalCount: 0, unreadCount: 0, archivedCount: 0, archivedUnreadCount: 0 }
}
function model(tree: Folder[]) {
  return folderRange({ accountId: 'a', folders: tree.filter(f => f.selectable && f.origin === 'remote' && f.accountId === 'a')
    .map(f => ({ ...f, onDemand: !!f.onDemandSync, selectedByDefault: f.role === 'inbox' || f.role === 'sent' })) }, tree)
}
const standard = [folder('INBOX', 'inbox'), folder('Sent', 'sent'), folder('Archive', 'archive'), folder('Drafts', 'drafts'),
  folder('Trash', 'trash'), folder('Spam', 'junk'), folder('客户项目'), folder('春季画册', 'other', '客户项目'),
  folder('城市展览', 'other', '客户项目'), folder('财务'), folder('待整理')]

describe('backup folder selection', () => {
  it('protects filed messages, keeps provider views separate and respects the scope whitelist', () => {
    const range = model([...standard, { ...folder('All Mail'), virtualSummary: true }, { ...folder('Important'), onDemandSync: true },
      { ...folder('local'), origin: 'local' }, folder('discarded', 'other', 'Trash'), { ...folder('container'), selectable: false },
      { ...folder('temp'), accountId: 'b' }])
    expect(range.recommended).toEqual(['INBOX', 'Sent', 'Archive', '客户项目', '春季画册', '城市展览', '财务', '待整理'])
    expect(range.groups.get('special')).toEqual(['All Mail', 'Important'])
    expect(range.all).toHaveLength(14)
    expect(applyFolders({ range, ids: range.recommended }, { kind: 'other', checked: false })).toEqual(['INBOX', 'Sent', 'Archive'])
  })
  it('keeps standard descendants out of custom toggles and promotes ordinary children of a system folder', () => {
    const range = model([folder('INBOX', 'inbox'), folder('Projects', 'other', 'INBOX'), folder('Sent', 'sent', 'Projects'),
      folder('Report', 'other', 'Projects'), { ...folder('All Mail'), virtualSummary: true }])
    const groups = groupBranches(range, 'other')
    expect(groups).toHaveLength(1)
    expect(groups[0].folder.id).toBe('Projects')
    expect(groups[0].ids).toEqual(['Projects', 'Report'])
    expect(groupBranches(range, 'special')[0].ids).toEqual(['All Mail'])
    expect(applyFolders({ range, ids: range.all }, { kind: 'other', checked: false })).toEqual(['INBOX', 'Sent', 'All Mail'])
  })
  it('shows localized paths and only maps retained copies within the original folder ID', () => {
    const range = model([...standard, { ...folder('custom'), name: 'Sent' }])
    const options = folderOptions([
      { folderId: 'Sent', path: 'Sent Mail' }, { folderId: 'custom', path: 'Not-a-system-folder' },
      { folderId: '春季画册', path: 'Projects/Book' }, { folderId: 'old', path: '归档' },
    ], range)
    expect(options.map(o => o.label)).toEqual(['已发送', 'Sent', '客户项目 / 春季画册', '归档'])
    expect(options.map(o => o.unmatched)).toEqual([false, false, false, true])
  })
  it('distinguishes a renamed folder from a new one with the same name', () => {
    const range = model(['first', 'second'].map(id => ({ ...folder(id), name: '项目' })))
    const options = folderOptions([
      { folderId: 'first', path: 'Old' }, { folderId: 'first', path: 'Moved' }, { folderId: 'second', path: 'Old' },
    ], range)
    expect(options.map(o => o.label)).toEqual(['项目 · Old · Moved [first]', '项目 · Old [second]'])
    expect(selectedPaths({ range, ids: ['second'] })).toEqual(['项目 [second]'])
    expect(options[0].original).toBe('Old · Moved')
  })
  it('keeps containers, orphans, stable IDs and sibling order', () => {
    const range = model([{ ...folder('container'), selectable: false }, { ...folder('z', 'other', 'container'), name: 'same', sortOrder: 1 },
      { ...folder('a', 'other', 'container'), name: 'same', sortOrder: 2 }, folder('orphan', 'other', 'missing')])
    expect(range.branches.map(b => b.ids)).toEqual([['z', 'a'], ['orphan']])
    expect(range.branches[0].own).toBe(false)
  })
  it('opens a focused folder discovered on refresh without reopening a manual collapse', async () => {
    const view = (tree: Folder[]) => <FolderTypes focusId="春季画册" picks={[{ range: model(tree), ids: [] }]} disabled={false} onChange={() => {}} onPick={() => {}} />
    const { rerender } = render(view(standard.slice(0, 7)))
    rerender(view(standard))
    expect(screen.getByRole('checkbox', { name: '春季画册' })).toBeVisible()
    await userEvent.setup().click(screen.getByRole('button', { name: /收起.*自建/ }))
    rerender(view(standard))
    expect(screen.queryByRole('checkbox', { name: '春季画册' })).toBeNull()
  })
  it('distinguishes identical custom folder labels under hidden system parents', async () => {
    const range = model([folder('INBOX', 'inbox'), folder('Archive', 'archive'),
      { ...folder('a', 'other', 'INBOX'), name: '客户资料' }, { ...folder('b', 'other', 'Archive'), name: '客户资料' },
      folder('A'), folder('B'), folder('C')])
    const user = userEvent.setup()
    render(<FolderTypes focusId="a" picks={[{ range, ids: ['a'] }]} disabled={false} onChange={() => {}} onPick={() => {}} />)
    expect(screen.getByRole('checkbox', { name: '收件箱 / 客户资料' })).toBeChecked()
    expect(screen.getByRole('checkbox', { name: '归档 / 客户资料' })).not.toBeChecked()
    await user.type(screen.getByRole('searchbox'), '归档/客户')
    expect(screen.queryByRole('checkbox', { name: '收件箱 / 客户资料' })).toBeNull()
    expect(screen.getByRole('checkbox', { name: '归档 / 客户资料' })).toBeVisible()
  })
  it('toggles subtrees and parent mail independently and limits a filtered selection to matches', async () => {
    const range = model(standard)
    function Picker() {
      const [ids, change] = useState(range.recommended)
      const pick = { ids, range }
      return <FolderTypes picks={[pick]} disabled={false} onChange={action => change(applyFolders(pick, action))}
        onPick={(_, ids) => change(ids)} />
    }
    render(<Picker />)
    const user = userEvent.setup()
    const checkbox = (name: string) => screen.getByRole('checkbox', { name })
    expect(screen.queryByText('客户项目')).toBeNull()
    await user.click(screen.getByRole('button', { name: '展开 自建及其他文件夹' }))
    for (const name of ['收件箱', '已发送', '归档', '草稿', '垃圾邮件', '已删除']) expect(checkbox(name)).toBeVisible()
    expect(screen.getByRole('button', { name: '收起 自建及其他文件夹' })).toHaveTextContent('5 / 5')
    const toggle = screen.getByRole('button', { name: '收起 客户项目' })
    expect(screen.getByText('客户项目').closest('label')?.nextElementSibling).toBe(toggle)
    await user.click(toggle)
    expect(screen.queryByText('春季画册')).toBeNull()
    expect(checkbox('客户项目')).toBeChecked()
    await user.click(screen.getByRole('button', { name: '展开 客户项目' }))
    expect(checkbox('春季画册')).toBeChecked()
    await user.click(checkbox('客户项目 · 仅本层邮件'))
    expect(checkbox('客户项目')).toBePartiallyChecked()
    expect(checkbox('自建及其他文件夹')).toBePartiallyChecked()
    await user.click(checkbox('客户项目'))
    expect(checkbox('客户项目 · 仅本层邮件')).toBeChecked()
    await user.type(screen.getByRole('searchbox'), '春季')
    await user.click(checkbox('客户项目'))
    await user.clear(screen.getByRole('searchbox'))
    expect(checkbox('春季画册')).not.toBeChecked()
    expect(checkbox('城市展览')).toBeChecked()
    await user.click(screen.getByText('使用推荐'))
    expect(checkbox('客户项目')).toBeChecked()
  })
})
