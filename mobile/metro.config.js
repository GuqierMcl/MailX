const path = require("node:path");
const { getDefaultConfig } = require("expo/metro-config");

const projectRoot = __dirname;
const repoRoot = path.resolve(projectRoot, "..");

const config = getDefaultConfig(projectRoot);

// Watch shared root assets (i18n catalogs, ts-rs generated DTOs, official provider logos, branding)
// without pulling desktop/website node_modules into Metro.
config.watchFolders = [
  path.resolve(repoRoot, "locales"),
  path.resolve(repoRoot, "frontend/src/generated"),
  path.resolve(repoRoot, "frontend/src/lib"),
  path.resolve(repoRoot, "frontend/src/assets/providers"),
  path.resolve(repoRoot, "branding/mobile"),
  path.resolve(repoRoot, "branding/png"),
];

config.resolver.nodeModulesPaths = [path.resolve(projectRoot, "node_modules")];

config.resolver.extraNodeModules = {
  "@": path.resolve(projectRoot, "src"),
  "@mailx/generated": path.resolve(repoRoot, "frontend/src/generated"),
  "@mailx/frontend-lib": path.resolve(repoRoot, "frontend/src/lib"),
  "@mailx/locales": path.resolve(repoRoot, "locales"),
  "@mailx/provider-assets": path.resolve(repoRoot, "frontend/src/assets/providers"),
  "@mailx/branding-png": path.resolve(repoRoot, "branding/png"),
};

module.exports = config;
