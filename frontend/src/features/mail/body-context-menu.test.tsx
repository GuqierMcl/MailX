import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import type { EmailSummary } from '@/generated/accounts'
import { testClient } from '@/features/accounts/test-fixtures'
import { AssistantChatProvider } from '@/features/ai/assistant-chat-provider'
import { AssistantIsland } from '@/features/ai/assistant-island'

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, convertFileSrc: () => 'mailx-body://localhost/' }))

import { BodyDocument } from './body-document'
import { PlainBodySurface } from './body-context-menu'
import { BodyMenuActionsContext, type BodyMenuActions } from './body-context-menu-context'

const SUMMARY: EmailSummary = {
  id: 'one',
  accountId: 'acc-1',
  folderId: 'folder-inbox',
  subject: 'Q4 评审纪要',
  from: { name: 'Alice', address: 'alice@example.com' },
  receivedAt: '2026-12-10T08:00:00Z',
  preview: '关键结论',
  bodyState: 'ready',
  previewState: 'ready',
  offlineState: 'offlineReady',
  isRead: true,
  isStarred: false,
  hasAttachment: false,
  pendingChanges: false,
  matchSnippet: null,
  senderGroup: null,
  to: { addresses: [{ name: 'Bob', address: 'bob@example.com' }], total: 1 },
  localOnly: false,
  archived: false,
}

function makeMailActions(overrides: Partial<BodyMenuActions> = {}): BodyMenuActions {
  return {
    summary: SUMMARY,
    onRespond: vi.fn(),
    onFlag: vi.fn(),
    onArchive: vi.fn(),
    canArchive: true,
    onSnooze: vi.fn(),
    onOpenCustomSnooze: vi.fn(),
    canSnooze: true,
    moving: {
      canMove: () => true,
      canMoveToInbox: () => false,
      onMove: vi.fn(),
      onMoveToInbox: vi.fn(),
      canSaveToLocal: () => true,
      onSaveToLocal: vi.fn(),
      canExportLocal: () => true,
      onExportLocal: vi.fn(),
    },
    tags: [{
      id: 'tag-1',
      name: '重要',
      color: 'blue',
      sortOrder: 0,
      unreadCount: 1,
      totalCount: 1,
      createdAt: '2026-12-10T08:00:00Z',
      updatedAt: '2026-12-10T08:00:00Z',
    }],
    onToggleTag: vi.fn(),
    onOpenTagPicker: vi.fn(),
    onDelete: vi.fn(),
    translation: {
      available: true,
      configured: true,
      status: null,
      translationVisible: false,
      toggle: vi.fn(),
      openSettings: vi.fn(),
    } as unknown as NonNullable<BodyMenuActions['translation']>,
    lightPreview: { active: false, onToggle: vi.fn() },
    onRefetchBody: vi.fn(),
    refetchingBody: false,
    onSearchSelection: vi.fn(),
    onAskAiSelection: vi.fn(),
    ...overrides,
  }
}

afterEach(() => {
  vi.restoreAllMocks()
})

