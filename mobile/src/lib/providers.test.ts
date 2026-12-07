import { describe, expect, test } from "bun:test";

import { findMobileProvider, MOBILE_PROVIDERS } from "@/features/accounts/providers";

// Test pure helpers without loading native Expo bridge module.
describe("mobile core helpers", () => {
  test("provider catalog includes common presets and generic IMAP/SMTP fallback", () => {
    expect(MOBILE_PROVIDERS.length).toBeGreaterThanOrEqual(10);
    const qq = findMobileProvider("qq");
    expect(qq.servers?.imap.host).toBe("imap.qq.com");
    expect(qq.servers?.smtp.host).toBe("smtp.qq.com");

    const sina = findMobileProvider("sina");
    expect(sina.servers?.imap.host).toBe("imap.sina.com");
    expect(sina.servers?.imap.port).toBe(993);

    const generic = findMobileProvider(null);
    expect(generic.id).toBeNull();
    expect(generic.servers).toBeUndefined();
  });
});
