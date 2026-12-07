import ExpoModulesCore
import Foundation
import MailxMobileFfi
import UIKit
import WebKit

private final class MailxBodySchemeHandler: NSObject, WKURLSchemeHandler, @unchecked Sendable {
  private let lock = NSLock()
  private var stoppedTasks = Set<ObjectIdentifier>()
  private let fetchQueue = DispatchQueue(
    label: "com.mailxapp.mobile.body-protocol",
    qos: .userInitiated,
    attributes: .concurrent
  )

  private func markStopped(_ task: WKURLSchemeTask) {
    lock.lock()
    stoppedTasks.insert(ObjectIdentifier(task))
    lock.unlock()
  }

  private func isStopped(_ task: WKURLSchemeTask) -> Bool {
    lock.lock()
    let stopped = stoppedTasks.contains(ObjectIdentifier(task))
    lock.unlock()
    return stopped
  }

  private func clearStopped(_ task: WKURLSchemeTask) {
    lock.lock()
    stoppedTasks.remove(ObjectIdentifier(task))
    lock.unlock()
  }

  func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
    guard let requestUrl = urlSchemeTask.request.url else {
      urlSchemeTask.didFailWithError(
        NSError(domain: "MailxBodySchemeHandler", code: 400, userInfo: nil)
      )
      return
    }
    let urlString = requestUrl.absoluteString

    fetchQueue.async { [weak self] in
      guard let self else { return }
      if self.isStopped(urlSchemeTask) {
        self.clearStopped(urlSchemeTask)
        return
      }

      let rawResponse = urlString.withCString { cUrl in
        mailx_body_fetch(cUrl)
      }
      let status = Int(rawResponse.status)
      let mimeType =
        rawResponse.mime_type.map { String(cString: $0) } ?? "application/octet-stream"
      let csp = rawResponse.csp.map { String(cString: $0) } ?? "default-src 'none'"
      let bodyData: Data
      if let ptr = rawResponse.body_ptr, rawResponse.body_len > 0 {
        bodyData = Data(bytes: ptr, count: rawResponse.body_len)
      } else {
        bodyData = Data()
      }
      mailx_body_response_free(rawResponse)

      DispatchQueue.main.async {
        if self.isStopped(urlSchemeTask) {
          self.clearStopped(urlSchemeTask)
          return
        }
        let headers: [String: String] = [
          "Content-Type": mimeType,
          "Content-Security-Policy": csp,
          "X-Content-Type-Options": "nosniff",
          "Referrer-Policy": "no-referrer",
          "Cache-Control": "no-store",
        ]
        if let httpResponse = HTTPURLResponse(
          url: requestUrl,
          statusCode: status,
          httpVersion: "HTTP/1.1",
          headerFields: headers
        ) {
          urlSchemeTask.didReceive(httpResponse)
          urlSchemeTask.didReceive(bodyData)
          urlSchemeTask.didFinish()
        } else {
          urlSchemeTask.didFailWithError(
            NSError(domain: "MailxBodySchemeHandler", code: 500, userInfo: nil)
          )
        }
        self.clearStopped(urlSchemeTask)
      }
    }
  }

  func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {
    markStopped(urlSchemeTask)
  }
}

internal final class MailxBodyView: ExpoView, WKNavigationDelegate {
  let onLinkPress = EventDispatcher()
  let onBodyLoaded = EventDispatcher()
  let onBodyError = EventDispatcher()

  private let schemeHandler = MailxBodySchemeHandler()
  private let webView: WKWebView
  private var currentBodyUrl: String?
  private var isDarkMode: Bool = false

  required init(appContext: AppContext? = nil) {
    let config = WKWebViewConfiguration()
    config.setURLSchemeHandler(schemeHandler, forURLScheme: "mailx-body")
    config.defaultWebpagePreferences.allowsContentJavaScript = false
    config.websiteDataStore = .nonPersistent()

    self.webView = WKWebView(frame: .zero, configuration: config)
    super.init(appContext: appContext)

    webView.navigationDelegate = self
    webView.isOpaque = false
    webView.scrollView.isScrollEnabled = true
    webView.scrollView.bounces = true
    webView.scrollView.contentInsetAdjustmentBehavior = .automatic
    webView.allowsBackForwardNavigationGestures = false
    applyAppearance()
    addSubview(webView)
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    webView.frame = bounds
  }

  private func applyAppearance() {
    let bg = isDarkMode
      ? UIColor(red: 0x17 / 255.0, green: 0x17 / 255.0, blue: 0x17 / 255.0, alpha: 1.0)
      : UIColor.white
    backgroundColor = bg
    webView.backgroundColor = bg
    webView.scrollView.backgroundColor = bg
    webView.scrollView.indicatorStyle = isDarkMode ? .white : .default
  }

  func setDarkMode(_ dark: Bool) {
    guard dark != isDarkMode else { return }
    isDarkMode = dark
    applyAppearance()
  }

  func setBottomInset(_ inset: Double) {
    let value = CGFloat(max(0, inset))
    webView.scrollView.contentInset.bottom = value
    webView.scrollView.verticalScrollIndicatorInsets.bottom = value
  }

  func setBodyUrl(_ urlString: String?) {
    guard urlString != currentBodyUrl else { return }
    currentBodyUrl = urlString
    guard let urlString, let url = URL(string: urlString) else {
      webView.loadHTMLString("", baseURL: nil)
      return
    }
    webView.load(URLRequest(url: url))
  }

  func webView(
    _ webView: WKWebView,
    decidePolicyFor navigationAction: WKNavigationAction,
    decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
  ) {
    guard let url = navigationAction.request.url else {
      decisionHandler(.cancel)
      return
    }
    if url.scheme == "mailx-body", url.host == "localhost" {
      let pathComponents = url.pathComponents.filter { $0 != "/" }
      if pathComponents.first == "document" {
        decisionHandler(.allow)
        return
      }
      if pathComponents.count == 3, pathComponents[0] == "link",
        let index = Int(pathComponents[2]),
        let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
        let token = components.queryItems?.first(where: { $0.name == "token" })?.value
      {
        let emailId = pathComponents[1]
        onLinkPress([
          "emailId": emailId,
          "index": index,
          "token": token,
        ])
        decisionHandler(.cancel)
        return
      }
    }
    decisionHandler(.cancel)
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    guard let url = webView.url?.absoluteString,
      url.hasPrefix("mailx-body://localhost/document/")
    else {
      return
    }
    onBodyLoaded(["url": url])
  }

  func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
    let nsError = error as NSError
    if nsError.domain == NSURLErrorDomain && nsError.code == NSURLErrorCancelled {
      return
    }
    onBodyError(["message": error.localizedDescription])
  }

  func webView(
    _ webView: WKWebView,
    didFailProvisionalNavigation navigation: WKNavigation!,
    withError error: Error
  ) {
    let nsError = error as NSError
    if nsError.domain == NSURLErrorDomain && nsError.code == NSURLErrorCancelled {
      return
    }
    onBodyError(["message": error.localizedDescription])
  }
}
