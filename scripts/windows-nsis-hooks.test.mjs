import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const HOOKS_PATH = fileURLToPath(new URL("../desktop/windows/hooks.nsh", import.meta.url));
const HOOKS_SOURCE = readFileSync(HOOKS_PATH, "utf8");

// Symbols defined by Tauri's `installer.nsi` *after* `!include "{{installer_hooks}}"`.
// Any top-level `!define` for these in `hooks.nsh` aborts `makensis` with
// `!define: "<NAME>" already defined!` during `tauri build`.
const TAURI_POST_INCLUDE_DEFINES = new Set([
  "WEBVIEW2APPGUID",
  "MANUFACTURER",
  "PRODUCTNAME",
  "VERSION",
  "VERSIONWITHBUILD",
  "HOMEPAGE",
  "INSTALLMODE",
  "LICENSE",
  "INSTALLERICON",
  "SIDEBARIMAGE",
  "HEADERIMAGE",
  "UNINSTALLERICON",
  "UNINSTALLERHEADERIMAGE",
  "MAINBINARYNAME",
  "MAINBINARYSRCPATH",
  "BUNDLEID",
  "COPYRIGHT",
  "OUTFILE",
  "ARCH",
  "ADDITIONALPLUGINSPATH",
  "ALLOWDOWNGRADES",
  "DISPLAYLANGUAGESELECTOR",
  "INSTALLWEBVIEW2MODE",
  "WEBVIEW2INSTALLERARGS",
  "WEBVIEW2BOOTSTRAPPERPATH",
  "WEBVIEW2INSTALLERPATH",
  "MINIMUMWEBVIEW2VERSION",
  "UNINSTKEY",
  "MANUKEY",
  "MANUPRODUCTKEY",
  "UNINSTALLERSIGNCOMMAND",
  "ESTIMATEDSIZE",
  "STARTMENUFOLDER",
]);

function extractMacro(source, name) {
  const pattern = new RegExp(`!macro\\s+${name}\\b[\\s\\S]*?!macroend`, "m");
  const match = source.match(pattern);
  return match ? match[0] : null;
}

