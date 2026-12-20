import { renderHook, act } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, examplePop3Account, testClient } from '@/features/accounts/test-fixtures'
import { toast } from '@/components/ui/toast'
import { useComposeActions } from './use-compose'
import type { InlineComposer } from './use-inline-composer'

function makeWrapper() {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  }
}

function makeInline(): InlineComposer {
  return {
    current: null,
    minimized: false,
    setMinimized: vi.fn(),
    busy: false,
    controllerRef: { current: null },
    draftId: () => null,
    surface: () => null,
    show: vi.fn(),
    close: vi.fn(),
    reveal: vi.fn(),
    switchSurface: vi.fn().mockResolvedValue(true),
    leave: vi.fn().mockResolvedValue(true),
    popOut: vi.fn().mockResolvedValue(true),
  }
}

describe('external mailto compose sender selection', () => {
  it('bypasses active folder/profile sender prompt and delegates default sender resolution to core', async () => {
    const client = testClient()
    const accounts = [exampleAccount({ id: 'a1', emailAddress: 'work@example.com' })]
    const inline = makeInline()
    const onChooseSender = vi.fn()
    client.createDraft.mockResolvedValue({
      id: 'draft-1',
      accountId: 'a1',
      senderAddress: null,
      kind: 'new',
      sourceEmailId: null,
      to: [{ name: null, address: 'bob@example.com' }],
      cc: [],
      bcc: [],
      subject: 'Hello',
      bodyHtml: '<p>Hi</p>',
      bodyText: 'Hi',
      inReplyTo: null,
      references: null,
      createdAt: '2026-12-14T10:00:00Z',
      updatedAt: '2026-12-14T10:00:00Z',
      revision: 1,
      attachments: [],
      origin: 'user',
      templateId: null,
      untouchedFingerprint: null,
    })

    const { result } = renderHook(
      () => useComposeActions(client, accounts, 'a1', { mode: 'inline', inline, onChooseSender }),
      { wrapper: makeWrapper() },
    )

    await act(async () => {
      await result.current.compose({
        externalSender: true,
        prefill: {
          to: [{ name: null, address: 'bob@example.com' }],
          cc: [],
          bcc: [],
          subject: 'Hello',
          bodyHtml: '<p>Hi</p>',
        },
      })
    })

    expect(onChooseSender).not.toHaveBeenCalled()
    expect(client.createDraft).toHaveBeenCalledWith(expect.objectContaining({
      accountId: null,
      to: [{ name: null, address: 'bob@example.com' }],
      subject: 'Hello',
      bodyHtml: '<p>Hi</p>',
    }))
    expect(inline.show).toHaveBeenCalledWith('draft-1', true, 'inline')
  })

  it('shows a clear error toast without calling createDraft when no sendable account exists', async () => {
    const client = testClient()
    const receiveOnly = examplePop3Account({
      id: 'pop-1',
      emailAddress: 'pop@example.com',
      smtp: undefined,
    })
    const inline = makeInline()
    const toastError = vi.spyOn(toast, 'error')

    const { result } = renderHook(
      () => useComposeActions(client, [receiveOnly], null, { mode: 'inline', inline }),
      { wrapper: makeWrapper() },
    )

    await act(async () => {
      await result.current.compose({
        externalSender: true,
        prefill: {
          to: [{ name: null, address: 'bob@example.com' }],
          cc: [],
          bcc: [],
          subject: '',
          bodyHtml: '',
        },
      })
    })

    expect(client.createDraft).not.toHaveBeenCalled()
    expect(toastError).toHaveBeenCalledWith('请先添加一个可发信的邮箱账号，再打开此邮件链接')
    toastError.mockRestore()
  })
})
