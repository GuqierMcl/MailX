const mobilePkg = require("./package.json");
const { resolveMobileBuildMetadata } = require("./version-utils");

module.exports = () => {
  const meta = resolveMobileBuildMetadata(mobilePkg.version, process.env);

  return {
    name: "MailX",
    slug: "mailx",
    scheme: "mailx",
    version: meta.version,
    orientation: "portrait",
    userInterfaceStyle: "automatic",
    icon: "../branding/mobile/ios/AppIcon-512@2x.png",
    ios: {
      supportsTablet: true,
      bundleIdentifier: "com.mailxapp.mobile",
      // Apple App Store Connect requires numeric CFBundleShortVersionString (X.Y.Z).
      version: meta.marketingVersion,
      buildNumber: String(meta.buildCode),
      infoPlist: {
        ITSAppUsesNonExemptEncryption: false,
        CFBundleAllowMixedLocalizations: true,
        NSPhotoLibraryUsageDescription:
          "Allow MailX to choose photos and images from your library to attach or embed when composing emails.",
      },
    },
    android: {
      package: "com.mailxapp.mobile",
      version: meta.version,
      versionCode: meta.buildCode,
      adaptiveIcon: {
        foregroundImage:
          "../branding/mobile/android/mipmap-xxxhdpi/ic_launcher_foreground.png",
        backgroundImage:
          "../branding/mobile/android/mipmap-xxxhdpi/ic_launcher_background.png",
        monochromeImage:
          "../branding/mobile/android/mipmap-xxxhdpi/ic_launcher_monochrome.png",
      },
    },
    plugins: [
      "expo-router",
      "expo-localization",
      "./plugins/with-mailx-android",
      "./plugins/with-mailx-ios",
      [
        "expo-splash-screen",
        {
          backgroundColor: "#FFFFFF",
          image: "../branding/png/mark-black-512.png",
          imageWidth: 88,
          dark: {
            backgroundColor: "#171717",
            image: "../branding/png/mark-white-512.png",
          },
        },
      ],
    ],
    experiments: {
      typedRoutes: true,
    },
    extra: {
      mobileVersion: meta.version,
      marketingVersion: meta.marketingVersion,
      buildCode: meta.buildCode,
    },
  };
};