function findTopLevelDefines(source) {
  const defines = [];
  let inMacro = false;
  for (const rawLine of source.split(/\r?\n/)) {
    const line = rawLine.replace(/^\s*(;.*|#.*)$/, "").trim();
    if (!line) continue;
    if (/^!macro\b/i.test(line)) {
      inMacro = true;
      continue;
    }
    if (/^!macroend\b/i.test(line)) {
      inMacro = false;
      continue;
    }
    if (!inMacro) {
      const match = line.match(/^!define\s+(?:\/\S+\s+)*([A-Za-z_][A-Za-z0-9_]*)/i);
      if (match) {
        defines.push(match[1]);
      }
    }
  }
  return defines;
}

function findMakensis() {
  const onPath = Bun.which("makensis");
  if (onPath) return onPath;

  const candidates = [];
  if (process.env.LOCALAPPDATA) {
    candidates.push(join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"));
  }
  if (process.env["ProgramFiles(x86)"]) {
    candidates.push(join(process.env["ProgramFiles(x86)"], "NSIS", "makensis.exe"));
  }
  candidates.push("C:\\Program Files (x86)\\NSIS\\makensis.exe");

  return candidates.find((candidate) => existsSync(candidate)) ?? null;
}

describe("desktop/windows/hooks.nsh", () => {
  test("never defines Tauri installer.nsi symbols at top level", () => {
    const topLevelDefines = findTopLevelDefines(HOOKS_SOURCE);
    const collisions = topLevelDefines.filter((name) => TAURI_POST_INCLUDE_DEFINES.has(name));
    expect(collisions).toEqual([]);
  });

  test("NSIS_HOOK_PREINSTALL migrates legacy custom install dir only in non-interactive modes", () => {
    const preinstall = extractMacro(HOOKS_SOURCE, "NSIS_HOOK_PREINSTALL");
    expect(preinstall).not.toBeNull();
    expect(preinstall).toContain("$UpdateMode = 1");
    expect(preinstall).toContain("$PassiveMode = 1");
    expect(preinstall).toContain("${Silent}");
    expect(preinstall).toContain('ReadRegStr $R8 SHCTX "${MANUPRODUCTKEY}" ""');
    expect(preinstall).toContain('ReadRegStr $R9 SHCTX "Software\\mailxapp\\${PRODUCTNAME}" ""');
    expect(preinstall).toContain('${FileExists} "$R9\\*.*"');
    expect(preinstall).toContain('StrCpy $INSTDIR "$R9"');
    expect(preinstall).toContain('SetOutPath "$INSTDIR"');
  });

  test("NSIS_HOOK_POSTINSTALL preserves mailto registration, cleans legacy key, and refreshes existing shortcuts and autostart", () => {
    const postinstall = extractMacro(HOOKS_SOURCE, "NSIS_HOOK_POSTINSTALL");
    const helper = extractMacro(HOOKS_SOURCE, "_MailXRefreshShortcutIfExists");
    expect(postinstall).not.toBeNull();
    expect(helper).not.toBeNull();

    // Default Programs mailto handler without touching shared `Software\Classes\mailto`.
    expect(postinstall).toContain('"Software\\Classes\\MailX.mailto"');
    expect(postinstall).toContain('"Software\\Clients\\Mail\\MailX\\Capabilities\\URLAssociations" "mailto" "MailX.mailto"');
    expect(postinstall).not.toMatch(/(?:WriteReg\w+|DeleteReg\w+)\s+[^\r\n]*"Software\\Classes\\mailto"/i);

    // Legacy publisher key cleanup.
    expect(postinstall).toContain('DeleteRegKey SHCTX "Software\\mailxapp\\${PRODUCTNAME}"');
    expect(postinstall).toContain('DeleteRegKey /ifempty SHCTX "Software\\mailxapp"');

    // Shortcut refresh is strictly gated on existing `.lnk` files and preserves AppUserModelId.
    expect(helper).toContain("${If} ${FileExists}");
    expect(helper).toContain('CreateShortcut "${ShortcutPath}" "$INSTDIR\\${MAINBINARYNAME}.exe"');
    expect(helper).toContain("!ifmacrodef SetLnkAppUserModelId");
    expect(helper).toContain('!insertmacro SetLnkAppUserModelId "${ShortcutPath}"');
    expect(postinstall).toContain('SetOutPath "$INSTDIR"');
    expect(postinstall).toContain('"$SMPROGRAMS\\${PRODUCTNAME}.lnk"');
    expect(postinstall).toContain('"$DESKTOP\\${PRODUCTNAME}.lnk"');

    // Autostart path refresh only when already enabled, without touching StartupApproved.
    expect(postinstall).toContain(
      'ReadRegStr $R8 HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Run" "com.mailxapp.desktop.autostart"',
    );
    expect(postinstall).toContain("${If} $R8 != \"\"");
    expect(postinstall).toContain(
      'WriteRegStr HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Run" "com.mailxapp.desktop.autostart" \'"$INSTDIR\\${MAINBINARYNAME}.exe" --mailx-autostart\'',
    );
    expect(postinstall).not.toMatch(/(?:WriteReg\w+|DeleteReg\w+)\s+[^\r\n]*StartupApproved/i);
  });

  test("NSIS_HOOK_POSTUNINSTALL removes only MailX-owned keys and never touches shared mailto", () => {
    const postuninstall = extractMacro(HOOKS_SOURCE, "NSIS_HOOK_POSTUNINSTALL");
    expect(postuninstall).not.toBeNull();
    expect(postuninstall).toContain('DeleteRegValue SHCTX "Software\\RegisteredApplications" "MailX"');
    expect(postuninstall).toContain('DeleteRegKey SHCTX "Software\\Clients\\Mail\\MailX"');
    expect(postuninstall).toContain('DeleteRegKey SHCTX "Software\\Classes\\MailX.mailto"');
    expect(postuninstall).toContain('DeleteRegKey SHCTX "Software\\mailxapp\\${PRODUCTNAME}"');
    expect(postuninstall).not.toMatch(/DeleteReg\w+\s+[^\r\n]*"Software\\Classes\\mailto"/i);
  });

  const makensis = findMakensis();
  test.if(makensis !== null)("compiles cleanly with makensis -WX in Tauri installer.nsi order", () => {
    const workdir = mkdtempSync(join(tmpdir(), "mailx-nsis-hooks-"));
    try {
      for (const startMenuFolder of ["", "MailX"]) {
        const scriptPath = join(workdir, `harness-${startMenuFolder || "root"}.nsi`);
        const outFile = join(workdir, `out-${startMenuFolder || "root"}.exe`);
        const nsi = [
          "Unicode true",
          `!include "${HOOKS_PATH}"`,
          '!define MANUFACTURER "MailX"',
          '!define PRODUCTNAME "MailX"',
          '!define MAINBINARYNAME "mailx-desktop"',
          '!define BUNDLEID "com.mailxapp.desktop"',
          '!define MANUKEY "Software\\${MANUFACTURER}"',
          '!define MANUPRODUCTKEY "${MANUKEY}\\${PRODUCTNAME}"',
          `!define STARTMENUFOLDER "${startMenuFolder}"`,
          "Var PassiveMode",
          "Var UpdateMode",
          "Var AppStartMenuFolder",
          `OutFile "${outFile}"`,
          'InstallDir "$LOCALAPPDATA\\${PRODUCTNAME}"',
          "!macro SetLnkAppUserModelId shortcut",
          '  DetailPrint "${shortcut}"',
          "!macroend",
          "Section Install",
          "  StrCpy $PassiveMode 0",
          "  StrCpy $UpdateMode 0",
          '  StrCpy $AppStartMenuFolder "MailX"',
          "  SetShellVarContext current",
          "  SetOutPath $INSTDIR",
          "  !insertmacro NSIS_HOOK_PREINSTALL",
          '  WriteUninstaller "$INSTDIR\\uninstall.exe"',
          "  !insertmacro NSIS_HOOK_POSTINSTALL",
          "SectionEnd",
          'Section "Uninstall"',
          "  SetShellVarContext current",
          "  !insertmacro NSIS_HOOK_POSTUNINSTALL",
          "SectionEnd",
          "",
        ].join("\n");

        writeFileSync(scriptPath, nsi, "utf8");
        const result = spawnSync(makensis, ["-WX", "-V2", scriptPath], {
          encoding: "utf8",
        });
        expect(
          result.status,
          `makensis failed for STARTMENUFOLDER="${startMenuFolder}":\nstdout:\n${result.stdout}\nstderr:\n${result.stderr}`,
        ).toBe(0);
      }
    } finally {
      rmSync(workdir, { recursive: true, force: true });
    }
  });
});
