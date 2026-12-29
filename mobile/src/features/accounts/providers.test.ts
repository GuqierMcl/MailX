import { describe, expect, test } from "bun:test";

import {
  findMobileProvider,
  groupMobileProviders,
  MOBILE_PROVIDERS,
  resolveEditAccountId,
} from "./providers";

describe("MOBILE_PROVIDERS", () => {
  test("keeps provider IDs unique and exposes the Gmail App-Password preset matching core", () => {
    const ids = MOBILE_PROVIDERS.map((provider) => provider.id);
    expect(new Set(ids).size).toBe(ids.length);

    const gmail = findMobileProvider("gmail");
    expect(gmail.id).toBe("gmail");
    expect(gmail.category).toBe("popular");
    expect(gmail.credentialKind).toBe("appPassword");
    expect(gmail.servers).toEqual({
      imap: { host: "imap.gmail.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.gmail.com", port: 465, tls: "implicit" },
    });
    expect(Boolean(gmail.logo)).toBe(true);
  });

  test("falls back to Generic IMAP / SMTP for unknown provider IDs", () => {
    expect(findMobileProvider("unknown-provider").id).toBeNull();
    expect(findMobileProvider(null).id).toBeNull();
  });

  test("groups providers into popular, enterprise, and custom buckets", () => {
    const grouped = groupMobileProviders();
    expect(grouped.popular.some((p) => p.id === "gmail")).toBe(true);
    expect(grouped.popular.some((p) => p.id === "microsoft-personal")).toBe(true);
    expect(grouped.enterprise.some((p) => p.id === "microsoft-work")).toBe(true);
    expect(grouped.enterprise.some((p) => p.id === "feishu")).toBe(true);
    expect(grouped.custom.length).toBe(1);
    expect(grouped.custom[0]?.id).toBeNull();
  });

  test("exposes Outlook and Microsoft 365 as OAuth providers with official logos", () => {
    const outlook = findMobileProvider("microsoft-personal");
    expect(outlook.id).toBe("microsoft-personal");
    expect(outlook.authMode).toBe("oauth");
    expect(outlook.category).toBe("popular");
    expect(Boolean(outlook.logo)).toBe(true);

    const m365 = findMobileProvider("microsoft-work");
    expect(m365.id).toBe("microsoft-work");
    expect(m365.authMode).toBe("oauth");
    expect(m365.category).toBe("enterprise");
    expect(Boolean(m365.logo)).toBe(true);
  });

  test("normalizes editId route params across raw, array, and encoded values", () => {
    expect(resolveEditAccountId(undefined)).toBeNull();
    expect(resolveEditAccountId("")).toBeNull();
    expect(resolveEditAccountId("   ")).toBeNull();
    expect(resolveEditAccountId([])).toBeNull();
    expect(resolveEditAccountId("ebc14393-15bc-41eb-8c73-d03d70d02f3b")).toBe(
      "ebc14393-15bc-41eb-8c73-d03d70d02f3b",
    );
    expect(resolveEditAccountId(["acc-1", "acc-2"])).toBe("acc-1");
    expect(resolveEditAccountId("acc%2F1")).toBe("acc/1");
    expect(resolveEditAccountId("acc%252F1")).toBe("acc/1");
    expect(resolveEditAccountId("%E0%A4%A")).toBe("%E0%A4%A");
  });
});
