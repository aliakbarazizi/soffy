package app.soffy

import android.app.Activity
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.security.KeyStore
import java.security.UnrecoverableKeyException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.concurrent.thread

/**
 * "Stay unlocked on this device": what opens the vault, kept across starts.
 *
 * It is sealed with a key that the Android Keystore makes and never gives
 * out, and that works only while the phone itself is unlocked. What is kept
 * is the sealed form alone, in a file that only the app can read and that no
 * backup takes along. Asked for from Rust (`src-tauri/src/keystore.rs`),
 * never from the page, and never logged.
 */
@TauriPlugin
class KeystorePlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun save(invoke: Invoke) {
    val secret = invoke.getArgs().optString("secret")
    work(invoke) {
      val cipher = Cipher.getInstance(SEAL)
      cipher.init(Cipher.ENCRYPT_MODE, key() ?: newKey())
      val sealed = cipher.iv + cipher.doFinal(secret.toByteArray(Charsets.UTF_8))
      // Whole or not at all: a half-written file would read as a broken seal.
      val fresh = File(kept.path + ".new")
      fresh.writeBytes(sealed)
      if (!fresh.renameTo(kept)) throw IllegalStateException("the file could not be written")
      null
    }
  }

  /** The secret, or none where nothing is kept or what is kept can no longer be opened. */
  @Command
  fun load(invoke: Invoke) {
    work(invoke) {
      val secret = open()
      JSObject().apply { if (secret != null) put("secret", secret) }
    }
  }

  @Command
  fun clear(invoke: Invoke) {
    work(invoke) {
      forget()
      null
    }
  }

  private val kept: File
    get() = File(activity.noBackupFilesDir, "stay-unlocked")

  private fun open(): String? {
    if (!kept.exists()) return null
    val key = key() ?: return forget()
    val sealed = kept.readBytes()
    if (sealed.size <= IV) return forget()
    return try {
      val cipher = Cipher.getInstance(SEAL)
      cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG, sealed, 0, IV))
      String(cipher.doFinal(sealed, IV, sealed.size - IV), Charsets.UTF_8)
    } catch (_: KeyPermanentlyInvalidatedException) {
      forget()
    } catch (_: AEADBadTagException) {
      // Sealed with a key that is gone: nothing will open it again.
      forget()
    }
  }

  private fun forget(): String? {
    kept.delete()
    keys().deleteEntry(ALIAS)
    return null
  }

  private fun keys(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

  private fun key(): SecretKey? =
    try {
      keys().getKey(ALIAS, null) as? SecretKey
    } catch (_: UnrecoverableKeyException) {
      null
    }

  private fun newKey(): SecretKey {
    val spec = KeyGenParameterSpec.Builder(
      ALIAS,
      KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
    )
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setKeySize(256)
    // A phone that is found locked gives nothing away.
    if (Build.VERSION.SDK_INT >= 28) spec.setUnlockedDeviceRequired(true)
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).run {
      init(spec.build())
      generateKey()
    }
  }

  // The Keystore answers from secure hardware, which can take a moment: not
  // on the thread that draws the app. A failure is told without its details
  // beyond the kind, and the vault then asks for its passphrase as usual.
  private fun work(invoke: Invoke, run: () -> JSObject?) {
    thread {
      val answer = try {
        Result.success(run())
      } catch (failure: Exception) {
        Result.failure(failure)
      }
      activity.runOnUiThread {
        answer.fold(
          { value -> if (value == null) invoke.resolve() else invoke.resolve(value) },
          { failure -> invoke.reject("This device could not keep the vault key (${failure.javaClass.simpleName}).") }
        )
      }
    }
  }

  private companion object {
    const val KEYSTORE = "AndroidKeyStore"
    const val ALIAS = "stay-unlocked"
    const val SEAL = "AES/GCM/NoPadding"

    // Of AES-GCM as the Keystore does it: the nonce in bytes, the tag in bits.
    const val IV = 12
    const val TAG = 128
  }
}
