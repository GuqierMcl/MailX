package com.mailxapp.mobile.bridge

import java.security.KeyStore
import java.security.cert.X509Certificate
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager

/**
 * Exports DER-encoded root CA certificates from Android's default
 * `X509TrustManager` so `mailx-core`'s OpenSSL platform TLS fallback trusts
 * the exact same CA set permitted by the active `network_security_config`
 * (aligned with `rustls-platform-verifier`), falling back to system entries
 * in `AndroidCAStore` only if `TrustManagerFactory` yields no issuers.
 */
internal object TlsRootCertExtractor {
  private class DerKey(val bytes: ByteArray) {
    override fun equals(other: Any?): Boolean =
      other is DerKey && bytes.contentEquals(other.bytes)

    override fun hashCode(): Int = bytes.contentHashCode()
  }

  fun exportSystemRootCertsDer(): Array<ByteArray> {
    val unique = LinkedHashSet<DerKey>()

    runCatching {
      val tmf = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm())
      tmf.init(null as KeyStore?)
      for (tm in tmf.trustManagers) {
        if (tm is X509TrustManager) {
          for (cert in tm.acceptedIssuers) {
            runCatching { cert.encoded }
              .getOrNull()
              ?.takeIf { it.isNotEmpty() }
              ?.let { unique.add(DerKey(it)) }
          }
        }
      }
    }

    if (unique.isEmpty()) {
      runCatching {
        val ks = KeyStore.getInstance("AndroidCAStore")
        ks.load(null)
        val aliases = ks.aliases()
        while (aliases.hasMoreElements()) {
          val alias = aliases.nextElement()
          if (!alias.startsWith("system:")) continue
          val cert = ks.getCertificate(alias) as? X509Certificate ?: continue
          runCatching { cert.encoded }
            .getOrNull()
            ?.takeIf { it.isNotEmpty() }
            ?.let { unique.add(DerKey(it)) }
        }
      }
    }

    return unique.map { it.bytes }.toTypedArray()
  }
}
