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

public class MailxCoreBridgeModule: Module {
  private var previewDataSource: SingleFilePreviewDataSource?
  private var activeBgTask: UIBackgroundTaskIdentifier = .invalid
  private let activeDataDirLock = NSLock()
  private var activeDataDir: URL?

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
      mailx_set_event_listener(nil)
      ModuleHolder.shared.set(nil)
    }

    AsyncFunction("initCore") { (dataDir: String?) -> String in
      let targetURL: URL
      if let dataDir, !dataDir.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
        targetURL = URL(fileURLWithPath: dataDir, isDirectory: true)
      } else {
        targetURL = try defaultMailxDataDir()
      }
      self.setActiveDataDir(targetURL)
      return try targetURL.path.withCString { cPath in
        try consumeRustString(mailx_init(cPath))
      }
    }

    AsyncFunction("shutdownCore") { () -> String in
      try consumeRustString(mailx_shutdown())
    }

    AsyncFunction("invoke") { (command: String, payloadJson: String) -> String in
      try command.withCString { cCommand in
        try payloadJson.withCString { cPayload in
          try consumeRustString(mailx_invoke(cCommand, cPayload))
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
