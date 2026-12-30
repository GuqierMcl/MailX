---
title: Install and update
description: Install MailX on macOS, Windows and Linux, and keep it up to date.
---

Choose the installer for your computer on the [download page](/en/download/), then open it to install.

## Installing on your system

### macOS

- Requires **macOS 11 or later**. **Apple silicon (M series)** and **Intel** use different installers. Not sure which you have? Click the Apple menu in the top-left corner → **About This Mac**, and check **Chip** or **Processor**.
- The macOS build is notarized by Apple and opens normally after download.
- If you use [Homebrew](https://brew.sh/), you can also install MailX from a terminal with `brew install --cask mailx` (it picks Apple silicon or Intel automatically).

### Windows

- Built for 64-bit Windows, available as a **standard installer** (recommended, with automatic in-app updates) and a **portable ZIP archive**.
- **x64** (Intel / AMD) and **ARM64** (Snapdragon and others) have separate downloads. Not sure which one? Open **Settings** → **System** → **About** and look at “System type”. ARM64 builds are offered from newer releases on.
- **Portable ZIP archive**: **extract the entire archive** to a regular writable folder (such as `D:\MailX`) before running `MailX.exe` — do not launch it directly from a ZIP preview window. The portable build stores all mail data, settings, and browser cache inside the adjacent `data` folder without writing autostart or default-mail registry entries. MailX still notifies you of new versions; upgrade by extracting the new executable files over the old ones while keeping `data`.
- If Windows shows a blue security prompt the first time you open it, click **More info** → **Run anyway**.

### Linux

Choose **x64** for 64-bit Intel, AMD, Hygon, or Zhaoxin processors, and **ARM64** for 64-bit ARM processors (such as Kunpeng or Phytium). Run `uname -m` in a terminal to check: `x86_64` means x64, and `aarch64` means ARM64.

Check the download page for formats available for your architecture. Linux builds support Ubuntu 22.04, Debian 12, Deepin 23, openKylin 2.0 (Kylin V11), or newer systems:

- **AppImage**: runs directly and supports automatic in-app updates. It bundles its own web rendering runtime, so it also works on distributions whose repositories omit that package. If launching does nothing on systems without FUSE 2, install `libfuse2` or start it with `--appimage-extract-and-run`.
- **deb**: for Debian, Ubuntu, Deepin, openKylin, and similar systems. Your package manager verifies the minimum system version during installation; MailX notifies you when a new version is out so you can install it manually.
- **rpm**: for Fedora, openSUSE, and RPM distributions that provide modern desktop webview libraries (such as openEuler 24.03 or Anolis OS 23). Your package manager verifies dependencies during installation; updates are installed manually when MailX notifies you.

## Keeping MailX up to date

MailX checks for new versions shortly after launch and while running. Manage updates under **Settings → About**.

- **Update source**: defaults to **GitHub**, with **CNB** available as a mirror; MailX falls back to the other source if the selected one is unreachable. Release notes and project links always stay on GitHub.
- **Automatic updates (default)**: once an update is downloaded, choose **Restart now**, or keep working and let it install the next time you quit MailX completely. MailX never restarts on its own.
- **Manual checks**: click **Check for updates** at any time. If you turn off automatic updates, you can read the release notes first and choose when to download.

:::note
Closing the window while keeping MailX in the background does not install an update — quit the app completely to finish upgrading. On macOS, upgrading from an older unsigned build to a signed one asks for Keychain access once; choose **Always Allow**.
:::

Want to keep a backup before upgrading? See [how to back up your local data](/en/docs/troubleshooting/#where-is-my-data-stored-how-do-i-back-it-up). Want to run MailX on your own server or NAS and open it in a browser? See [Self-hosting quick start](/en/docs/self-hosting/).
