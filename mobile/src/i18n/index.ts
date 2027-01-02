import * as Localization from "expo-localization";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";

import enAccounts from "@mailx/locales/en/accounts.json";
import enCommon from "@mailx/locales/en/common.json";
import enErrors from "@mailx/locales/en/errors.json";
import enMail from "@mailx/locales/en/mail.json";
import enSettings from "@mailx/locales/en/settings.json";
import zhAccounts from "@mailx/locales/zh-CN/accounts.json";
import zhCommon from "@mailx/locales/zh-CN/common.json";
import zhErrors from "@mailx/locales/zh-CN/errors.json";
import zhMail from "@mailx/locales/zh-CN/mail.json";
import zhSettings from "@mailx/locales/zh-CN/settings.json";

import { mobileCatalogEn, mobileCatalogZh } from "./mobile-catalog";

export type MobileLocale = "zh-CN" | "en";

export function detectSystemLocale(): MobileLocale {
  const locales = Localization.getLocales();
  const tag = locales[0]?.languageTag?.toLowerCase() ?? "en";
  return tag.startsWith("zh") ? "zh-CN" : "en";
}

export function resolveLocalePreference(
  preference: string | undefined | null,
): MobileLocale {
  if (preference === "zh-CN" || preference === "zh-TW" || preference === "zh") return "zh-CN";
  if (preference === "en" || preference === "ja" || preference === "ko") return "en";
  return detectSystemLocale();
}

const resources = {
  "zh-CN": {
    common: { ...zhCommon, ...mobileCatalogZh.common },
    errors: zhErrors,
    accounts: { ...zhAccounts, ...mobileCatalogZh.accounts },
    mail: { ...zhMail, ...mobileCatalogZh.mail },
    settings: { ...zhSettings, ...mobileCatalogZh.settings },
    compose: mobileCatalogZh.compose,
  },
  en: {
    common: { ...enCommon, ...mobileCatalogEn.common },
    errors: enErrors,
    accounts: { ...enAccounts, ...mobileCatalogEn.accounts },
    mail: { ...enMail, ...mobileCatalogEn.mail },
    settings: { ...enSettings, ...mobileCatalogEn.settings },
    compose: mobileCatalogEn.compose,
  },
} as const;

if (!i18n.isInitialized) {
  void i18n.use(initReactI18next).init({
    resources,
    lng: detectSystemLocale(),
    fallbackLng: "en",
    defaultNS: "common",
    ns: ["common", "errors", "accounts", "mail", "settings", "compose"],
    interpolation: {
      escapeValue: false,
    },
    compatibilityJSON: "v4",
  });
}

export async function applyLanguagePreference(
  preference: string | undefined | null,
): Promise<MobileLocale> {
  const resolved = resolveLocalePreference(preference);
  if (i18n.language !== resolved) {
    await i18n.changeLanguage(resolved);
  }
  return resolved;
}

export default i18n;
