import type { DraftSummary } from '@/generated/accounts'
import { testClient } from '@/features/accounts/test-fixtures'
import { toast } from '@/components/ui/toast'
import { MailxClientError } from '@/lib/mailx-client'
import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { DraftList } from './compose-lists'

function draft(id: string, subject: string): DraftSummary {
  return {
    id,
    accountId: 'acc-1',
    senderAddress: null,
    kind: 'new',
    sourceEmailId: null,
    to: [{ name: 'Alice', address: 'alice@example.com' }],
    subject,
    preview: '',
    revision: 1,
    origin: 'user',
    updatedAt: '2026-12-01T08:00:00Z',
  }
}

function setup(client = testClient(), onSelect = vi.fn(), drafts = [draft('d1', '第一封'), draft('d2', '第二封'), draft('d3', '第三封')]) {
  render(
    <DraftList
      client={client}
      drafts={drafts}
      loading={false}
      error={null}
      accounts={null}
      selectedId={null}
      onSelect={onSelect}
    />,
  )
  return { client, onSelect }
}

afterEach(() => {
  vi.restoreAllMocks()
})

describe('draft list bulk delete', () => {
  it('picks several drafts, asks, and deletes exactly the picked ones', async () => {
    const { client, onSelect } = setup()

    // Outside picking a row still opens the draft.
    await userEvent.click(screen.getByText('第一封'))
    expect(onSelect).toHaveBeenCalledWith('d1')

    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    expect(screen.getByRole('toolbar', { name: '所选草稿的操作' })).toBeInTheDocument()
    const rows = screen.getAllByRole('checkbox')
    expect(rows).toHaveLength(3)
    expect(screen.getByText('点选邮件')).toBeInTheDocument()

    await userEvent.click(rows[0])
    await userEvent.click(rows[2])
    expect(rows[0]).toHaveAttribute('aria-checked', 'true')
    expect(rows[1]).toHaveAttribute('aria-checked', 'false')
    expect(screen.getByText('已选 2 封')).toBeInTheDocument()
    // Picking does not open a draft.
    expect(onSelect).toHaveBeenCalledTimes(1)

    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('删除 2 份草稿？')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))

    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledTimes(2))
    expect(client.deleteDraft.mock.calls.map(([id]) => id)).toEqual(['d1', 'd3'])
    // Everything went: picking ends and the plain header is back.
    await waitFor(() => expect(screen.queryByRole('toolbar', { name: '所选草稿的操作' })).not.toBeInTheDocument())
    expect(screen.getByRole('heading', { name: '草稿' })).toBeInTheDocument()
  })

  it('cancels without deleting anything', async () => {
    const { client } = setup()
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(screen.getAllByRole('checkbox')[1])
    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(client.deleteDraft).not.toHaveBeenCalled()
    expect(screen.getAllByRole('checkbox')[1]).toHaveAttribute('aria-checked', 'true')
  })

  it('selects all listed drafts and deselects them again', async () => {
    setup()
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(screen.getByRole('button', { name: '全选' }))
    expect(screen.getByText('已选 3 封')).toBeInTheDocument()
    expect(screen.getAllByRole('checkbox').every((row) => row.getAttribute('aria-checked') === 'true')).toBe(true)
    await userEvent.click(screen.getByRole('button', { name: '取消全选' }))
    expect(screen.getByText('点选邮件')).toBeInTheDocument()
  })

  it('keeps the drafts it could not delete picked and says why', async () => {
    const client = testClient()
    client.deleteDraft.mockImplementation(async (id: string) => {
      if (id === 'd2') throw new MailxClientError({ code: 'draftLocked', message: 'locked', field: null })
    })
    const toastError = vi.spyOn(toast, 'error').mockImplementation(() => 'toast-id')
    setup(client)

    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(screen.getByRole('button', { name: '全选' }))
    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))

    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledTimes(3))
    await waitFor(() => expect(toastError).toHaveBeenCalledWith('有 1 份草稿未能删除', {
      description: '这封邮件已在发送队列中，不能删除',
    }))
    expect(screen.getAllByRole('checkbox').map((row) => row.getAttribute('aria-checked'))).toEqual(['false', 'true', 'false'])
    expect(screen.getByText('已选 1 封')).toBeInTheDocument()
  })

  it('leaves picking with Escape and never opens the draft while picking', async () => {
    const { onSelect } = setup()
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(screen.getAllByRole('checkbox')[0])
    expect(onSelect).not.toHaveBeenCalled()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('toolbar', { name: '所选草稿的操作' })).not.toBeInTheDocument())
    expect(screen.getByRole('heading', { name: '草稿' })).toBeInTheDocument()
  })
})
