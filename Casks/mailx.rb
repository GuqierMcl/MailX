cask "mailx" do
  arch arm: "arm64", intel: "x64"

  version "0.6.1"
  sha256 arm:   "a0d107777fbbeecff72d2cc9632bfb3b7280955a57938dd7af8db2f7bbf27630",
         intel: "59d9bc53058de0f05a11f7fece28ee1fdf14b55484519e13bcef1bb7e5047f44"

  url "https://github.com/GuqierMcl/MailX/releases/download/v#{version}/MailX_#{version}_macos-#{arch}.dmg"
  name "MailX"
  desc "Local-first, AI-native email client"
  homepage "https://github.com/GuqierMcl/MailX"

  livecheck do
    url :homepage
    strategy :github_latest
  end

  auto_updates true
  depends_on :macos

  app "MailX.app"

  zap trash: [
    "~/Library/Application Support/com.mailxapp.desktop",
    "~/Library/Application Support/MailX",
    "~/Library/Caches/com.mailxapp.desktop",
    "~/Library/Caches/MailX",
    "~/Library/LaunchAgents/com.mailxapp.desktop.autostart.plist",
    "~/Library/Preferences/com.mailxapp.desktop.plist",
    "~/Library/Saved Application State/com.mailxapp.desktop.savedState",
    "~/Library/WebKit/com.mailxapp.desktop",
  ]
end
