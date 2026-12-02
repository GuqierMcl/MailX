import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";

test("the alias SMTP implementation status distinguishes automated tests from live verification", () => {
  const doc = readFileSync(new URL("../docs/architecture/identities.md", import.meta.url), "utf8");
  const phase = doc.match(/^## 10\. .*$/m)?.[0];
  const smtp = doc.split("### 10.2 ")[1]?.split("### 10.3 ")[0];
  expect(phase).toContain("已实现");
  expect(smtp).toMatch(/设置界面.*已实现/);
  expect(smtp).toMatch(/仅.*自动测试/);
  expect(smtp).not.toContain("界面待接入");
});
