import type { TFunction } from "i18next";

import { MailxApiError } from "./mobile-client";

export function formatMobileError(error: unknown, t: TFunction): string {
  if (error instanceof MailxApiError) {
    const translated = t(`errors:${error.code}`, { defaultValue: "" });
    if (translated) return translated;
    if (error.message) return error.message;
  }
  if (error instanceof Error && error.message) {
    return error.message;
  }
  return t("errors:internal");
}
