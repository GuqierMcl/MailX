const { IOSConfig, withXcodeProject } = require("@expo/config-plugins");

function quoteSetting(value) {
  const trimmed = String(value).replace(/^["']|["']$/g, "");
  return `"${trimmed}"`;
}

function unquoteSetting(value) {
  return String(value ?? "").replace(/^["']|["']$/g, "");
}

/**
 * Configures manual App Store code signing exclusively on the application
 * target's Release build configuration so CocoaPods targets remain untouched.
 */
function applyManualSigningToXcodeProject(
  project,
  {
    projectName,
    teamId,
    profileSpecifier,
    codeSignIdentity = "Apple Distribution",
    buildConfiguration = "Release",
  },
) {
  const { uuid: nativeTargetId, target: nativeTarget } =
    IOSConfig.XcodeUtils.getApplicationNativeTarget({
      project,
      projectName,
    });

  const quotedTeamId = quoteSetting(teamId);
  const quotedIdentity = quoteSetting(codeSignIdentity);
  const quotedProfile = quoteSetting(profileSpecifier);

  const configs = IOSConfig.XcodeUtils.getBuildConfigurationsForListId(
    project,
    nativeTarget.buildConfigurationList,
  );
  let matched = 0;
  for (const [, item] of configs) {
    if (unquoteSetting(item.name) !== buildConfiguration) continue;
    item.buildSettings.CODE_SIGN_STYLE = "Manual";
    item.buildSettings.DEVELOPMENT_TEAM = quotedTeamId;
    item.buildSettings.CODE_SIGN_IDENTITY = quotedIdentity;
    item.buildSettings['"CODE_SIGN_IDENTITY[sdk=iphoneos*]"'] = quotedIdentity;
    item.buildSettings.PROVISIONING_PROFILE_SPECIFIER = quotedProfile;
    matched += 1;
  }
  if (matched === 0) {
    throw new Error(
      `with-mailx-ios: build configuration "${buildConfiguration}" not found on target "${projectName}"`,
    );
  }

  for (const [, item] of Object.entries(
    IOSConfig.XcodeUtils.getProjectSection(project),
  ).filter(IOSConfig.XcodeUtils.isNotComment)) {
    item.attributes = item.attributes || {};
    item.attributes.TargetAttributes = item.attributes.TargetAttributes || {};
    item.attributes.TargetAttributes[nativeTargetId] = {
      ...(item.attributes.TargetAttributes[nativeTargetId] || {}),
      DevelopmentTeam: quotedTeamId,
      ProvisioningStyle: "Manual",
    };
  }

  return project;
}

function withMailxIos(config) {
  const teamId = process.env.MAILX_IOS_TEAM_ID?.trim();
  const profileSpecifier =
    process.env.MAILX_IOS_PROVISIONING_PROFILE_SPECIFIER?.trim();
  if (!teamId || !profileSpecifier) {
    return config;
  }
  const codeSignIdentity =
    process.env.MAILX_IOS_CODE_SIGN_IDENTITY?.trim() || "Apple Distribution";

  return withXcodeProject(config, (cfg) => {
    const projectName =
      cfg.modRequest.projectName ||
      IOSConfig.XcodeUtils.getProjectName(cfg.modRequest.projectRoot);
    applyManualSigningToXcodeProject(cfg.modResults, {
      projectName,
      teamId,
      profileSpecifier,
      codeSignIdentity,
      buildConfiguration: "Release",
    });
    return cfg;
  });
}

withMailxIos.applyManualSigningToXcodeProject = applyManualSigningToXcodeProject;
module.exports = withMailxIos;
