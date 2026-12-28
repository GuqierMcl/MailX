package com.mailxapp.mobile.bridge

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.webkit.MimeTypeMap
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.File
import java.lang.ref.WeakReference
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException

private object ModuleEventBridge {
  private val lock = Any()
  private var activeModule: WeakReference<MailxCoreBridgeModule>? = null

  fun attach(module: MailxCoreBridgeModule) = synchronized(lock) {
    activeModule = WeakReference(module)
  }

  /**
   * Detaches `module` only if it is still the active instance, returning true
   * when the process-wide native event listener should also be cleared.
   */
  fun detach(module: MailxCoreBridgeModule): Boolean = synchronized(lock) {
    if (activeModule?.get() === module) {
      activeModule = null
      true
    } else {
      false
    }
  }

  fun emitCoreEvent(json: String) {
    val module = synchronized(lock) { activeModule?.get() } ?: return
    runCatching {
      module.sendEvent("onCoreEvent", mapOf("json" to json))
    }
  }
}

class MailxCoreBridgeModule : Module() {
  private val mainHandler = Handler(Looper.getMainLooper())
  private val ioExecutor: ExecutorService = Executors.newFixedThreadPool(4)
  private val lifecycleLock = Any()

  @Volatile
  private var secretStore: KeystoreSecretStore? = null

  @Volatile
  private var platformConfigured: Boolean = false

  private fun requireAppContext(): Context {
    return appContext.reactContext?.applicationContext
      ?: throw IllegalStateException("Android application context is unavailable")
  }

  private fun ensurePlatformConfigured(context: Context) {
    if (platformConfigured) return
    synchronized(lifecycleLock) {
      if (platformConfigured) return
      val store = KeystoreSecretStore(context)
      secretStore = store
      val callbacks = object : MailxPlatformCallbacks {
        override fun onCoreEvent(eventJson: String) {
          ModuleEventBridge.emitCoreEvent(eventJson)
        }

        override fun secretGet(key: String): String? = store.getEncoded(key)

        override fun secretSet(key: String, value: String): Int = store.set(key, value)

        override fun secretDelete(key: String): Int = store.delete(key)
      }
      val rootCerts = TlsRootCertExtractor.exportSystemRootCertsDer()
      MailxNativeBridge.nativeConfigurePlatform(context, callbacks, rootCerts)
      platformConfigured = true
    }
  }

  private fun runOnIo(
    promise: Promise,
    errorCode: String,
    fallbackMessage: String,
    block: () -> Unit,
  ) {
    try {
      ioExecutor.execute {
        try {
          block()
        } catch (e: Throwable) {
          promise.reject(errorCode, e.message ?: fallbackMessage, e)
        }
      }
    } catch (e: RejectedExecutionException) {
      promise.reject(errorCode, "MailxCoreBridge is shutting down", e)
    }
  }

  private fun defaultMailxDataDir(context: Context): File {
    val dir = File(context.filesDir, "mailx")
    if (!dir.exists()) {
      dir.mkdirs()
    }
    return dir
  }

