import { render, screen } from '@/test/render'
import { describe, expect, it } from 'vitest'
import { OfflineReadyMarker } from './offline-ready-marker'

describe('offline ready marker', () => {
  it('labels the pale green check for assistive tech', () => {
    render(<OfflineReadyMarker />)
    expect(screen.getByRole('img', { name: '已完整保存在本机' })).toHaveAttribute('data-offline-ready')
  })
})
