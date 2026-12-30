import { useState } from 'react'
import { QueryClientProvider } from '@tanstack/react-query'
import { afterEach, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen, waitFor } from '@/test/render'
import { createQueryClient } from '@/lib/query-client'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { OperationNotices } from './operation-notices'
import { Removal } from './removal'

function Example() {
  const [active, show] = useState(true)
  return <>
    <OperationNotices open={vi.fn()} />
    {active && <Removal close={() => show(false)} path="files/delete" targets={[{ id: 2, label: 'A/a' }, { id: 3, label: 'B/b' }]} />}
  </>
}
afterEach(() => { setActiveCsrfToken(null); vi.unstubAllGlobals() })
it.each(['partial', 'lost', 'incomplete', 'duplicate', 'session'])('can leave a slow delete and handle a late %s result without caching the proof', async mode => {
  const cache = createQueryClient()
  setActiveCsrfToken('first-session')
  let resolve!: (reply: Response) => void
  let reject!: () => void
  const send = vi.fn(async (url: string) => {
    if (url.endsWith('/preview-delete')) return Response.json({ ok: true, data: { last: [3], interrupted: [] } })
    return new Promise<Response>((ok, fail) => { resolve = ok; reject = () => fail(new TypeError('offline')) })
  })
  vi.stubGlobal('fetch', send)
  render(<QueryClientProvider client={cache}><Example /></QueryClientProvider>)
  await userEvent.type(await screen.findByLabelText(/密码/), 'mock-local-proof')
  await userEvent.click(screen.getByRole('button', { name: '删除选中位置' }))
  expect(screen.queryByLabelText(/密码/)).toBeNull()
  await userEvent.click(await screen.findByRole('button', { name: '返回，继续处理' }))
  expect(await screen.findByText(/仍在处理/)).toBeVisible()
  expect(cache.getMutationCache().getAll()).toHaveLength(0)
  expect(JSON.stringify(cache.getQueriesData({}))).not.toContain('mock-local-proof')
  if (mode === 'session') setActiveCsrfToken('second-session')
  if (mode === 'lost') await act(async () => reject())
  else if (mode === 'incomplete' || mode === 'duplicate') {
    const row = { id: 2, error: null }
    await act(async () => resolve(Response.json({ ok: true, data: mode === 'duplicate' ? [row, row] : [row] })))
  } else await act(async () => resolve(Response.json({ ok: true, data: [{ id: 2, error: null }, { id: 3, error: 'permission' }] })))
  if (mode === 'partial') {
    expect(await screen.findByText('B/b')).toBeVisible()
    expect(screen.queryByText('A/a')).toBeNull()
    expect(screen.getByText(/目录不可写/)).toBeVisible()
  } else if (mode !== 'session') {
    expect(await screen.findByText(/请刷新并核对设置/)).toBeVisible()
    await userEvent.click(screen.getByRole('button', { name: '重新核对' }))
  } else expect(screen.queryByText('B/b')).toBeNull()
  if (mode !== 'session') {
    await userEvent.click(screen.getByRole('button', { name: '知道了' }))
    await waitFor(() => expect(screen.queryByRole('status')).toBeNull())
  }
  expect(send).toHaveBeenCalledTimes(2)
})
