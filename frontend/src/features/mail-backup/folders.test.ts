import { expect, it } from 'vitest'
import { folderOptions } from './folders'

it('groups historical paths by identity and disambiguates a recreated folder', () => {
  const options = folderOptions([{ folderId: '1', path: 'Old' }, { folderId: '1', path: 'New' }, { folderId: '2', path: 'New' }])
  expect(options.map(o => o.folderId)).toEqual(['1', '2'])
  expect(options[0].label).toContain('Old')
  expect(options[0].label).toContain('New')
  expect(options[1].label).toContain('New')
  expect(options[1].label).not.toBe('New')
})
