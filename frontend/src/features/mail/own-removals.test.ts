import { describe, expect, it } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { forgetUserRemovals, removeAsUser, removedByUser } from './own-removals'

const mail = { id: 'mail', folderId: 'inbox' }
const never = () => new Promise<never>(() => undefined)

describe('what the user removed in MailX', () => {
  it('counts from before the core answers, for the messages it covers', () => {
    const client = testClient()
    void removeAsUser(client, ({ id }) => id === 'mail', never)
    expect(removedByUser(client, mail)).toBe(true)
    expect(removedByUser(client, { ...mail, id: 'other' })).toBe(false)
    expect(removedByUser(testClient(), mail)).toBe(false)
  })

  it('no longer counts once it failed or took nothing, and leaves other removals alone', async () => {
    const client = testClient()
    const failed = removeAsUser(client, ({ id }) => id === 'mail', async () => { throw new Error('refused') })
    const kept = removeAsUser(client, ({ id }) => id === 'mail', async () => ({ deletion: null }), ({ deletion }) => deletion !== null)
    await expect(failed).rejects.toThrow('refused')
    await expect(kept).resolves.toEqual({ deletion: null })
    expect(removedByUser(client, mail)).toBe(false)
    void removeAsUser(client, ({ folderId }) => folderId === 'inbox', never)
    await expect(removeAsUser(client, ({ id }) => id === 'mail', async () => { throw new Error('refused') })).rejects.toThrow()
    expect(removedByUser(client, mail)).toBe(true)
  })

  it('starts over when told to', async () => {
    const client = testClient()
    await removeAsUser(client, () => true, async () => undefined)
    expect(removedByUser(client, mail)).toBe(true)
    forgetUserRemovals(client)
    expect(removedByUser(client, mail)).toBe(false)
  })
})
