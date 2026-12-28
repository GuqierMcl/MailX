import { describe, expect, test } from "bun:test";

import {
  findMobileProvider,
  groupMobileProviders,
  MOBILE_PROVIDERS,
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
    expect(grouped.enterprise.some((p) => p.id === "feishu")).toBe(true);
    expect(grouped.custom.length).toBe(1);
    expect(grouped.custom[0]?.id).toBeNull();
  });
});
