import { describe, expect, test } from "bun:test";

// eslint-disable-next-line @typescript-eslint/no-require-imports
const withMailxIos = require("../../plugins/with-mailx-ios.js") as ((
  config: Record<string, unknown>,
) => Record<string, unknown>) & {
  applyManualSigningToXcodeProject: (
    project: unknown,
    options: {
      projectName: string;
      teamId: string;
      profileSpecifier: string;
      codeSignIdentity?: string;
    },
  ) => unknown;
};

describe("with-mailx-ios manual signing plugin", () => {
  test("is a no-op when MAILX_IOS_TEAM_ID / MAILX_IOS_PROVISIONING_PROFILE_SPECIFIER are unset", () => {
    const prevTeam = process.env.MAILX_IOS_TEAM_ID;
    const prevProfile = process.env.MAILX_IOS_PROVISIONING_PROFILE_SPECIFIER;
    delete process.env.MAILX_IOS_TEAM_ID;
    delete process.env.MAILX_IOS_PROVISIONING_PROFILE_SPECIFIER;
    try {
      const sentinel = { name: "MailX" };
      expect(withMailxIos(sentinel)).toBe(sentinel);
    } finally {
      if (prevTeam !== undefined) process.env.MAILX_IOS_TEAM_ID = prevTeam;
      if (prevProfile !== undefined) {
        process.env.MAILX_IOS_PROVISIONING_PROFILE_SPECIFIER = prevProfile;
      }
    }
  });

  test("applies manual signing only to the app target Release configuration", () => {
    const debugCfg = {
      isa: "XCBuildConfiguration",
      name: "Debug",
      buildSettings: { PRODUCT_NAME: "MailX" } as Record<string, string>,
    };
    const releaseCfg = {
      isa: "XCBuildConfiguration",
      name: "Release",
      buildSettings: { PRODUCT_NAME: "MailX" } as Record<string, string>,
    };
    const podReleaseCfg = {
      isa: "XCBuildConfiguration",
      name: "Release",
      buildSettings: { PRODUCT_NAME: "ExpoConstants_privacy" } as Record<string, string>,
    };
    const projectSection = {
      PROJ1: {
        attributes: {
          TargetAttributes: {} as Record<string, Record<string, string>>,
        },
      },
      PROJ1_comment: "Project object",
    };
    const appTarget = {
      name: "MailX",
      productType: '"com.apple.product-type.application"',
      buildConfigurationList: "LIST_APP",
    };
    const fakeProject = {
      getTarget: (productType: string) =>
        productType === "com.apple.product-type.application"
          ? { uuid: "APP1", target: appTarget }
          : null,
      pbxXCConfigurationList: () => ({
        LIST_APP: {
          buildConfigurations: [{ value: "CFG_DBG" }, { value: "CFG_REL" }],
        },
        LIST_POD: {
          buildConfigurations: [{ value: "CFG_POD" }],
        },
      }),
      pbxXCBuildConfigurationSection: () => ({
        CFG_DBG: debugCfg,
        CFG_REL: releaseCfg,
        CFG_POD: podReleaseCfg,
      }),
      pbxProjectSection: () => projectSection,
    };

    withMailxIos.applyManualSigningToXcodeProject(fakeProject, {
      projectName: "MailX",
      teamId: "F738CM77MJ",
      profileSpecifier: "MailX Mobile App Store",
      codeSignIdentity: "Apple Distribution",
    });

    expect(releaseCfg.buildSettings.CODE_SIGN_STYLE).toBe("Manual");
    expect(releaseCfg.buildSettings.DEVELOPMENT_TEAM).toBe('"F738CM77MJ"');
    expect(releaseCfg.buildSettings.CODE_SIGN_IDENTITY).toBe('"Apple Distribution"');
    expect(releaseCfg.buildSettings['"CODE_SIGN_IDENTITY[sdk=iphoneos*]"']).toBe(
      '"Apple Distribution"',
    );
    expect(releaseCfg.buildSettings.PROVISIONING_PROFILE_SPECIFIER).toBe(
      '"MailX Mobile App Store"',
    );
    expect(projectSection.PROJ1.attributes.TargetAttributes.APP1).toEqual({
      DevelopmentTeam: '"F738CM77MJ"',
      ProvisioningStyle: "Manual",
    });
    expect(debugCfg.buildSettings.CODE_SIGN_STYLE).toBeUndefined();
    expect(podReleaseCfg.buildSettings.CODE_SIGN_STYLE).toBeUndefined();
    expect(podReleaseCfg.buildSettings.PROVISIONING_PROFILE_SPECIFIER).toBeUndefined();
  });
});
