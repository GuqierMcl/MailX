Pod::Spec.new do |s|
  s.name             = 'MailxCoreBridge'
  s.version          = '0.1.0'
  s.summary          = 'MailX mobile C-ABI bridge to mailx-core'
  s.description      = 'Links MailxMobileFfi.xcframework into Expo Modules with Keychain SecretStore, QuickLook attachment preview, and isolated WKWebView'
  s.author           = 'GuqierMcl'
  s.homepage         = 'https://mailxapp.com'
  s.platforms        = { :ios => '16.0' }
  s.source           = { git: '' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'

  s.source_files = "**/*.{h,m,mm,swift}"
  s.vendored_frameworks = "MailxMobileFfi.xcframework"
  s.libraries = "resolv"
  s.frameworks = "AuthenticationServices", "Security", "SystemConfiguration", "CoreFoundation", "WebKit", "QuickLook"

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'SWIFT_COMPILATION_MODE' => 'wholemodule',
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'x86_64'
  }
end
