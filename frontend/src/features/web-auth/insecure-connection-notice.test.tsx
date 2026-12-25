import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen } from '@/test/render'
import { InsecureConnectionNotice } from './insecure-connection-notice'

describe('InsecureConnectionNotice', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each(['192.168.1.50', 'mail.lan', 'localhost', '127.0.0.1', '[::1]'])('shows a notice for HTTP on %s', (host) => {
    vi.stubGlobal('location', new URL(`http://${host}/`))
    render(<InsecureConnectionNotice />)
    expect(screen.getByRole('status')).toHaveTextContent('当前连接使用 HTTP，传输内容未加密')
  })

  it('renders nothing on HTTPS', () => {
    vi.stubGlobal('location', new URL('https://mail.lan/'))
    const { container } = render(<InsecureConnectionNotice />)
    expect(container).toBeEmptyDOMElement()
  })
})
