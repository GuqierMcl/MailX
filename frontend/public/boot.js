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

    var bootLocale = null;
    try {
      var cachedLang = JSON.parse(localStorage.getItem("mailx.language") || "null");
      if (cachedLang && (cachedLang.effectiveLocale === "zh-CN" || cachedLang.effectiveLocale === "en")) {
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
      var first = String(list[0] || "").trim().replace(/_/g, "-").toLowerCase();
      bootLocale = first === "zh" || first.indexOf("zh-") === 0 ? "zh-CN" : "en";
    }
    docEl.lang = bootLocale;

    var theme = "system";
    var appIcon = "dark";
    try {
      var cachedApp = JSON.parse(localStorage.getItem("mailx.appearance") || "null");
      if (cachedApp && (cachedApp.theme === "light" || cachedApp.theme === "dark" || cachedApp.theme === "system")) {
        theme = cachedApp.theme;
      } else {
        var legacy = localStorage.getItem("mailx.theme");
        if (legacy === "light" || legacy === "dark") theme = legacy;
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
