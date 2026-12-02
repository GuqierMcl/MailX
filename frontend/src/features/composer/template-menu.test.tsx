import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Draft, Template, TemplatesState } from '@/generated/accounts'
import { Composer } from './composer'
import { untouchedFingerprint } from './draft-html'

// The real editing engine is covered by mail-body-editor and composer-rich-text tests.
vi.mock('./mail-body-editor', async () => {
  const { useImperativeHandle } = await import('react')
  return {
    default: function MockBodyEditor({ value, onChange, readOnly, editorRef }: { value: string; onChange: (html: string) => void; readOnly?: boolean; editorRef?: React.Ref<unknown> }) {
      useImperativeHandle(editorRef, () => ({ focus: () => undefined, getSelection: () => null, setSelection: () => undefined, insertInlineImages: vi.fn(), dropTargetAt: () => null }), [])
      return <textarea aria-label="正文" value={value} disabled={readOnly} onChange={(event) => onChange(event.target.value)} />
    },
  }
})

const DRAFT_ID = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'
const account = exampleAccount()

function template(id: string, name: string, bodyHtml: string, subject = ''): Template {
  return { id, name, subject, bodyHtml, bodyText: bodyHtml.replace(/<[^>]+>/g, ''), images: [], createdAt: 't', updatedAt: 't' }
}

const weekly = template('11111111-1111-4111-8111-111111111111', '周报', '<p>本周完成：</p>', '周报')
const thanks = template('22222222-2222-4222-8222-222222222222', '致谢', '<p>谢谢！</p>')
const state: TemplatesState = { templates: [weekly, thanks], defaults: [], accountDefaults: [] }

function draft(overrides: Partial<Draft> = {}): Draft {
  const base: Draft = {
    id: DRAFT_ID, accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null, to: [], cc: [], bcc: [], subject: '', bodyText: '', bodyHtml: '<p></p>',
    inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null, createdAt: 't', updatedAt: 't', revision: 1, attachments: [], ...overrides,
  }
  return { ...base, untouchedFingerprint: overrides.untouchedFingerprint ?? untouchedFingerprint(base.subject, base.bodyHtml) }
}

function setup(initial: Draft = draft()) {
  const client = testClient([account])
  let current = initial
  client.listTemplates.mockResolvedValue(state)
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = { ...current, subject: request.subject, bodyHtml: request.bodyHtml, bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''), revision: current.revision + 1 }
    return structuredClone(current)
  })
  client.applyDraftTemplate.mockImplementation(async ({ templateId }) => {
    const picked = state.templates.find((item) => item.id === templateId) ?? null
    const bodyHtml = picked?.bodyHtml ?? '<p></p>'
    const subject = picked?.subject ?? ''
    current = { ...current, subject, bodyHtml, revision: current.revision + 1, templateId: picked?.id ?? null, untouchedFingerprint: untouchedFingerprint(subject, bodyHtml) }
    return structuredClone(current)
  })
  client.saveTemplateFromDraft.mockResolvedValue(state)
  const onDiscarded = vi.fn()
  render(
    <>
      <Toaster />
      <Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={vi.fn()} onDiscarded={onDiscarded} />
    </>,
  )
  return { client, onDiscarded }
}

const body = () => screen.findByRole<HTMLTextAreaElement>('textbox', { name: '正文' })
const openMenu = async () => userEvent.click(await screen.findByRole('button', { name: '选择模板' }))

describe('composer templates', () => {
  it('applies a template straight away while nothing is written', async () => {
    const { client } = setup()
    await body()
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '周报' }))
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: 1, templateId: weekly.id }))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    expect((await body()).value).toBe('<p>本周完成：</p>')
    expect(screen.getByRole('textbox', { name: '主题' })).toHaveValue('周报')
    expect(screen.getByRole('button', { name: '当前模板：周报' })).toHaveTextContent('周报')
  })

  it('asks before replacing what the user wrote', async () => {
    const { client } = setup()
    await userEvent.type(await body(), '我写的')
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '致谢' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('替换已写的内容？')
    expect(dialog).toHaveTextContent('签名和引用的原文不变')
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
    expect(client.applyDraftTemplate).not.toHaveBeenCalled()

    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '致谢' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '替换' }))
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith(expect.objectContaining({ templateId: thanks.id })))
    // Pending typing was saved first, so the command names the saved revision.
    expect(client.updateDraft).toHaveBeenCalled()
  })

  it('treats an untouched template draft as blank when discarding', async () => {
    const { client, onDiscarded } = setup(draft({ subject: '周报', bodyHtml: '<p>本周完成：</p>', templateId: weekly.id }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '丢弃' }))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledWith(DRAFT_ID))
    expect(onDiscarded).toHaveBeenCalled()
  })

  it('saves what the user wrote as a new template', async () => {
    const { client } = setup()
    await userEvent.type(await body(), '常用回复')
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '存为模板…' }))
    const dialog = await screen.findByRole('dialog', { name: '存为模板' })
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    expect(within(dialog).getByText('请输入模板名称。')).toBeInTheDocument()
    await userEvent.type(within(dialog).getByRole('textbox', { name: '模板名称' }), '常用')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplateFromDraft).toHaveBeenCalledWith({ draftId: DRAFT_ID, name: '常用' }))
    expect(client.updateDraft).toHaveBeenCalled()
    expect(await screen.findByText('已存为模板“常用”')).toBeInTheDocument()
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '存为模板' })).not.toBeInTheDocument())
  })
})