describe('BodyContextMenu and PlainBodySurface', () => {
  it('offers selection actions (quote reply with Shift support, search, ask AI assistant) and streamlines bottom mail actions', async () => {
    const client = testClient()
    client.prepareBody.mockResolvedValue({ documentToken: 'token-1' })
    const actions = makeMailActions()

    render(
      <BodyMenuActionsContext value={actions}>
        <BodyDocument client={client} emailId="one" />
      </BodyMenuActionsContext>,
    )
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement

    const dispatchSelectionMenu = () => {
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: {
            type: 'mailx:body-context-menu',
            x: 40,
            y: 48,
            selection: '关键结论',
            link: null,
            image: null,
            blockedRemoteIndex: null,
          },
        }))
      })
    }

    dispatchSelectionMenu()
    expect(await screen.findByRole('menuitem', { name: '复制' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '全选' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '引用所选内容回复' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '在邮件中搜索“关键结论”' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '询问「AI 助手」' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: /此刻/ })).not.toBeInTheDocument()

    // Streamlined mail actions: Respond only, omitting archive/move/delete on object right-clicks.
    expect(screen.getByRole('menuitem', { name: '回复' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '全部回复' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '转发' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '再次编辑' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '归档' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '移动到…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '删除' })).not.toBeInTheDocument()

    // Clicking "引用所选内容回复" passes quotedText without flip.
    fireEvent.click(screen.getByRole('menuitem', { name: '引用所选内容回复' }))
    expect(actions.onRespond).toHaveBeenCalledWith('reply', { quotedText: '关键结论' })
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // Shift-clicking "引用所选内容回复" passes flip: true.
    dispatchSelectionMenu()
    fireEvent.click(await screen.findByRole('menuitem', { name: '引用所选内容回复' }), { shiftKey: true, detail: 1 })
    expect(actions.onRespond).toHaveBeenLastCalledWith('reply', { flip: true, quotedText: '关键结论' })
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // Clicking "在邮件中搜索" forwards normalized query.
    dispatchSelectionMenu()
    fireEvent.click(await screen.findByRole('menuitem', { name: '在邮件中搜索“关键结论”' }))
    expect(actions.onSearchSelection).toHaveBeenCalledWith('关键结论')
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // Clicking "询问「AI 助手」" forwards selection.
    dispatchSelectionMenu()
    fireEvent.click(await screen.findByRole('menuitem', { name: '询问「AI 助手」' }))
    expect(actions.onAskAiSelection).toHaveBeenCalledWith('关键结论')
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // "再次编辑" sits at the end of the respond group and works with a selection open.
    dispatchSelectionMenu()
    fireEvent.click(await screen.findByRole('menuitem', { name: '再次编辑' }))
    expect(actions.onRespond).toHaveBeenLastCalledWith('editAsNew', undefined)
  })

  it('handles remote, part, data, and blocked remote image actions while keeping image URL copy strictly remote-only', async () => {
    const client = testClient()
    client.prepareBody.mockResolvedValue({ documentToken: 'token-1' })
    const copyBodyImage = vi.fn().mockResolvedValue(undefined)
    const copyBodyImageUrl = vi.fn().mockResolvedValue(undefined)
    const saveBodyImage = vi.fn().mockResolvedValue({
      status: 'saved',
      revealToken: 'rev-1',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: false,
    })
    client.copyBodyImage = copyBodyImage
    client.copyBodyImageUrl = copyBodyImageUrl
    client.saveBodyImage = saveBodyImage

    const successToast = vi.spyOn(toast, 'success').mockImplementation(() => '')

    render(<BodyDocument client={client} emailId="one" hasRemoteImages />)
    let iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement

    // 1. Blocked remote image placeholder shows Load remote images & Copy image URL without fetching remote images.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: {
          type: 'mailx:body-context-menu',
          x: 20,
          y: 20,
          selection: '',
          link: null,
          image: null,
          blockedRemoteIndex: 2,
        },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '加载图片' })).toBeInTheDocument()
    const copyBlockedUrl = screen.getByRole('menuitem', { name: '复制图片链接' })
    fireEvent.click(copyBlockedUrl)
    await waitFor(() => expect(copyBodyImageUrl).toHaveBeenCalledWith({
      emailId: 'one',
      documentToken: 'token-1',
      index: 2,
    }))
    expect(client.prepareBody).not.toHaveBeenCalledWith('one', true)
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // Clicking Load images grants remote images via prepareBody({ allowRemoteImages: true }) and remounts the body frame.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: {
          type: 'mailx:body-context-menu',
          x: 20,
          y: 20,
          selection: '',
          link: null,
          image: null,
          blockedRemoteIndex: 2,
        },
      }))
    })
    fireEvent.click(await screen.findByRole('menuitem', { name: '加载图片' }))
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledWith('one', true))
    iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement

    // 2. Loaded remote image shows View, Copy image, Save image as, and Copy image URL.
    const openRemoteImageMenu = () => {
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: {
            type: 'mailx:body-context-menu',
            x: 30,
            y: 30,
            selection: '',
            link: null,
            image: { kind: 'remote', index: 1, alt: 'Hero', loaded: true, gallery: null, activeIndex: 0 },
            blockedRemoteIndex: null,
          },
        }))
      })
    }

    openRemoteImageMenu()
    expect(await screen.findByRole('menuitem', { name: '查看图片' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '复制图片' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '图片另存为…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '复制图片链接' })).toBeInTheDocument()

    fireEvent.click(screen.getByRole('menuitem', { name: '复制图片' }))
    await waitFor(() => expect(copyBodyImage).toHaveBeenCalledWith({
      emailId: 'one',
      documentToken: 'token-1',
      source: { kind: 'remote', index: 1 },
    }))

    openRemoteImageMenu()
    fireEvent.click(await screen.findByRole('menuitem', { name: '复制图片链接' }))
    await waitFor(() => expect(copyBodyImageUrl).toHaveBeenLastCalledWith({
      emailId: 'one',
      documentToken: 'token-1',
      index: 1,
    }))

    openRemoteImageMenu()
    fireEvent.click(await screen.findByRole('menuitem', { name: '图片另存为…' }))
    await waitFor(() => expect(saveBodyImage).toHaveBeenCalledWith({
      emailId: 'one',
      documentToken: 'token-1',
      source: { kind: 'remote', index: 1 },
    }))
    await waitFor(() => expect(successToast).toHaveBeenCalledWith(
      '图片已保存',
      expect.objectContaining({
        action: expect.objectContaining({ label: '在文件夹中显示' }),
      }),
    ))
    const toastCall = successToast.mock.calls.find(([msg]) => msg === '图片已保存')
    const action = (toastCall?.[1] as { action?: { onClick: () => void } } | undefined)?.action
    action?.onClick()
    expect(client.revealSavedAttachment).toHaveBeenCalledWith('rev-1')

    // 3. Inline CID part image and data:image/* image omit Copy image URL.
    for (const image of [
      { kind: 'part', cid: 'logo', alt: '', loaded: true, gallery: null, activeIndex: 0 },
      { kind: 'data', index: 0, alt: '', loaded: true, gallery: null, activeIndex: 0 },
    ]) {
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: {
            type: 'mailx:body-context-menu',
            x: 30,
            y: 30,
            selection: '',
            link: null,
            image,
            blockedRemoteIndex: null,
          },
        }))
      })
      expect(await screen.findByRole('menuitem', { name: '查看图片' })).toBeInTheDocument()
      expect(screen.getByRole('menuitem', { name: '复制图片' })).toBeInTheDocument()
      expect(screen.getByRole('menuitem', { name: '图片另存为…' })).toBeInTheDocument()
      expect(screen.queryByRole('menuitem', { name: '复制图片链接' })).not.toBeInTheDocument()
    }
  })

  it('shows full common mail actions on blank PlainBodySurface and omits received-mail actions in draft previews', async () => {
    const client = testClient()
    const actions = makeMailActions()

    const { rerender } = render(
      <BodyMenuActionsContext value={actions}>
        <PlainBodySurface client={client} resetKey="plain-mail">
          <pre>纯文本邮件正文</pre>
        </PlainBodySurface>
      </BodyMenuActionsContext>,
    )

    fireEvent.contextMenu(screen.getByText('纯文本邮件正文'), { clientX: 50, clientY: 60 })
    expect(await screen.findByRole('menuitem', { name: '全选' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '翻译' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '以浅色查看此邮件' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '重新拉取正文' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '回复' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '全部回复' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '转发' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '标为未读' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '加星标' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '归档' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '延后' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '标签' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '移动到…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '保存到本地文件夹…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '保存为 .eml…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '删除' })).toBeInTheDocument()

    // Clicking "重新拉取正文" invokes onRefetchBody.
    fireEvent.click(screen.getByRole('menuitem', { name: '重新拉取正文' }))
    expect(actions.onRefetchBody).toHaveBeenCalledOnce()

    // Without BodyMenuActionsContext (e.g. DraftBodyPreview), zero received-mail actions appear.
    rerender(
      <PlainBodySurface client={client} resetKey="draft-preview">
        <pre>草稿正文预览</pre>
      </PlainBodySurface>,
    )
    fireEvent.contextMenu(screen.getByText('草稿正文预览'), { clientX: 50, clientY: 60 })
    expect(await screen.findByRole('menuitem', { name: '全选' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '回复' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '归档' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '删除' })).not.toBeInTheDocument()
  })

  it('prefills AssistantIsland composer textarea with a quoted excerpt without auto-sending', async () => {
    const client = testClient()
    render(
      <AssistantChatProvider client={client}>
        <AssistantIsland
          client={client}
          service="Test AI"
          view={{ context: { type: 'email', emailId: 'one' }, label: 'Q4 评审纪要' }}
          width={360}
          overlay={false}
          onWidthCommit={vi.fn()}
          onClose={vi.fn()}
          onOpenEmail={vi.fn()}
          onOpenDraft={vi.fn()}
          accounts={[]}
          folders={[]}
          onSelectMailbox={vi.fn()}
          focusToken={1}
          prefill={{ text: '> 第一行\n> 第二行\n\n', key: 1 }}
        />
      </AssistantChatProvider>,
    )

    const textarea = await screen.findByRole('textbox')
    expect(textarea).toHaveValue('> 第一行\n> 第二行\n\n')
    expect(client.assistantStart).not.toHaveBeenCalled()
  })

  it('clears prefill after consumption so closing and reopening AssistantIsland does not re-inject the stale quote', async () => {
    const client = testClient()
    let currentPrefill: { text: string; key: number } | null = { text: '> 过期摘录\n\n', key: 7 }
    const onPrefillConsumed = vi.fn((key: number) => {
      if (currentPrefill?.key === key) currentPrefill = null
    })

    const renderIsland = () => (
      <AssistantChatProvider client={client}>
        <AssistantIsland
          client={client}
          service="Test AI"
          view={{ context: { type: 'email', emailId: 'one' }, label: 'Q4 评审纪要' }}
          width={360}
          overlay={false}
          onWidthCommit={vi.fn()}
          onClose={vi.fn()}
          onOpenEmail={vi.fn()}
          onOpenDraft={vi.fn()}
          accounts={[]}
          folders={[]}
          onSelectMailbox={vi.fn()}
          focusToken={1}
          prefill={currentPrefill}
          onPrefillConsumed={onPrefillConsumed}
        />
      </AssistantChatProvider>
    )

    const first = render(renderIsland())
    expect(await screen.findByRole('textbox')).toHaveValue('> 过期摘录\n\n')
    await waitFor(() => expect(onPrefillConsumed).toHaveBeenCalledWith(7))
    expect(currentPrefill).toBeNull()
    first.unmount()

    render(renderIsland())
    expect(await screen.findByRole('textbox')).toHaveValue('')
  })

  it('saves the original of an oversized embedded image from its notice or the context menu, one dialog at a time', async () => {
    const client = testClient()
    client.prepareBody.mockResolvedValue({ documentToken: 'token-1' })
    let answer: (outcome: { status: 'cancelled' }) => void = () => undefined
    const saveBodyImage = vi.fn(() => new Promise<{ status: 'cancelled' }>((resolve) => { answer = resolve }))
    client.saveBodyImage = saveBodyImage
    client.copyBodyImage = vi.fn()
    render(<BodyDocument client={client} emailId="one" />)
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    const post = (data: Record<string, unknown>) => {
      act(() => {
        window.dispatchEvent(new MessageEvent('message', { origin: 'null', source: iframe.contentWindow, data }))
      })
    }
    const source = { kind: 'part', cid: 'photo@example.invalid' }

    // Only embedded images qualify, whatever the frame claims.
    for (const invalid of [null, { kind: 'remote', index: 0 }, { kind: 'data', index: 0 }, { kind: 'part', cid: '' }, { kind: 'partIndex', index: -1 }]) {
      post({ type: 'mailx:body-image-save', source: invalid })
    }
    expect(saveBodyImage).not.toHaveBeenCalled()

    // A double click asks for one dialog; the next request waits for its answer.
    post({ type: 'mailx:body-image-save', source })
    post({ type: 'mailx:body-image-save', source })
    expect(saveBodyImage).toHaveBeenCalledOnce()
    expect(saveBodyImage).toHaveBeenCalledWith({ emailId: 'one', documentToken: 'token-1', source })
    await act(async () => { answer({ status: 'cancelled' }) })
    post({ type: 'mailx:body-image-save', source: { kind: 'partIndex', index: 4 } })
    expect(saveBodyImage).toHaveBeenCalledTimes(2)
    await act(async () => { answer({ status: 'cancelled' }) })

    // The menu offers saving only: there is nothing to view or copy.
    post({
      type: 'mailx:body-context-menu',
      x: 24,
      y: 24,
      selection: '',
      link: null,
      image: { ...source, alt: '', loaded: false, oversized: true },
      blockedRemoteIndex: null,
    })
    const save = await screen.findByRole('menuitem', { name: '图片另存为…' })
    expect(screen.queryByRole('menuitem', { name: '查看图片' })).toBeNull()
    expect(screen.queryByRole('menuitem', { name: '复制图片' })).toBeNull()
    fireEvent.click(save)
    await waitFor(() => expect(saveBodyImage).toHaveBeenCalledTimes(3))
    expect(saveBodyImage).toHaveBeenLastCalledWith({ emailId: 'one', documentToken: 'token-1', source })
  })

  it('falls back to blank-body utilities and full mail actions when right-clicking an unloaded inline image, and reports image copy/save error & cancel paths', async () => {
    const client = testClient()
    client.prepareBody.mockResolvedValue({ documentToken: 'token-1' })
    const copyBodyImage = vi.fn().mockRejectedValue(new Error('clipboard busy'))
    const saveBodyImage = vi.fn().mockResolvedValue({ status: 'cancelled' })
    client.copyBodyImage = copyBodyImage
    client.saveBodyImage = saveBodyImage

    const successToast = vi.spyOn(toast, 'success').mockImplementation(() => '')
    const errorToast = vi.spyOn(toast, 'error').mockImplementation(() => '')
    const actions = makeMailActions()

    render(
      <BodyMenuActionsContext value={actions}>
        <BodyDocument client={client} emailId="one" />
      </BodyMenuActionsContext>,
    )
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement

    // Unloaded inline CID image renders 0 image items -> falls back to blank-body utilities + full mail actions.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: {
          type: 'mailx:body-context-menu',
          x: 24,
          y: 24,
          selection: '',
          link: null,
          image: { kind: 'part', cid: 'loading', alt: '', loaded: false, gallery: null, activeIndex: 0 },
          blockedRemoteIndex: null,
        },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '全选' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '归档' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '删除' })).toBeInTheDocument()

    // Cancelled saveBodyImage emits no toast; failed copyBodyImage reports an error toast.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: {
          type: 'mailx:body-context-menu',
          x: 24,
          y: 24,
          selection: '',
          link: null,
          image: { kind: 'part', cid: 'ready', alt: '', loaded: true, gallery: null, activeIndex: 0 },
          blockedRemoteIndex: null,
        },
      }))
    })
    fireEvent.click(await screen.findByRole('menuitem', { name: '图片另存为…' }))
    await waitFor(() => expect(saveBodyImage).toHaveBeenCalledOnce())
    expect(successToast).not.toHaveBeenCalled()

    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: {
          type: 'mailx:body-context-menu',
          x: 24,
          y: 24,
          selection: '',
          link: null,
          image: { kind: 'part', cid: 'ready', alt: '', loaded: true, gallery: null, activeIndex: 0 },
          blockedRemoteIndex: null,
        },
      }))
    })
    fireEvent.click(await screen.findByRole('menuitem', { name: '复制图片' }))
    await waitFor(() => expect(errorToast).toHaveBeenCalledWith(
      '无法复制此图片。',
      expect.objectContaining({ description: expect.any(String) }),
    ))
  })
})
