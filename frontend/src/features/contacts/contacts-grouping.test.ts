import { describe, expect, it } from 'vitest'
import type { Contact } from '@/generated/accounts'
import {
  buildSavedContactRows,
  corporateDomainOf,
  findDuplicateCandidates,
  nameInitialBucket,
} from './contacts-grouping'

function makeContact(overrides: Partial<Contact> = {}): Contact {
  return {
    id: 'c-1',
    bookId: 'local-default',
    displayName: 'Alice',
    emails: [{ address: 'alice@acme.io', label: 'Work', isPrimary: true }],
    company: '',
    title: '',
    phone: '',
    notes: '',
    isStarred: false,
    source: 'manual',
    groupIds: [],
    createdAt: '2026-12-01T00:00:00.000Z',
    updatedAt: '2026-12-01T00:00:00.000Z',
    ...overrides,
  }
}

describe('contacts-grouping', () => {
  it('maps English and Chinese names into A–Z / # buckets', () => {
    expect(nameInitialBucket('alice')).toBe('A')
    expect(nameInitialBucket('Zoe')).toBe('Z')
    expect(nameInitialBucket('12345')).toBe('#')
    expect(nameInitialBucket('张总')).toBe('Z')
    expect(nameInitialBucket('李明')).toBe('L')
    expect(nameInitialBucket('陈同学')).toBe('C')
  })

  it('excludes public webmail providers from corporate domains', () => {
    expect(corporateDomainOf('a@gmail.com')).toBeNull()
    expect(corporateDomainOf('a@qq.com')).toBeNull()
    expect(corporateDomainOf('a@163.com')).toBeNull()
    expect(corporateDomainOf('alice@acme.io')).toBe('acme.io')
  })

  it('groups contacts by company or corporate domain in organization sort mode', () => {
    const a = makeContact({ id: '1', displayName: 'Alice', company: 'Acme Corp', emails: [{ address: 'alice@acme.io', label: '', isPrimary: true }] })
    const b = makeContact({ id: '2', displayName: 'Bob', company: '', emails: [{ address: 'bob@acme.io', label: '', isPrimary: true }] })
    const c = makeContact({ id: '3', displayName: 'Charlie', company: '', emails: [{ address: 'charlie@gmail.com', label: '', isPrimary: true }] })

    const rows = buildSavedContactRows({
      contacts: [a, b, c],
      sort: 'organization',
      activityById: new Map(),
      now: new Date('2026-12-20T10:00:00.000Z'),
      weekStartsOn: 'monday',
      labels: {
        starred: '星标联系人',
        noOrganization: '个人 / 未分类',
        other: '其他',
        dateGroup: (g) => g,
      },
    })
    const headings = rows.filter((r) => r.kind === 'heading').map((r) => r.label)
    expect(headings).toEqual(['@acme.io · 1', 'Acme Corp · 1', '个人 / 未分类 · 1'])
  })

  it('detects duplicate contacts by normalized name or corporate email stem', () => {
    const a = makeContact({ id: '1', displayName: 'Alice Chen', emails: [{ address: 'alice.chen@acme.io', label: '', isPrimary: true }] })
    const b = makeContact({ id: '2', displayName: 'alice   chen', emails: [{ address: 'alice@gmail.com', label: '', isPrimary: true }] })
    const c = makeContact({ id: '3', displayName: 'A. Chen', emails: [{ address: 'alicechen@acme.io', label: '', isPrimary: true }] })
    const d = makeContact({ id: '4', displayName: 'Bob', emails: [{ address: 'bob@acme.io', label: '', isPrimary: true }] })

    const dupes = findDuplicateCandidates(a, [a, b, c, d])
    expect(dupes.map((x) => x.id)).toEqual(['2', '3'])
  })
})
