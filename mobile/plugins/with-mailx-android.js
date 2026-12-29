const fs = require("node:fs");
const path = require("node:path");
const {
  AndroidConfig,
  withAndroidManifest,
  withAndroidStyles,
  withAppBuildGradle,
  withDangerousMod,
  withGradleProperties,
} = require("@expo/config-plugins");

const RUSTLS_MAVEN_URL =
  "https://github.com/rustls/rustls-platform-verifier/raw/maven-archive/android-release-support/maven/";
const DEFAULT_ARCHITECTURES = "arm64-v8a,x86_64";
const RELEASE_SIGNING_MARKER = "// mailx-release-signing";

const RELEASE_SIGNING_CONFIG_BLOCK = `        ${RELEASE_SIGNING_MARKER}
        release {
            def ksPath = System.getenv("MAILX_ANDROID_KEYSTORE_PATH")
            def ksPassword = System.getenv("MAILX_ANDROID_KEYSTORE_PASSWORD")
            def keyAliasVal = System.getenv("MAILX_ANDROID_KEY_ALIAS")
            def keyPasswordVal = System.getenv("MAILX_ANDROID_KEY_PASSWORD") ?: ksPassword
            if (ksPath && ksPassword && keyAliasVal && keyPasswordVal) {
                storeFile file(ksPath)
                storePassword ksPassword
                keyAlias keyAliasVal
                keyPassword keyPasswordVal
            }
        }`;

const RELEASE_SIGNING_GUARD = `
${RELEASE_SIGNING_MARKER}-guard
gradle.taskGraph.whenReady { taskGraph ->
    if (System.getenv("MAILX_REQUIRE_RELEASE_SIGNING") == "1") {
        def runningReleaseTask = gradle.startParameter.taskNames.any { it.toLowerCase().contains("release") }
        if (runningReleaseTask) {
            def ksPath = System.getenv("MAILX_ANDROID_KEYSTORE_PATH")
            def ksPassword = System.getenv("MAILX_ANDROID_KEYSTORE_PASSWORD")
            def keyAliasVal = System.getenv("MAILX_ANDROID_KEY_ALIAS")
            def keyPasswordVal = System.getenv("MAILX_ANDROID_KEY_PASSWORD") ?: ksPassword
            if (!ksPath || !ksPassword || !keyAliasVal || !keyPasswordVal || !file(ksPath).exists()) {
                throw new GradleException("MAILX_REQUIRE_RELEASE_SIGNING=1 requires valid MAILX_ANDROID_KEYSTORE_PATH, MAILX_ANDROID_KEYSTORE_PASSWORD, and MAILX_ANDROID_KEY_ALIAS.")
            }
        }
    }
}
`;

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
    const architectures =
      (process.env.MAILX_ANDROID_ARCHS || DEFAULT_ARCHITECTURES).trim() ||
      DEFAULT_ARCHITECTURES;
    upsertProperty(cfg.modResults, "android.extraMavenRepos", JSON.stringify(repos));
    upsertProperty(cfg.modResults, "reactNativeArchitectures", architectures);
    return cfg;
  });

  // Wire production release signing from environment variables while keeping
  // local debug-signed builds working out of the box.
  config = withAppBuildGradle(config, (cfg) => {
    if (cfg.modResults.language !== "groovy") {
      return cfg;
    }
    let contents = cfg.modResults.contents;
    if (!contents.includes(RELEASE_SIGNING_MARKER)) {
      const debugSigningAnchor =
        /signingConfigs\s*\{\s*debug\s*\{[\s\S]*?\n\s*\}/;
      if (!debugSigningAnchor.test(contents)) {
        throw new Error(
          "with-mailx-android: could not locate signingConfigs.debug block in android/app/build.gradle",
        );
      }
      contents = contents.replace(
        debugSigningAnchor,
        (match) => `${match}\n${RELEASE_SIGNING_CONFIG_BLOCK}`,
      );

      const releaseBuildTypeSigningAnchor =
        /(buildTypes\s*\{[\s\S]*?release\s*\{[\s\S]*?)signingConfig\s+signingConfigs\.debug/;
      if (!releaseBuildTypeSigningAnchor.test(contents)) {
        throw new Error(
          "with-mailx-android: could not locate buildTypes.release signingConfig in android/app/build.gradle",
        );
      }
      contents = contents.replace(
        releaseBuildTypeSigningAnchor,
        `$1signingConfig (System.getenv("MAILX_ANDROID_KEYSTORE_PATH") ? signingConfigs.release : signingConfigs.debug)`,
      );

      contents = `${contents.trimEnd()}\n${RELEASE_SIGNING_GUARD}`;
      cfg.modResults.contents = contents;
    }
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
