package app.soffy

import android.app.Activity
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.result.ActivityResult
import androidx.activity.result.IntentSenderRequest
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.ClearTokenRequest
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.GoogleApiAvailability
import com.google.android.gms.common.api.ApiException
import com.google.android.gms.common.api.CommonStatusCodes
import com.google.android.gms.common.api.Scope
import java.security.MessageDigest

/**
 * Google sign-in for sync, on the account sheet of Google Play services.
 *
 * Google knows the app by its package name and the certificate it was signed
 * with, so there is no client ID in here, and Play services hands out the
 * short-lived access tokens, so no token is kept by the app. Asked for from
 * Rust (`src-tauri/src/google.rs`), never from the page.
 *
 * Every failure is answered with a code the core acts on (CANCELLED,
 * SIGNED_OUT, OFFLINE, or SIGN_IN for the rest) and a sentence for the person.
 * Tokens are never logged.
 */
@TauriPlugin
class GoogleSignInPlugin(private val activity: Activity) : Plugin(activity) {

  /**
   * An access token for the app's hidden Drive folder. With `ask` the account
   * sheet is shown; without, nothing ever is: where Google would have to ask,
   * the answer is SIGNED_OUT.
   */
  @Command
  fun authorize(invoke: Invoke) {
    val ask = invoke.getArgs().optBoolean("ask", false)
    val missing = playServicesProblem()
    if (missing != null) return invoke.reject(missing, SIGN_IN)

    val request = AuthorizationRequest.builder().setRequestedScopes(listOf(Scope(DRIVE_APP_FOLDER)))
    // The person asked to sign in: the accounts are shown every time, also
    // where Google would not need to, so that another one can be chosen.
    if (ask) request.setPrompt(AuthorizationRequest.Prompt.SELECT_ACCOUNT)

    Identity.getAuthorizationClient(activity)
      .authorize(request.build())
      .addOnSuccessListener { result ->
        val sheet = result.pendingIntent
        if (!result.hasResolution()) {
          granted(invoke, result)
        } else if (!ask || sheet == null) {
          invoke.reject("Google access has expired. Sign in again.", SIGNED_OUT)
        } else {
          val launch = IntentSenderRequest.Builder(sheet.intentSender).build()
          startIntentSenderForResult(invoke, launch, "sheetClosed")
        }
      }
      .addOnFailureListener { failure -> refuse(invoke, failure) }
  }

  @ActivityCallback
  fun sheetClosed(invoke: Invoke, result: ActivityResult) {
    val answer = result.data
    if (answer == null) return invoke.reject("Google sign-in was cancelled.", CANCELLED)
    try {
      granted(invoke, Identity.getAuthorizationClient(activity).getAuthorizationResultFromIntent(answer))
    } catch (failure: ApiException) {
      refuse(invoke, failure)
    }
  }

  /**
   * Has Play services forget a token it handed out: it keeps them, and would
   * hand the same one out again. Nothing is reported back, as nothing hangs
   * on it: the token runs out within the hour.
   */
  @Command
  fun clearToken(invoke: Invoke) {
    val token = invoke.getArgs().optString("token")
    if (token.isEmpty() || playServicesProblem() != null) return invoke.resolve()
    Identity.getAuthorizationClient(activity)
      .clearToken(ClearTokenRequest.builder().setToken(token).build())
      .addOnCompleteListener { invoke.resolve() }
  }

  private fun granted(invoke: Invoke, result: AuthorizationResult) {
    val token = result.accessToken
    if (token.isNullOrEmpty()) {
      return invoke.reject("Google did not grant access to Soffy's folder in Drive. Sign in again and allow it.", SIGN_IN)
    }
    invoke.resolve(JSObject().apply { put("accessToken", token) })
  }

  private fun refuse(invoke: Invoke, failure: Exception) {
    when ((failure as? ApiException)?.statusCode) {
      CommonStatusCodes.CANCELED ->
        invoke.reject("Google sign-in was cancelled.", CANCELLED)
      CommonStatusCodes.SIGN_IN_REQUIRED, CommonStatusCodes.INVALID_ACCOUNT ->
        invoke.reject("Google access has expired. Sign in again.", SIGNED_OUT)
      CommonStatusCodes.NETWORK_ERROR, CommonStatusCodes.TIMEOUT ->
        invoke.reject("Cannot reach Google. Check the internet connection.", OFFLINE)
      // Google answers this to an app it has no Android client for.
      CommonStatusCodes.DEVELOPER_ERROR ->
        invoke.reject(unregistered(), SIGN_IN)
      CommonStatusCodes.API_NOT_CONNECTED ->
        invoke.reject(NO_PLAY_SERVICES, SIGN_IN)
      else ->
        invoke.reject("Google sign-in failed (${failure.message ?: failure.javaClass.simpleName}).", SIGN_IN)
    }
  }

  private fun playServicesProblem(): String? =
    when (GoogleApiAvailability.getInstance().isGooglePlayServicesAvailable(activity)) {
      ConnectionResult.SUCCESS -> null
      ConnectionResult.SERVICE_VERSION_UPDATE_REQUIRED, ConnectionResult.SERVICE_UPDATING ->
        "Sync needs a newer version of Google Play services. Update it, then sign in again."
      else -> NO_PLAY_SERVICES
    }

  /** What to register in Google Cloud for this very build to be let in. */
  private fun unregistered(): String {
    val fingerprint = signingFingerprint()
    val certificate =
      if (fingerprint != null) "SHA-1 fingerprint $fingerprint"
      else "the SHA-1 fingerprint of the certificate this build was signed with"
    return "Google does not know this build of Soffy. In Google Cloud, create an OAuth client of type " +
      "Android with package name ${activity.packageName} and $certificate. Create it in the same " +
      "project as the client your other devices use: the hidden Drive folder belongs to the project. " +
      "Then sign in again."
  }

  /** SHA-1 of the certificate the running app was signed with, as Google Cloud wants it typed. */
  private fun signingFingerprint(): String? =
    try {
      val packages = activity.packageManager
      val certificate =
        if (Build.VERSION.SDK_INT >= 28) {
          val signing = packages.getPackageInfo(activity.packageName, PackageManager.GET_SIGNING_CERTIFICATES).signingInfo
          // A rotated key lists its earlier certificates first: the last is the one in use.
          if (signing == null) null
          else if (signing.hasMultipleSigners()) signing.apkContentsSigners.firstOrNull()
          else signing.signingCertificateHistory.lastOrNull()
        } else {
          @Suppress("DEPRECATION")
          packages.getPackageInfo(activity.packageName, PackageManager.GET_SIGNATURES).signatures?.firstOrNull()
        }
      certificate?.let { found ->
        MessageDigest.getInstance("SHA-1").digest(found.toByteArray()).joinToString(":") { "%02X".format(it) }
      }
    } catch (_: Exception) {
      null
    }

  private companion object {
    // The only thing asked of Google: the app's own hidden folder in Drive.
    const val DRIVE_APP_FOLDER = "https://www.googleapis.com/auth/drive.appdata"

    const val CANCELLED = "CANCELLED"
    const val SIGNED_OUT = "SIGNED_OUT"
    const val OFFLINE = "OFFLINE"
    const val SIGN_IN = "SIGN_IN"

    const val NO_PLAY_SERVICES = "Sync on Android needs Google Play services, and this device does not have them."
  }
}
