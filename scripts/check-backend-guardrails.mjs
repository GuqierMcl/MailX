import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  FRONTEND_CORE_RPC_CLIENT_PATH,
  TEMPORARY_MAIL_BACKEND_ALLOWLIST,
  checkBackendGuardrails,
  collectWorkspaceRustFiles,
} from "./lib/backend-guardrails.mjs";

const repoRoot = resolve(import.meta.dirname, "..");
const files = collectWorkspaceRustFiles(repoRoot);
const coreRpcClientSource = readFileSync(
  resolve(repoRoot, FRONTEND_CORE_RPC_CLIENT_PATH),
  "utf8",
);
const result = checkBackendGuardrails(files, { coreRpcClientSource });

if (TEMPORARY_MAIL_BACKEND_ALLOWLIST.size > 0) {
  console.error(
    "TEMPORARY_MAIL_BACKEND_ALLOWLIST must remain empty after Phase 2:",
  );
  for (const entry of TEMPORARY_MAIL_BACKEND_ALLOWLIST) {
    console.error(`  ${entry}`);
  }
  process.exit(1);
}

if (!result.ok) {
  if (result.violations.length > 0) {
    console.error("Backend / generation guardrail violations found:");
    for (const violation of result.violations) {
      console.error(`  [${violation.rule}] ${violation.path}:${violation.line}: ${violation.text}`);
    }
  }
  if (result.staleAllowlist.length > 0) {
    console.error("Stale entries in TEMPORARY_MAIL_BACKEND_ALLOWLIST (remove them now):");
    for (const entry of result.staleAllowlist) {
      console.error(`  ${entry}`);
    }
  }
  process.exit(1);
}

console.log(
  `Backend guardrails OK (${files.length} Rust files checked; ${result.sharedCommandCount}/${result.frontendCommandCount} shared RPC commands in parity; 0 temporary mail_backend allowlist entries).`,
);
