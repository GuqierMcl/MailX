import { describe, expect, test } from "bun:test";

import { mobileCatalogEn, mobileCatalogZh } from "./mobile-catalog";

function collectKeys(obj: Record<string, unknown>, prefix = ""): string[] {
  const keys: string[] = [];
  for (const [k, v] of Object.entries(obj)) {
    const full = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v)) {
      keys.push(...collectKeys(v as Record<string, unknown>, full));
    } else {
      keys.push(full);
    }
  }
  return keys.sort();
}

describe("mobile i18n catalog", () => {
  test("zh-CN and en catalogs have identical key sets", () => {
    expect(collectKeys(mobileCatalogZh)).toEqual(collectKeys(mobileCatalogEn));
  });
});
