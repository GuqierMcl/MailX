import type { TFunction } from "i18next";

import { MailxApiError, MailxClientError } from "./mobile-client";

export function formatMobileError(error: unknown, t: TFunction): string {
  if (error instanceof MailxApiError) {
    const translated = t(`errors:${error.code}`, { defaultValue: "" });
    if (translated) return translated;
    if (error.message) return error.message;
  }
  if (error instanceof MailxClientError) {
    const translated = t(`errors:${error.failure.code}`, { defaultValue: "" });
    if (translated) return translated;
    if (error.failure.message) return error.failure.message;
  }
  if (error instanceof Error && error.message) {
    return error.message;
  }
  return t("errors:internal");
}
