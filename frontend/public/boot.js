(function () {
  try {
    var docEl = document.documentElement;
    var isDesktop = Boolean(window.__TAURI_INTERNALS__ || window.isTauri);
    var nav = typeof navigator !== "undefined" ? navigator : null;
    var platformSignal =
      ((nav && nav.userAgentData && nav.userAgentData.platform) || "") +
      " " +
      ((nav && nav.platform) || "") +
      " " +
      ((nav && nav.userAgent) || "");
    if (isDesktop && /mac|iphone|ipod|ipad/i.test(platformSignal)) {
      docEl.setAttribute("data-translucent", "");
    }

    // Keep this display-only hint in sync with instance-storage.ts. No other
    // cache is selected until the Web session has been confirmed.
    var instance = null;
    if (!isDesktop) {
      try {
        var hint = sessionStorage.getItem("mailx.boot.instance");
        if (hint && /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i.test(hint)) instance = hint;
      } catch (_e) {}
    }
    function preference(key, valid) {
      if (instance) {
        try {
          var scoped = JSON.parse(localStorage.getItem(key + ".instance." + instance) || "null");
          if (scoped && valid(scoped)) return scoped;
        } catch (_e) {}
      }
      return JSON.parse(localStorage.getItem(key) || "null");
    }
    function validLocale(value) {
      return (value.language === "system" || value.language === "zh-CN" || value.language === "en" || value.language === "zh-TW" || value.language === "ja") &&
        (value.effectiveLocale === "zh-CN" || value.effectiveLocale === "en" || value.effectiveLocale === "zh-TW" || value.effectiveLocale === "ja");
    }
    function validTheme(value) {
      return value.theme === "light" || value.theme === "dark" || value.theme === "system";
    }

    var bootLocale = null;
    try {
      var cachedLang = preference("mailx.language", validLocale);
      if (cachedLang && validLocale(cachedLang)) {
        bootLocale = cachedLang.effectiveLocale;
      }
    } catch (_e1) {}

    if (!bootLocale) {
      var list =
        nav && nav.languages && nav.languages.length
          ? nav.languages
          : nav && nav.language
            ? [nav.language]
            : [];
      var first = String(list[0] || "").trim().split(/[.@]/)[0].replace(/_/g, "-").toLowerCase();
      var parts = first.split("-");
      if (parts[0] === "zh") {
        var rest = parts.slice(1);
        if (rest.indexOf("hant") >= 0) {
          bootLocale = "zh-TW";
        } else if (rest.indexOf("hans") >= 0) {
          bootLocale = "zh-CN";
        } else {
          var traditional = rest.indexOf("tw") >= 0 || rest.indexOf("hk") >= 0 || rest.indexOf("mo") >= 0;
          bootLocale = traditional ? "zh-TW" : "zh-CN";
        }
      } else if (parts[0] === "ja") {
        bootLocale = "ja";
      } else {
        bootLocale = "en";
      }
    }
    docEl.lang = bootLocale;

    var theme = "system";
    var appIcon = "dark";
    try {
      var cachedApp = preference("mailx.appearance", validTheme);
      if (cachedApp && validTheme(cachedApp)) {
        theme = cachedApp.theme;
      } else {
        var legacy = localStorage.getItem("mailx.theme");
        if (legacy === "light" || legacy === "dark") theme = legacy;
      }
      if (cachedApp && cachedApp.windowTranslucency === false) {
        docEl.setAttribute("data-opaque-canvas", "");
      }
      if (cachedApp && cachedApp.appIcon === "light") {
        appIcon = "light";
      }
    } catch (_e2) {}

    docEl.setAttribute("data-app-icon", appIcon);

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
