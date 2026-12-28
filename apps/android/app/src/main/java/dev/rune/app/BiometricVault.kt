package dev.rune.app

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Hardware-backed AndroidKeyStore AES-256-GCM vault cryptographically bound to Class 3 Strong
 * Biometrics (`CryptoObject`) with per-profile key isolation and automatic invalidation on new
 * biometric enrollment. Plaintext passwords never touch SharedPreferences or WebView JS.
 */
object BiometricVault {
    private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
    private const val KEY_ALIAS_PREFIX = "dev.rune.app.biometric.aes256.v2."
    private const val PREFS_NAME = "rune_biometric_vault_v2"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val GCM_TAG_BITS = 128

    const val AUTHENTICATORS = BiometricManager.Authenticators.BIOMETRIC_STRONG

    fun isSupported(context: Context): Boolean {
        val status = BiometricManager.from(context).canAuthenticate(AUTHENTICATORS)
        return status == BiometricManager.BIOMETRIC_SUCCESS
    }

    fun hasStoredSecret(context: Context, profileId: String): Boolean {
        if (profileId.isBlank()) return false
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return !prefs.getString(prefKey(profileId), null).isNullOrBlank()
    }

    /** Creates an ENCRYPT-mode Cipher bound to this profile's TEE biometric key for `BiometricPrompt.CryptoObject`. */
    fun createEncryptCipher(profileId: String): Cipher {
        val key = recreateSecretKey(profileId)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        return cipher
    }

    /** Creates a DECRYPT-mode Cipher bound to this profile's stored IV and TEE biometric key for `BiometricPrompt.CryptoObject`. */
    fun createDecryptCipher(context: Context, profileId: String): Cipher? {
        val parts = readEncryptedParts(context, profileId) ?: return null
        val key = getExistingSecretKey(profileId) ?: return null
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, parts.first))
        return cipher
    }

    /** Encrypts and stores the password using the BiometricPrompt-authenticated `CryptoObject` cipher. */
    fun storeWithAuthenticatedCipher(
        context: Context,
        profileId: String,
        cipher: Cipher,
        password: String,
    ) {
        val iv = cipher.iv
        val plaintext = password.toByteArray(Charsets.UTF_8)
        val ciphertext = try {
            cipher.doFinal(plaintext)
        } finally {
            plaintext.fill(0)
        }
        val combined = ByteArray(1 + iv.size + ciphertext.size)
        combined[0] = iv.size.toByte()
        System.arraycopy(iv, 0, combined, 1, iv.size)
        System.arraycopy(ciphertext, 0, combined, 1 + iv.size, ciphertext.size)
        val encoded = Base64.encodeToString(combined, Base64.NO_WRAP)
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(prefKey(profileId), encoded)
            .apply()
    }

    /** Decrypts the stored password using the BiometricPrompt-authenticated `CryptoObject` cipher. */
    fun decryptWithAuthenticatedCipher(
        context: Context,
        profileId: String,
        cipher: Cipher,
    ): String? {
        val parts = readEncryptedParts(context, profileId) ?: return null
        val plain = cipher.doFinal(parts.second)
        return try {
            String(plain, Charsets.UTF_8)
        } finally {
            plain.fill(0)
        }
    }

    fun deleteSecret(context: Context, profileId: String) {
        if (profileId.isBlank()) return
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .remove(prefKey(profileId))
            .apply()
        try {
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
            val alias = keyAlias(profileId)
            if (ks.containsAlias(alias)) {
                ks.deleteEntry(alias)
            }
        } catch (_: Throwable) {
            // Ignore keystore cleanup errors.
        }
    }

    private fun readEncryptedParts(context: Context, profileId: String): Pair<ByteArray, ByteArray>? {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val encoded = prefs.getString(prefKey(profileId), null) ?: return null
        val combined = try {
            Base64.decode(encoded, Base64.NO_WRAP)
        } catch (_: Throwable) {
            return null
        }
        if (combined.size < 14) return null
        val ivLen = combined[0].toInt() and 0xFF
        if (ivLen < 12 || combined.size <= 1 + ivLen) return null
        val iv = combined.copyOfRange(1, 1 + ivLen)
        val ct = combined.copyOfRange(1 + ivLen, combined.size)
        return Pair(iv, ct)
    }

    private fun prefKey(profileId: String): String = "bio_ct_$profileId"

    private fun keyAlias(profileId: String): String {
        val digest = MessageDigest.getInstance("SHA-256")
            .digest(profileId.toByteArray(Charsets.UTF_8))
            .take(16)
            .joinToString("") { "%02x".format(it) }
        return "$KEY_ALIAS_PREFIX$digest"
    }

    private fun getExistingSecretKey(profileId: String): SecretKey? {
        val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        return ks.getKey(keyAlias(profileId), null) as? SecretKey
    }

    private fun recreateSecretKey(profileId: String): SecretKey {
        val alias = keyAlias(profileId)
        val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        if (ks.containsAlias(alias)) {
            ks.deleteEntry(alias)
        }
        val builder = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            builder.setInvalidatedByBiometricEnrollment(true)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            builder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        } else {
            @Suppress("DEPRECATION")
            builder.setUserAuthenticationValidityDurationSeconds(-1)
        }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
        gen.init(builder.build())
        return gen.generateKey()
    }
}
