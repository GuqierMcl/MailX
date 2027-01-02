import type { ApiResult, AppError, ErrorCode } from "@mailx/generated/accounts";

export class MailxApiError extends Error {
  readonly code: ErrorCode;
  readonly field: string | null;
  readonly affectedCount?: number;
  readonly requestId: string;

  constructor(error: AppError, requestId: string) {
    super(error.message || error.code);
    this.name = "MailxApiError";
    this.code = error.code;
    this.field = error.field;
    this.affectedCount = error.affectedCount;
    this.requestId = requestId;
  }
}

export function unwrapApiResult<T>(rawJson: string): T {
  let parsed: ApiResult<T>;
  try {
    parsed = JSON.parse(rawJson) as ApiResult<T>;
  } catch {
    throw new MailxApiError(
      { code: "internal", message: "Invalid JSON from native core", field: null },
      "parse-error",
    );
  }
  if (parsed.ok) {
    return parsed.data;
  }
  throw new MailxApiError(parsed.error, parsed.requestId);
}
