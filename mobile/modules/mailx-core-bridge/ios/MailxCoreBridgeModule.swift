import AuthenticationServices
import ExpoModulesCore
import Foundation
import MailxMobileFfi
import QuickLook
import UIKit

private final class ModuleHolder: @unchecked Sendable {
  static let shared = ModuleHolder()
  private let lock = NSLock()
  private weak var module: MailxCoreBridgeModule?

  func set(_ module: MailxCoreBridgeModule?) {
    lock.lock()
    defer { lock.unlock() }
    self.module = module
  }

  func current() -> MailxCoreBridgeModule? {
    lock.lock()
    defer { lock.unlock() }
    return module
  }
}

private let mailxEventTrampoline: MailxEventCallback = { ptr in
  guard let ptr else { return }
  let json = String(cString: ptr)
  ModuleHolder.shared.current()?.sendEvent("onCoreEvent", ["json": json])
}

private func consumeRustString(_ ptr: UnsafeMutablePointer<CChar>?) throws -> String {
  guard let ptr else {
    throw NSError(
      domain: "MailxCoreBridge",
      code: -1,
      userInfo: [NSLocalizedDescriptionKey: "Rust FFI returned a null pointer"]
    )
  }
  defer { mailx_string_free(ptr) }
  return String(cString: ptr)
}

private func defaultMailxDataDir() throws -> URL {
  let appSupport = try FileManager.default.url(
    for: .applicationSupportDirectory,
    in: .userDomainMask,
    appropriateFor: nil,
    create: true
  )
  var mailxDir = appSupport.appendingPathComponent("mailx", isDirectory: true)
  try FileManager.default.createDirectory(
    at: mailxDir,
    withIntermediateDirectories: true,
    attributes: nil
  )
  var resourceValues = URLResourceValues()
  resourceValues.isExcludedFromBackup = true
  try? mailxDir.setResourceValues(resourceValues)
  return mailxDir
}

private func resolveAllowedExportCacheFile(path: String, dataDir: URL?) -> URL? {
  let baseDir: URL
  if let dataDir {
    baseDir = dataDir
  } else if let fallback = try? defaultMailxDataDir() {
    baseDir = fallback
  } else {
    return nil
  }
  let allowedRoot = baseDir
    .appendingPathComponent("attachment-cache", isDirectory: true)
    .resolvingSymlinksInPath()
    .standardizedFileURL
  let candidate = URL(fileURLWithPath: path)
    .resolvingSymlinksInPath()
    .standardizedFileURL
  let rootPrefix = allowedRoot.path.hasSuffix("/") ? allowedRoot.path : allowedRoot.path + "/"
  guard candidate.path.hasPrefix(rootPrefix) else {
    return nil
  }
  var isDirectory: ObjCBool = false
  guard FileManager.default.fileExists(atPath: candidate.path, isDirectory: &isDirectory),
    !isDirectory.boolValue
  else {
    return nil
  }
  return candidate
}

private func topViewController() -> UIViewController? {
  let scenes = UIApplication.shared.connectedScenes
    .compactMap { $0 as? UIWindowScene }
    .filter { $0.activationState == .foregroundActive || $0.activationState == .foregroundInactive }
  let root = scenes.first?.windows.first(where: { $0.isKeyWindow })?.rootViewController
    ?? scenes.first?.windows.first?.rootViewController
  var current = root
  while let presented = current?.presentedViewController {
    current = presented
  }
  return current
}

private final class SingleFilePreviewDataSource: NSObject, QLPreviewControllerDataSource {
  let fileURL: URL

  init(fileURL: URL) {
    self.fileURL = fileURL
  }

  func numberOfPreviewItems(in controller: QLPreviewController) -> Int {
    1
  }

  func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem {
    fileURL as NSURL
  }
}

