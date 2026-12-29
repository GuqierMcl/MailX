import { fireEvent, render, screen } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import { SmimeSendMenu } from './smime-send'
import type { ComposeSmime } from './use-compose-smime'

function fakeSmime(mode: ComposeSmime['mode'] = 'off'): ComposeSmime {
  return {
    status: undefined,
    mode,
    setMode: vi.fn(),
    digest: 'sha256',
    setDigest: vi.fn(),
    cipher: 'aes256Cbc',
    setCipher: vi.fn(),
    missing: [],
    check: vi.fn(),
  }
}

describe('S/MIME composer menu', () => {
  it('opens and switches modes without a Base UI menu group error', async () => {
    const smime = fakeSmime()
    render(<SmimeSendMenu smime={smime} />)
    fireEvent.click(screen.getByRole('button', { name: /S\/MIME/ }))
    const menu = await screen.findByRole('menu')
    expect(menu).toBeInTheDocument()
    fireEvent.click(screen.getByRole('menuitem', { name: '签名' }))
    expect(smime.setMode).toHaveBeenCalledWith('sign')
  })

  it('matches the toolbar button typography and color of sibling actions', () => {
    const smime = fakeSmime()
    render(<SmimeSendMenu smime={smime} />)
    const trigger = screen.getByRole('button', { name: /S\/MIME/ })
    expect(trigger).toHaveClass('h-8', 'gap-1.5', 'px-2.5', 'text-sm', 'font-normal', 'text-muted-foreground', 'hover:text-foreground')
    expect(trigger.querySelector('svg')).toHaveClass('size-4', 'shrink-0')
    expect(trigger.querySelector('span')).toHaveClass('truncate')
  })
})
