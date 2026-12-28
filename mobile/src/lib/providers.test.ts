import { describe, expect, test } from "bun:test";

import {
  findMobileProvider,
  groupMobileProviders,
  MOBILE_PROVIDERS,
} from "@/features/accounts/providers";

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

    const aliyun = findMobileProvider("aliyun");
    expect(aliyun.servers?.imap.host).toBe("imap.aliyun.com");
    expect(aliyun.servers?.smtp.host).toBe("smtp.aliyun.com");

    const aliyunQiye = findMobileProvider("aliyun-qiye");
    expect(aliyunQiye.servers?.imap.host).toBe("imap.qiye.aliyun.com");
    expect(aliyunQiye.servers?.smtp.host).toBe("smtp.qiye.aliyun.com");

    const yahoo = findMobileProvider("yahoo");
    expect(yahoo.servers?.imap.host).toBe("imap.mail.yahoo.com");
    expect(yahoo.servers?.smtp.host).toBe("smtp.mail.yahoo.com");

    const yandex = findMobileProvider("yandex");
    expect(yandex.servers?.imap.host).toBe("imap.yandex.com");
    expect(yandex.servers?.smtp.host).toBe("smtp.yandex.com");

    const linuxdo = findMobileProvider("linuxdo");
    expect(linuxdo.credentialKind).toBe("password");
    expect(linuxdo.servers?.imap.host).toBe("mail.linux.do");
    expect(linuxdo.servers?.smtp.host).toBe("mail.linux.do");

    const mail189 = findMobileProvider("189");
    expect(mail189.credentialKind).toBe("clientPassword");
    expect(mail189.servers?.imap.host).toBe("imap.189.cn");
    expect(mail189.servers?.smtp.host).toBe("smtp.189.cn");

    const generic = findMobileProvider(null);
    expect(generic.id).toBeNull();
    expect(generic.servers).toBeUndefined();
  });

  test("groups providers cleanly across popular, enterprise, and custom categories", () => {
    const grouped = groupMobileProviders();
    expect(grouped.popular.length).toBeGreaterThanOrEqual(5);
    expect(grouped.enterprise.length).toBeGreaterThanOrEqual(4);
    expect(grouped.custom.length).toBe(1);
    expect(grouped.custom[0]?.id).toBeNull();
    expect(
      grouped.popular.length + grouped.enterprise.length + grouped.custom.length,
    ).toBe(MOBILE_PROVIDERS.length);
  });
});