private final class WebAuthContextProvider: NSObject, ASWebAuthenticationPresentationContextProviding {
  func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
    let scenes = UIApplication.shared.connectedScenes
      .compactMap { $0 as? UIWindowScene }
    let activeScene = scenes.first(where: { $0.activationState == .foregroundActive })
      ?? scenes.first(where: { $0.activationState == .foregroundInactive })
      ?? scenes.first
    if let keyWindow = activeScene?.windows.first(where: { $0.isKeyWindow }) {
      return keyWindow
    }
    if let firstWindow = activeScene?.windows.first {
      return firstWindow
    }
    return UIWindow()
  }
}

public class MailxCoreBridgeModule: Module {
  private var previewDataSource: SingleFilePreviewDataSource?
  private let rpcQueue = DispatchQueue(
    label: "com.mailxapp.mobile.rpc",
    qos: .userInitiated,
    attributes: .concurrent
  )
  private let backgroundRpcQueue = DispatchQueue(
    label: "com.mailxapp.mobile.rpc.bg",
    qos: .utility,
    attributes: .concurrent
  )
  private let lifecycleQueue = DispatchQueue(
    label: "com.mailxapp.mobile.lifecycle",
    qos: .userInitiated
  )
  private var activeWebAuthSession: ASWebAuthenticationSession?
  private var activeWebAuthPromise: Promise?
  private var activeWebAuthToken: UInt64 = 0
  private let webAuthContextProvider = WebAuthContextProvider()
  private var activeBgTask: UIBackgroundTaskIdentifier = .invalid
  private let activeDataDirLock = NSLock()
  private var activeDataDir: URL?

  private static let forbiddenCallbackSchemes: Set<String> = [
    "http",
    "https",
    "file",
    "javascript",
    "data",
    "about",
    "blob"
  ]

