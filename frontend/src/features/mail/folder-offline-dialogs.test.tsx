import { describe, expect, it } from 'vitest'
import { render, screen } from '@/test/render'
import { FolderOfflineDownloadDialog } from './folder-offline-dialogs'

describe('folder download estimates', () => {
  it.each([
    [0, 0, 0, '无需下载'],
    [0, 0, 1, '部分邮件无法补取'],
    [1, 1, 0, '需下载，大小未知'],
    [2, 1, 0, '另有 1 次大小未知'],
  ] as const)('shows %s downloads with %s unknown sizes and %s failures', (requests, unknown, failed, label) => {
    render(<FolderOfflineDownloadDialog
      folder={{ id: 'inbox', accountId: 'a', parentId: null, name: 'Inbox', role: 'inbox', origin: 'remote', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 3, archivedCount: 0, archivedUnreadCount: 0 }}
      mode="download"
      estimate={{ folderId: 'inbox', accountId: 'a', total: 3, ready: 0, pending: 3 - failed, failed, networkRequests: requests, fetchPositions: requests ? 3 : 0, unknownSizeRequests: unknown, estimatedBytes: requests > unknown ? 1024 : 0, historyComplete: true, diskFreeBytes: null }}
      onClose={() => {}}
      onConfirm={async () => {}}
    />)
    expect(screen.getByText(label, { exact: false })).toBeInTheDocument()
    expect(screen.getByText('待离线保存')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '保存一次' })).toBeInTheDocument()
    if (requests > 0) expect(screen.getByText(`3 封 / ${requests} 次`)).toBeInTheDocument()
  })
})
