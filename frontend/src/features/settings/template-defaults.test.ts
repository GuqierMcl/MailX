import { describe, expect, it } from 'vitest'
import type { SenderIdentity, TemplatesState } from '@/generated/accounts'
import { effectiveTemplateId } from './template-defaults'

const state: TemplatesState = {
  templates: [],
  defaults: [{ kind: 'new', templateId: 'global' }],
  accountDefaults: [{ accountId: 'a', kind: 'new', selection: { mode: 'specific', templateId: 'account' } }],
}

const identity = (template: SenderIdentity['template']): Pick<SenderIdentity, 'template'> => ({ template })

describe('effectiveTemplateId', () => {
  it('lets an address override the account, and follow it when unset', () => {
    expect(effectiveTemplateId(state, 'a', 'new', identity([{ kind: 'new', selection: { mode: 'specific', templateId: 'own' } }]))).toBe('own')
    expect(effectiveTemplateId(state, 'a', 'new', identity([{ kind: 'new', selection: { mode: 'none' } }]))).toBeNull()
    expect(effectiveTemplateId(state, 'a', 'new', identity([]))).toBe('account')
  })

  it('has reply-all follow the address reply template when it has one', () => {
    expect(effectiveTemplateId(state, 'a', 'replyAll', identity([
      { kind: 'reply', selection: { mode: 'specific', templateId: 'reply' } },
    ]))).toBe('reply')
    expect(effectiveTemplateId(state, 'a', 'replyAll', identity([
      { kind: 'replyAll', selection: { mode: 'none' } },
      { kind: 'reply', selection: { mode: 'specific', templateId: 'reply' } },
    ]))).toBeNull()
  })
})