  private fun guessMimeType(context: Context, uri: Uri, path: String): String {
    context.contentResolver.getType(uri)?.takeIf { it.isNotBlank() }?.let { return it }
    val ext = File(path).extension.lowercase(Locale.US)
    if (ext.isNotEmpty()) {
      MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)?.let { return it }
    }
    return "*/*"
  }

  override fun definition() = ModuleDefinition {
    Name("MailxCoreBridge")

    Events("onCoreEvent")

    OnCreate {
      ModuleEventBridge.attach(this@MailxCoreBridgeModule)
      val appCtx = runCatching { requireAppContext() }.getOrNull()
      if (appCtx != null) {
        runCatching {
          ioExecutor.execute {
            runCatching {
              ensurePlatformConfigured(appCtx)
            }
          }
        }
      }
    }

    OnDestroy {
      val clearedActive = ModuleEventBridge.detach(this@MailxCoreBridgeModule)
      if (clearedActive) {
        runCatching {
          MailxNativeBridge.nativeClearEventListener()
        }
      }
      ioExecutor.shutdown()
    }

    AsyncFunction("initCore") { dataDir: String?, promise: Promise ->
      runOnIo(promise, "MAILX_INIT_ERROR", "Failed to initialize MailxCore") {
        val context = requireAppContext()
        ensurePlatformConfigured(context)
        val targetPath = dataDir?.trim()?.takeIf { it.isNotEmpty() }
          ?: defaultMailxDataDir(context).absolutePath
        val result = synchronized(lifecycleLock) {
          MailxNativeBridge.nativeInit(targetPath)
        }
        promise.resolve(result)
      }
    }

    AsyncFunction("shutdownCore") { promise: Promise ->
      runOnIo(promise, "MAILX_SHUTDOWN_ERROR", "Failed to shut down MailxCore") {
        val result = synchronized(lifecycleLock) {
          MailxNativeBridge.nativeShutdown()
        }
        promise.resolve(result)
      }
    }

    AsyncFunction("invoke") { command: String, payloadJson: String, promise: Promise ->
      runOnIo(promise, "MAILX_INVOKE_ERROR", "Failed to invoke MailxCore command") {
        val result = MailxNativeBridge.nativeInvoke(command, payloadJson)
        promise.resolve(result)
      }
    }

    Function("copyToClipboard") { text: String ->
      mainHandler.post {
        runCatching {
          val context = requireAppContext()
          val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
          clipboard?.setPrimaryClip(ClipData.newPlainText("MailX", text))
        }
      }
    }

    Function("copySensitiveToClipboard") { text: String ->
      mainHandler.post {
        runCatching {
          val context = requireAppContext()
          val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
          val clip = ClipData.newPlainText("MailX", text)
          if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            clip.description.extras = PersistableBundle().apply {
              putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
            }
          } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            clip.description.extras = PersistableBundle().apply {
              putBoolean("android.content.extra.IS_SENSITIVE", true)
            }
          }
          clipboard?.setPrimaryClip(clip)
        }
      }
    }

    AsyncFunction("openExternalUrl") { urlString: String, promise: Promise ->
      val uri = runCatching { Uri.parse(urlString) }.getOrNull()
      val scheme = uri?.scheme?.lowercase(Locale.US)
      val allowed = when (scheme) {
        "http", "https" -> !uri.host.isNullOrBlank()
        "mailto" -> true
        else -> false
      }
      if (uri == null || !allowed) {
        promise.resolve(false)
        return@AsyncFunction
      }
      mainHandler.post {
        try {
          val context = appContext.currentActivity ?: requireAppContext()
          val intent = Intent(Intent.ACTION_VIEW, uri).apply {
            if (context !is android.app.Activity) {
              addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
          }
          context.startActivity(intent)
          promise.resolve(true)
        } catch (_: ActivityNotFoundException) {
          promise.resolve(false)
        } catch (_: Throwable) {
          promise.resolve(false)
        }
      }
    }

    AsyncFunction("previewFile") { path: String, promise: Promise ->
      mainHandler.post {
        try {
          val appCtx = requireAppContext()
          val uri = MailxAttachmentFileProvider.resolveAllowedAttachmentUri(appCtx, path)
          if (uri == null) {
            promise.resolve(false)
            return@post
          }
          val mimeType = guessMimeType(appCtx, uri, path)
          val viewIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, mimeType)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
          }
          val host = appContext.currentActivity ?: appCtx
          val launchIntent = Intent.createChooser(viewIntent, null).apply {
            if (host !is android.app.Activity) {
              addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
          }
          host.startActivity(launchIntent)
          promise.resolve(true)
        } catch (_: ActivityNotFoundException) {
          promise.resolve(false)
        } catch (_: Throwable) {
          promise.resolve(false)
        }
      }
    }

    AsyncFunction("shareFile") { path: String, promise: Promise ->
      mainHandler.post {
        try {
          val appCtx = requireAppContext()
          val uri = MailxAttachmentFileProvider.resolveAllowedAttachmentUri(appCtx, path)
          if (uri == null) {
            promise.resolve(false)
            return@post
          }
          val mimeType = guessMimeType(appCtx, uri, path)
          val shareIntent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType
            putExtra(Intent.EXTRA_STREAM, uri)
            clipData = ClipData.newRawUri("", uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
          }
          val host = appContext.currentActivity ?: appCtx
          val chooser = Intent.createChooser(shareIntent, null).apply {
            if (host !is android.app.Activity) {
              addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
          }
          host.startActivity(chooser)
          promise.resolve(true)
        } catch (_: ActivityNotFoundException) {
          promise.resolve(false)
        } catch (_: Throwable) {
          promise.resolve(false)
        }
      }
    }

    AsyncFunction("beginBackgroundDrain") { timeoutSeconds: Double, promise: Promise ->
      // Android delivers a short background grace window natively; keep the
      // API contract aligned with iOS without blocking the caller.
      val boundedMillis = (timeoutSeconds.coerceIn(1.0, 25.0) * 1000.0).toLong()
      mainHandler.postDelayed({ /* bounded drain window */ }, boundedMillis)
      promise.resolve(null)
    }

    View(MailxBodyView::class) {
      Events("onLinkPress", "onBodyLoaded", "onBodyError", "onContentHeightChange")

      Prop("bodyUrl") { view: MailxBodyView, url: String? ->
        view.setBodyUrl(url)
      }

      Prop("darkMode") { view: MailxBodyView, darkMode: Boolean ->
        view.setDarkMode(darkMode)
      }

      Prop("bottomInset") { view: MailxBodyView, bottomInset: Double ->
        view.setBottomInset(bottomInset)
      }

      Prop("autoHeight") { view: MailxBodyView, autoHeight: Boolean ->
        view.setAutoHeight(autoHeight)
      }

      OnViewDestroys { view: MailxBodyView ->
        view.destroyWebView()
      }
    }
  }
}
