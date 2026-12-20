package com.mailxapp.mobile.bridge

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.UserNotAuthenticatedException
import android.util.Base64
import java.security.KeyStore
import java.security.KeyStoreException
import java.security.NoSuchProviderException
import java.security.ProviderException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Android Keystore-backed credential store for MailX.
 *
 * Encrypts each secret with a non-exportable AES-256-GCM master key held in
 * `AndroidKeyStore` and binds the lookup key UTF-8 bytes as GCM AAD so
 * ciphertexts cannot be swapped across accounts or keys.
 *
 * Status codes mirror `mobile-ffi/include/mailx_mobile_ffi.h`:
 *   0 = Ok, 1 = Locked, 2 = Unavailable, 3 = Failed.
 */
internal class KeystoreSecretStore(context: Context) {
  private val appContext = context.applicationContext
  private val lock = Any()

  private val prefs by lazy {
    appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
  }

  fun getEncoded(key: String): String? = synchronized(lock) {
    try {
      val stored = prefs.getString(key, null) ?: return null
      val sep = stored.indexOf(':')
      if (sep <= 0 || sep >= stored.length - 1) {
        return "$STATUS_FAILED:"
      }
      val iv = Base64.decode(stored.substring(0, sep), Base64.NO_WRAP)
      val ciphertext = Base64.decode(stored.substring(sep + 1), Base64.NO_WRAP)
      if (iv.size != GCM_IV_LENGTH_BYTES || ciphertext.size < GCM_TAG_LENGTH_BYTES) {
        return "$STATUS_FAILED:"
      }
      val secretKey = loadExistingMasterKey() ?: return "$STATUS_FAILED:"
      val cipher = Cipher.getInstance(TRANSFORMATION)
      cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(GCM_TAG_LENGTH_BITS, iv))
      cipher.updateAAD(key.toByteArray(Charsets.UTF_8))
      val plaintext = String(cipher.doFinal(ciphertext), Charsets.UTF_8)
      "$STATUS_OK:$plaintext"
    } catch (e: Throwable) {
      "${mapExceptionStatus(e)}:"
    }
  }

  fun set(key: String, value: String): Int = synchronized(lock) {
    try {
      val secretKey = loadOrCreateMasterKey()
      val cipher = Cipher.getInstance(TRANSFORMATION)
      cipher.init(Cipher.ENCRYPT_MODE, secretKey)
      cipher.updateAAD(key.toByteArray(Charsets.UTF_8))
      val ciphertext = cipher.doFinal(value.toByteArray(Charsets.UTF_8))
      val iv = cipher.iv
      if (iv == null || iv.size != GCM_IV_LENGTH_BYTES) {
        return STATUS_FAILED
      }
      val encoded =
        "${Base64.encodeToString(iv, Base64.NO_WRAP)}:${Base64.encodeToString(ciphertext, Base64.NO_WRAP)}"
      val committed = prefs.edit().putString(key, encoded).commit()
      if (committed) STATUS_OK else STATUS_FAILED
    } catch (e: Throwable) {
      mapExceptionStatus(e)
    }
  }

  fun delete(key: String): Int = synchronized(lock) {
    try {
      val committed = prefs.edit().remove(key).commit()
      if (committed) STATUS_OK else STATUS_FAILED
    } catch (e: Throwable) {
      mapExceptionStatus(e)
    }
  }

  private fun loadExistingMasterKey(): SecretKey? {
    val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
    return keyStore.getKey(KEY_ALIAS, null) as? SecretKey
  }

  private fun loadOrCreateMasterKey(): SecretKey {
    loadExistingMasterKey()?.let { return it }
    val keyGenerator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
    val spec = KeyGenParameterSpec.Builder(
      KEY_ALIAS,
      KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
    )
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setKeySize(256)
      .setRandomizedEncryptionRequired(true)
      .build()
    keyGenerator.init(spec)
    return keyGenerator.generateKey()
  }

  private fun mapExceptionStatus(error: Throwable): Int = when (error) {
    is UserNotAuthenticatedException,
    is KeyPermanentlyInvalidatedException,
    -> STATUS_LOCKED
    is KeyStoreException,
    is NoSuchProviderException,
    is ProviderException,
    -> STATUS_UNAVAILABLE
    else -> STATUS_FAILED
  }

  companion object {
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "com.mailxapp.mobile.master_key.v1"
    private const val PREFS_NAME = "mailx_secrets_v1"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val GCM_IV_LENGTH_BYTES = 12
    private const val GCM_TAG_LENGTH_BITS = 128
    private const val GCM_TAG_LENGTH_BYTES = GCM_TAG_LENGTH_BITS / 8

    const val STATUS_OK = 0
    const val STATUS_LOCKED = 1
    const val STATUS_UNAVAILABLE = 2
    const val STATUS_FAILED = 3
  }
}