  private static func isValidCustomCallbackScheme(_ scheme: String) -> Bool {
    guard let first = scheme.first, first.isASCII, first.isLetter else {
      return false
    }
    guard !forbiddenCallbackSchemes.contains(scheme) else {
      return false
    }
    return scheme.allSatisfy {
      $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "+" || $0 == "-" || $0 == ".")
    }
  }

  private func cancelPendingWebAuthOnMain() {
    if let session = self.activeWebAuthSession {
      self.activeWebAuthSession = nil
      session.cancel()
    }
    if let pending = self.activeWebAuthPromise {
      self.activeWebAuthPromise = nil
      pending.resolve(["type": "cancel"])
    }
  }

  private func getActiveDataDir() -> URL? {
    activeDataDirLock.lock()
    defer { activeDataDirLock.unlock() }
    return activeDataDir
  }

  private func setActiveDataDir(_ url: URL) {
    activeDataDirLock.lock()
    activeDataDir = url
    activeDataDirLock.unlock()
  }

  public func definition() -> ModuleDefinition {
    Name("MailxCoreBridge")

    Events("onCoreEvent")

    OnCreate {
      ModuleHolder.shared.set(self)
      mailx_set_secret_store(
        mailxKeychainGet,
        mailxKeychainSet,
        mailxKeychainDelete,
        mailxKeychainFreeString
      )
      mailx_set_event_listener(mailxEventTrampoline)
    }

    OnDestroy {
      if Thread.isMainThread {
        self.cancelPendingWebAuthOnMain()
      } else {
        DispatchQueue.main.async {
          self.cancelPendingWebAuthOnMain()
        }
      }
      mailx_set_event_listener(nil)
      ModuleHolder.shared.set(nil)
    }

    AsyncFunction("initCore") { (dataDir: String?, promise: Promise) in
      self.lifecycleQueue.async {
        do {
          let targetURL: URL
          if let dataDir, !dataDir.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            targetURL = URL(fileURLWithPath: dataDir, isDirectory: true)
          } else {
            targetURL = try defaultMailxDataDir()
          }
          self.setActiveDataDir(targetURL)
          let result = try targetURL.path.withCString { cPath in
            try consumeRustString(mailx_init(cPath))
          }
          promise.resolve(result)
        } catch {
          promise.reject("MAILX_INIT_ERROR", error.localizedDescription)
        }
      }
    }

    AsyncFunction("shutdownCore") { (promise: Promise) in
      self.lifecycleQueue.async {
        do {
          let result = try consumeRustString(mailx_shutdown())
          promise.resolve(result)
        } catch {
          promise.reject("MAILX_SHUTDOWN_ERROR", error.localizedDescription)
        }
      }
    }

    AsyncFunction("invoke") { (command: String, payloadJson: String, promise: Promise) in
      let targetQueue =
        (command == "avatars_get" || command == "emails_request_previews")
        ? self.backgroundRpcQueue
        : self.rpcQueue
      targetQueue.async {
        do {
          let result = try command.withCString { cCommand in
            try payloadJson.withCString { cPayload in
              try consumeRustString(mailx_invoke(cCommand, cPayload))
            }
          }
          promise.resolve(result)
        } catch {
          promise.reject("MAILX_INVOKE_ERROR", error.localizedDescription)
        }
      }
    }

    Function("copyToClipboard") { (text: String) in
      DispatchQueue.main.async {
        UIPasteboard.general.string = text
      }
    }

    Function("copySensitiveToClipboard") { (text: String) in
      DispatchQueue.main.async {
        let expiresAt = Date().addingTimeInterval(120)
        UIPasteboard.general.setItems(
          [[UIPasteboard.typeAutomatic: text]],
          options: [
            .localOnly: true,
            .expirationDate: expiresAt
          ]
        )
      }
    }

    AsyncFunction("openExternalUrl") { (urlString: String, promise: Promise) in
      guard let url = URL(string: urlString),
        let scheme = url.scheme?.lowercased(),
        scheme == "http" || scheme == "https" || scheme == "mailto"
      else {
        promise.resolve(false)
        return
      }
      DispatchQueue.main.async {
        UIApplication.shared.open(url, options: [:]) { opened in
          promise.resolve(opened)
        }
      }
    }

    AsyncFunction("openWebAuthSession") { (urlString: String, callbackScheme: String, promise: Promise) in
      let normalizedScheme = callbackScheme
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased()
      guard let url = URL(string: urlString),
        let scheme = url.scheme?.lowercased(),
        scheme == "https",
        let host = url.host,
        !host.isEmpty,
        Self.isValidCustomCallbackScheme(normalizedScheme)
      else {
        promise.reject("ERR_WEB_AUTH_INVALID_ARGS", "Invalid authentication URL or callback scheme")
        return
      }
      DispatchQueue.main.async { [weak self] in
        guard let self else {
          promise.resolve(["type": "cancel"])
          return
        }
        self.cancelPendingWebAuthOnMain()

        self.activeWebAuthToken &+= 1
        let authToken = self.activeWebAuthToken
        let session = ASWebAuthenticationSession(
          url: url,
          callbackURLScheme: normalizedScheme
        ) { [weak self] callbackURL, error in
          DispatchQueue.main.async {
            guard let self, self.activeWebAuthToken == authToken else { return }
            self.activeWebAuthSession = nil
            guard let currentPromise = self.activeWebAuthPromise else {
              return
            }
            self.activeWebAuthPromise = nil
            if let callbackString = callbackURL?.absoluteString {
              currentPromise.resolve(["type": "success", "url": callbackString])
            } else if let authError = error as? ASWebAuthenticationSessionError,
              authError.code == .canceledLogin
            {
              currentPromise.resolve(["type": "cancel"])
            } else {
              currentPromise.reject(
                "ERR_WEB_AUTH",
                error?.localizedDescription ?? "Web authentication session failed"
              )
            }
          }
        }
        session.presentationContextProvider = self.webAuthContextProvider
        session.prefersEphemeralWebBrowserSession = false
        self.activeWebAuthSession = session
        self.activeWebAuthPromise = promise
        if !session.start() {
          self.activeWebAuthSession = nil
          self.activeWebAuthPromise = nil
          promise.reject("ERR_WEB_AUTH", "Unable to start ASWebAuthenticationSession")
        }
      }
    }

    Function("cancelWebAuthSession") {
      DispatchQueue.main.async { [weak self] in
        self?.cancelPendingWebAuthOnMain()
      }
    }

    AsyncFunction("previewFile") { (path: String, promise: Promise) in
      guard let fileURL = resolveAllowedExportCacheFile(path: path, dataDir: self.getActiveDataDir()) else {
        promise.resolve(false)
        return
      }
      DispatchQueue.main.async { [weak self] in
        guard let self, let presenter = topViewController() else {
          promise.resolve(false)
          return
        }
        let dataSource = SingleFilePreviewDataSource(fileURL: fileURL)
        self.previewDataSource = dataSource
        let controller = QLPreviewController()
        controller.dataSource = dataSource
        presenter.present(controller, animated: true) {
          promise.resolve(true)
        }
      }
    }

    AsyncFunction("shareFile") { (path: String, promise: Promise) in
      guard let fileURL = resolveAllowedExportCacheFile(path: path, dataDir: self.getActiveDataDir()) else {
        promise.resolve(false)
        return
      }
      DispatchQueue.main.async {
        guard let presenter = topViewController() else {
          promise.resolve(false)
          return
        }
        let sheet = UIActivityViewController(activityItems: [fileURL], applicationActivities: nil)
        if let popover = sheet.popoverPresentationController {
          popover.sourceView = presenter.view
          popover.sourceRect = CGRect(
            x: presenter.view.bounds.midX,
            y: presenter.view.bounds.midY,
            width: 0,
            height: 0
          )
          popover.permittedArrowDirections = []
        }
        presenter.present(sheet, animated: true) {
          promise.resolve(true)
        }
      }
    }

    AsyncFunction("beginBackgroundDrain") { (timeoutSeconds: Double, promise: Promise) in
      let bounded = max(1.0, min(timeoutSeconds, 25.0))
      DispatchQueue.main.async { [weak self] in
        guard let self else {
          promise.resolve(nil)
          return
        }
        if self.activeBgTask != .invalid {
          UIApplication.shared.endBackgroundTask(self.activeBgTask)
          self.activeBgTask = .invalid
        }
        var taskId: UIBackgroundTaskIdentifier = .invalid
        taskId = UIApplication.shared.beginBackgroundTask(withName: "MailXBackgroundDrain") {
          if taskId != .invalid {
            UIApplication.shared.endBackgroundTask(taskId)
          }
          if self.activeBgTask == taskId {
            self.activeBgTask = .invalid
          }
        }
        self.activeBgTask = taskId
        DispatchQueue.main.asyncAfter(deadline: .now() + bounded) { [weak self] in
          guard let self else { return }
          if self.activeBgTask == taskId && taskId != .invalid {
            UIApplication.shared.endBackgroundTask(taskId)
            self.activeBgTask = .invalid
          }
        }
        promise.resolve(nil)
      }
    }

    View(MailxBodyView.self) {
      Events("onLinkPress", "onBodyLoaded", "onBodyError", "onContentHeightChange")

      Prop("bodyUrl") { (view: MailxBodyView, url: String?) in
        view.setBodyUrl(url)
      }

      Prop("darkMode") { (view: MailxBodyView, darkMode: Bool) in
        view.setDarkMode(darkMode)
      }

      Prop("bottomInset") { (view: MailxBodyView, bottomInset: Double) in
        view.setBottomInset(bottomInset)
      }

      Prop("autoHeight") { (view: MailxBodyView, autoHeight: Bool) in
        view.setAutoHeight(autoHeight)
      }
    }
  }
}
