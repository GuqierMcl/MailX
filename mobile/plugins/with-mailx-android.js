const {
  AndroidConfig,
  withAndroidManifest,
  withGradleProperties,
} = require("@expo/config-plugins");

const RUSTLS_MAVEN_URL =
  "https://github.com/rustls/rustls-platform-verifier/raw/maven-archive/android-release-support/maven/";
const DEFAULT_ARCHITECTURES = "arm64-v8a,x86_64";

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

  return config;
};
