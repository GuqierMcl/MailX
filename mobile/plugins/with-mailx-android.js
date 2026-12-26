const fs = require("node:fs");
const path = require("node:path");
const {
  AndroidConfig,
  withAndroidManifest,
  withAndroidStyles,
  withDangerousMod,
  withGradleProperties,
} = require("@expo/config-plugins");

const RUSTLS_MAVEN_URL =
  "https://github.com/rustls/rustls-platform-verifier/raw/maven-archive/android-release-support/maven/";
const DEFAULT_ARCHITECTURES = "arm64-v8a,x86_64";

const SPLASH_BRANDING_XML = `<?xml version="1.0" encoding="utf-8"?>
<layer-list xmlns:android="http://schemas.android.com/apk/res/android">
  <item android:width="200dp" android:height="80dp">
    <shape android:shape="rectangle">
      <solid android:color="@android:color/transparent" />
    </shape>
  </item>
  <item
    android:width="74dp"
    android:height="25dp"
    android:gravity="center"
    android:drawable="@drawable/mailx_wordmark" />
</layer-list>
`;

function upsertProperty(modResults, key, value) {
  const existing = modResults.find(
    (item) => item.type === "property" && item.key === key,
  );
  if (existing) {
    existing.value = value;
  } else {
    modResults.push({ type: "property", key, value });
  }
}

module.exports = function withMailxAndroid(config) {
  config = withGradleProperties(config, (cfg) => {
    const existingReposProp = cfg.modResults.find(
      (item) => item.type === "property" && item.key === "android.extraMavenRepos",
    );
    let repos = [];
    if (existingReposProp && typeof existingReposProp.value === "string") {
      try {
        const parsed = JSON.parse(existingReposProp.value);
        if (Array.isArray(parsed)) {
          repos = parsed;
        }
      } catch {
        repos = [];
      }
    }
    if (!repos.some((entry) => entry && entry.url === RUSTLS_MAVEN_URL)) {
      repos.push({ url: RUSTLS_MAVEN_URL });
    }
    upsertProperty(cfg.modResults, "android.extraMavenRepos", JSON.stringify(repos));
    upsertProperty(cfg.modResults, "reactNativeArchitectures", DEFAULT_ARCHITECTURES);
    return cfg;
  });

  // Disable Android Auto Backup and device-to-device transfer so local mail
  // databases and AndroidKeyStore-bound ciphertexts remain strictly on-device.
  config = withAndroidManifest(config, (cfg) => {
    const app = AndroidConfig.Manifest.getMainApplicationOrThrow(cfg.modResults);
    app.$["android:allowBackup"] = "false";
    app.$["android:fullBackupContent"] = "false";
    app.$["android:dataExtractionRules"] = "@xml/mailx_data_extraction_rules";
    return cfg;
  });

  // Attach official bottom MailX wordmark branding to Android 12+ native SplashScreen.
  config = withAndroidStyles(config, (cfg) => {
    const resources = cfg.modResults.resources;
    resources.$ = {
      ...(resources.$ || {}),
      "xmlns:tools": "http://schemas.android.com/tools",
    };
    const styles = resources.style || [];
    const splashStyle = styles.find(
      (entry) => entry.$ && entry.$.name === "Theme.App.SplashScreen",
    );
    if (splashStyle) {
      const items = splashStyle.item || [];
      const attrName = "android:windowSplashScreenBrandingImage";
      const existing = items.find((item) => item.$ && item.$.name === attrName);
      if (existing) {
        existing.$["tools:targetApi"] = "s";
        existing._ = "@drawable/splashscreen_branding";
      } else {
        items.push({
          $: {
            name: attrName,
            "tools:targetApi": "s",
          },
          _: "@drawable/splashscreen_branding",
        });
      }
      splashStyle.item = items;
    }
    return cfg;
  });

  config = withDangerousMod(config, [
    "android",
    async (cfg) => {
      const projectRoot = cfg.modRequest.projectRoot;
      const resRoot = path.join(projectRoot, "android/app/src/main/res");
      const brandingRoot = path.resolve(projectRoot, "../branding/png");

      const lightTarget = path.join(
        resRoot,
        "drawable-xxxhdpi/mailx_wordmark.png",
      );
      const darkTarget = path.join(
        resRoot,
        "drawable-night-xxxhdpi/mailx_wordmark.png",
      );
      const brandingXmlTarget = path.join(
        resRoot,
        "drawable/splashscreen_branding.xml",
      );

      await fs.promises.mkdir(path.dirname(lightTarget), { recursive: true });
      await fs.promises.mkdir(path.dirname(darkTarget), { recursive: true });
      await fs.promises.mkdir(path.dirname(brandingXmlTarget), {
        recursive: true,
      });

      await fs.promises.copyFile(
        path.join(brandingRoot, "wordmark-black-512.png"),
        lightTarget,
      );
      await fs.promises.copyFile(
        path.join(brandingRoot, "wordmark-white-512.png"),
        darkTarget,
      );
      await fs.promises.writeFile(brandingXmlTarget, SPLASH_BRANDING_XML, "utf8");

      return cfg;
    },
  ]);

  return config;
};
