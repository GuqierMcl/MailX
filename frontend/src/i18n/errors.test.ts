import { describe, expect, it } from 'vitest'
import { errorText } from './errors'

describe('errorText for certificate sync failures', () => {
  it('maps specific certificate problems to dedicated messages and falls back safely', () => {
    expect(errorText({ code: 'certificate', certificateProblem: 'expired' })).toBe('邮件服务器的证书已过期。')
    expect(errorText({ code: 'certificate', certificateProblem: 'notYetValid' })).toBe('邮件服务器的证书尚未生效，请检查本机系统时间。')
    expect(errorText({ code: 'certificate', certificateProblem: 'nameMismatch' })).toBe('邮件服务器的证书与服务器地址不匹配。')
    for (const serious of ['revoked', 'badSignature', 'wrongPurpose'] as const) {
      expect(errorText({ code: 'certificate', certificateProblem: serious })).toBe('邮件服务器的证书存在严重安全问题，已停止连接。')
    }
    expect(errorText({ code: 'certificate', certificateProblem: 'untrustedIssuer' })).toContain('证书无法验证')
    expect(errorText({ code: 'certificate', certificateProblem: 'other' })).toContain('证书无法验证')
    expect(errorText({ code: 'certificate' })).toContain('证书无法验证')
  })
})
