package com.mailxapp.mobile.bridge

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.net.Uri
import android.webkit.CookieManager
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import java.io.ByteArrayInputStream

/**
 * Isolated Android WebView container for untrusted email HTML.
 *
 * Serves documents and inline/remote images exclusively on the virtual origin
 * `https://appassets.androidplatform.net/mailx-body/` via controlled
 * `shouldInterceptRequest` (preserving raw percent-encoded path segments for
 * inline `cid:` and `emailId` lookups) backed by `MailxNativeBridge.nativeBodyFetch`.
 * Content JavaScript, file/content URLs, persistent storage, and all direct
 * external network requests are disabled.
 */
@SuppressLint("ViewConstructor")
internal class MailxBodyView(
  context: Context,
  appContext: AppContext,
) : ExpoView(context, appContext) {
  val onLinkPress by EventDispatcher()
  val onBodyLoaded by EventDispatcher()
  val onBodyError by EventDispatcher()

  private var currentBodyUrl: String? = null
  private var isDarkMode: Boolean = false
  private var lastMainFrameFailed: Boolean = false
  private var isDestroyed: Boolean = false

  private val webView: WebView = WebView(context).apply {
    layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT)
    overScrollMode = OVER_SCROLL_IF_CONTENT_SCROLLS
    clipToPadding = false
    configureHardenedSettings(settings)
    CookieManager.getInstance().setAcceptCookie(false)
    CookieManager.getInstance().setAcceptThirdPartyCookies(this, false)
    webViewClient = createBodyWebViewClient()
  }

  init {
    applyAppearance()
    addView(webView)
  }

  @Suppress("DEPRECATION")
  private fun configureHardenedSettings(ws: WebSettings) {
    ws.javaScriptEnabled = false
    ws.javaScriptCanOpenWindowsAutomatically = false
    ws.allowFileAccess = false
    ws.allowContentAccess = false
    ws.allowFileAccessFromFileURLs = false
    ws.allowUniversalAccessFromFileURLs = false
    ws.domStorageEnabled = false
    ws.databaseEnabled = false
    ws.saveFormData = false
    ws.cacheMode = WebSettings.LOAD_NO_CACHE
    ws.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
    ws.setGeolocationEnabled(false)
    ws.setSupportMultipleWindows(false)
    ws.setSupportZoom(true)
    ws.builtInZoomControls = true
    ws.displayZoomControls = false
    ws.useWideViewPort = true
    ws.loadWithOverviewMode = true
  }

  private fun createBodyWebViewClient(): WebViewClient = object : WebViewClient() {
    override fun shouldInterceptRequest(
      view: WebView?,
      request: WebResourceRequest?,
    ): WebResourceResponse {
      val uri = request?.url ?: return forbiddenResponse()
      if (isAllowedVirtualOrigin(uri)) {
        // Pass the raw URL directly to Rust so percent-encoded cid:/emailId segments
        // are never prematurely decoded or split before Rust parses the route.
        return fetchFromRust(uri.toString())
      }
      // Air-gap the WebView: never allow direct network requests outside the controlled virtual origin.
      return forbiddenResponse()
    }

    override fun shouldOverrideUrlLoading(
      view: WebView?,
      request: WebResourceRequest?,
    ): Boolean {
      val uri = request?.url ?: return true
      val urlString = uri.toString()

      // Allow only the active bound document load in the main frame.
      if (request.isForMainFrame && urlString == currentBodyUrl && isAllowedDocumentUri(uri)) {
        return false
      }

      // Intercept rewritten link clicks and delegate verification to MailxCore.
      parseBoundLink(uri)?.let { (emailId, index, token) ->
        onLinkPress(
          mapOf(
            "emailId" to emailId,
            "index" to index,
            "token" to token,
          ),
        )
        return true
      }

      // Reject all other navigation attempts (external URLs, subframes, intents).
      return true
    }

    override fun onPageFinished(view: WebView?, url: String?) {
      super.onPageFinished(view, url)
      if (!isDestroyed && !lastMainFrameFailed && url != null && url == currentBodyUrl) {
        onBodyLoaded(mapOf("url" to url))
      }
    }

    override fun onReceivedError(
      view: WebView?,
      request: WebResourceRequest?,
      error: WebResourceError?,
    ) {
      super.onReceivedError(view, request, error)
      if (!isDestroyed && request?.isForMainFrame == true && request.url?.toString() == currentBodyUrl) {
        lastMainFrameFailed = true
        val message = error?.description?.toString()?.takeIf { it.isNotBlank() }
          ?: "Failed to load email body"
        onBodyError(mapOf("message" to message))
      }
    }

    override fun onReceivedHttpError(
      view: WebView?,
      request: WebResourceRequest?,
      errorResponse: WebResourceResponse?,
    ) {
      super.onReceivedHttpError(view, request, errorResponse)
      val status = errorResponse?.statusCode ?: 0
      if (
        !isDestroyed &&
        request?.isForMainFrame == true &&
        request.url?.toString() == currentBodyUrl &&
        status >= 400
      ) {
        lastMainFrameFailed = true
        onBodyError(mapOf("message" to "Body document unavailable (HTTP $status)"))
      }
    }
  }

  private fun fetchFromRust(fullUrl: String): WebResourceResponse {
    val raw = runCatching { MailxNativeBridge.nativeBodyFetch(fullUrl) }.getOrNull()
      ?: return notFoundResponse()
    if (raw.size < 4) {
      return notFoundResponse()
    }
    val status = (raw[0] as? String)?.toIntOrNull() ?: 404
    val rawMime = (raw[1] as? String)?.takeIf { it.isNotBlank() } ?: "application/octet-stream"
    val csp = (raw[2] as? String)?.takeIf { it.isNotBlank() } ?: "default-src 'none'"
    val bytes = (raw[3] as? ByteArray) ?: ByteArray(0)

    // Android WebResourceResponse requires bare MIME type (no `; charset=...`) plus separate encoding.
    val (mimeType, encoding) = splitMimeAndCharset(rawMime)
    val headers = mapOf(
      "Content-Security-Policy" to csp,
      "X-Content-Type-Options" to "nosniff",
      "Referrer-Policy" to "no-referrer",
      "Cache-Control" to "no-store",
    )
    return WebResourceResponse(
      mimeType,
      encoding,
      status,
      reasonPhraseForStatus(status),
      headers,
      ByteArrayInputStream(bytes),
    )
  }

  private fun applyAppearance() {
    val bg = if (isDarkMode) Color.rgb(0x17, 0x17, 0x17) else Color.WHITE
    setBackgroundColor(bg)
    webView.setBackgroundColor(bg)
  }

  fun setDarkMode(dark: Boolean) {
    if (isDestroyed || dark == isDarkMode) return
    isDarkMode = dark
    applyAppearance()
  }

  fun setBottomInset(insetDp: Double) {
    if (isDestroyed) return
    val density = resources.displayMetrics.density
    val bottomPx = (insetDp.coerceAtLeast(0.0) * density).toInt()
    webView.setPadding(0, 0, 0, bottomPx)
  }

  fun setBodyUrl(urlString: String?) {
    if (isDestroyed || urlString == currentBodyUrl) return
    currentBodyUrl = urlString
    lastMainFrameFailed = false
    if (urlString.isNullOrBlank()) {
      webView.stopLoading()
      webView.loadUrl("about:blank")
      return
    }
    val parsed = runCatching { Uri.parse(urlString) }.getOrNull()
    if (parsed == null || !isAllowedDocumentUri(parsed)) {
      webView.stopLoading()
      webView.loadUrl("about:blank")
      return
    }
    webView.loadUrl(urlString)
  }

  fun destroyWebView() {
    if (isDestroyed) return
    isDestroyed = true
    currentBodyUrl = null
    runCatching {
      webView.stopLoading()
      webView.webViewClient = WebViewClient()
      removeView(webView)
      webView.destroy()
    }
  }

  private data class BoundLink(
    val emailId: String,
    val index: Int,
    val token: String,
  )

  private fun isAllowedVirtualOrigin(uri: Uri): Boolean {
    return uri.scheme.equals("https", ignoreCase = true) &&
      uri.authority.equals(VIRTUAL_HOST, ignoreCase = true) &&
      uri.encodedQuery == null &&
      uri.encodedFragment == null &&
      (uri.encodedPath?.startsWith(VIRTUAL_PATH_PREFIX) == true)
  }

  private fun isAllowedDocumentUri(uri: Uri): Boolean {
    if (!isAllowedVirtualOrigin(uri)) return false
    val segments = uri.pathSegments
    return segments.size == 4 && segments[0] == "mailx-body" && segments[2] == "document"
  }

  private fun parseBoundLink(uri: Uri): BoundLink? {
    if (isAllowedVirtualOrigin(uri)) {
      val segments = uri.pathSegments
      // /mailx-body/{token}/link/{emailId}/{index}
      if (segments.size == 5 && segments[0] == "mailx-body" && segments[2] == "link") {
        val token = segments[1]
        val emailId = segments[3]
        val index = segments[4].toIntOrNull()?.takeIf { it >= 0 } ?: return null
        if (token.isNotEmpty() && emailId.isNotEmpty()) {
          return BoundLink(emailId = emailId, index = index, token = token)
        }
      }
      return null
    }
    if (uri.scheme == "mailx-body" && uri.authority == "localhost" && uri.encodedFragment == null) {
      val segments = uri.pathSegments
      if (segments.size == 3 && segments[0] == "link") {
        val emailId = segments[1]
        val index = segments[2].toIntOrNull()?.takeIf { it >= 0 } ?: return null
        val token = uri.getQueryParameter("token") ?: return null
        if (token.isNotEmpty() && emailId.isNotEmpty()) {
          return BoundLink(emailId = emailId, index = index, token = token)
        }
      }
    }
    return null
  }

  private fun splitMimeAndCharset(rawMime: String): Pair<String, String?> {
    val parts = rawMime.split(';')
    val mime = parts.firstOrNull()?.trim()?.takeIf { it.isNotEmpty() } ?: "application/octet-stream"
    var charset: String? = null
    for (part in parts.drop(1)) {
      val trimmed = part.trim()
      if (trimmed.startsWith("charset=", ignoreCase = true)) {
        charset = trimmed.substringAfter('=').trim().trim('"').takeIf { it.isNotEmpty() }
        break
      }
    }
    return Pair(mime, charset)
  }

  private fun reasonPhraseForStatus(status: Int): String = when (status) {
    200 -> "OK"
    400 -> "Bad Request"
    403 -> "Forbidden"
    404 -> "Not Found"
    else -> if (status in 200..299) "OK" else "Error"
  }

  private fun forbiddenResponse(): WebResourceResponse = WebResourceResponse(
    "text/plain",
    "utf-8",
    403,
    "Forbidden",
    mapOf(
      "Content-Security-Policy" to "default-src 'none'",
      "X-Content-Type-Options" to "nosniff",
      "Referrer-Policy" to "no-referrer",
      "Cache-Control" to "no-store",
    ),
    ByteArrayInputStream(ByteArray(0)),
  )

  private fun notFoundResponse(): WebResourceResponse = WebResourceResponse(
    "text/plain",
    "utf-8",
    404,
    "Not Found",
    mapOf(
      "Content-Security-Policy" to "default-src 'none'",
      "X-Content-Type-Options" to "nosniff",
      "Referrer-Policy" to "no-referrer",
      "Cache-Control" to "no-store",
    ),
    ByteArrayInputStream(ByteArray(0)),
  )

  companion object {
    const val VIRTUAL_HOST = "appassets.androidplatform.net"
    const val VIRTUAL_PATH_PREFIX = "/mailx-body/"
  }
}
