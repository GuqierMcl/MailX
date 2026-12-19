(function () {
  try {
    var docEl = document.documentElement;
    var isDesktop = Boolean(window.__TAURI_INTERNALS__);
    if (isDesktop && /Mac/i.test((navigator && navigator.platform) || "")) {
      docEl.setAttribute("data-translucent", "");
    }

    function normalizeLocale(raw) {
      if (!raw) return null;
      var v = String(raw).trim().replace(/_/g, "-").toLowerCase();
      if (v === "en" || v.indexOf("en-") === 0) return "en";
      if (v === "zh" || v.indexOf("zh-") === 0) return "zh-CN";
      return null;
    }

    function detectSystemLocale() {
      var list =
        navigator.languages && navigator.languages.length
          ? navigator.languages
          : navigator.language
            ? [navigator.language]
            : [];
      var first = String(list[0] || "").trim().replace(/_/g, "-").toLowerCase();
      return first === "zh" || first.indexOf("zh-") === 0 ? "zh-CN" : "en";
    }

    var bootLocale = null;
    if (!isDesktop && window.location && window.location.search && typeof URLSearchParams !== "undefined") {
      var queryLang = normalizeLocale(new URLSearchParams(window.location.search).get("lang"));
      if (queryLang) {
        bootLocale = queryLang;
        localStorage.setItem(
          "mailx.language",
          JSON.stringify({ language: queryLang, effectiveLocale: queryLang }),
        );
        sessionStorage.setItem("mailx.preauth.language", queryLang);
      }
    }
    if (!bootLocale) {
      try {
        var cachedLang = JSON.parse(localStorage.getItem("mailx.language") || "null");
        if (cachedLang && (cachedLang.effectiveLocale === "zh-CN" || cachedLang.effectiveLocale === "en")) {
          bootLocale = cachedLang.effectiveLocale;
        }
      } catch (_e1) {}
    }
    docEl.lang = bootLocale || detectSystemLocale();

    var theme = "system";
    try {
      var cachedApp = JSON.parse(localStorage.getItem("mailx.appearance") || "null");
      if (cachedApp && (cachedApp.theme === "light" || cachedApp.theme === "dark" || cachedApp.theme === "system")) {
        theme = cachedApp.theme;
      } else {
        var legacy = localStorage.getItem("mailx.theme");
        if (legacy === "light" || legacy === "dark") theme = legacy;
      }
    } catch (_e2) {}

    var prefersDark = Boolean(
      window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches,
    );
    var isDark = theme === "dark" || (theme === "system" && prefersDark);
    docEl.classList.toggle("dark", isDark);
    var schemeMeta = document.querySelector('meta[name="color-scheme"]');
    if (schemeMeta) {
      schemeMeta.setAttribute("content", theme === "light" || theme === "dark" ? theme : "light dark");
    }
  } catch (_err) {
    // Restricted storage contexts fall back to main.tsx initialization.
  }
})();
