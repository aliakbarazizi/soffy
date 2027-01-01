package app.soffy

import android.app.Activity
import android.content.Intent
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.io.File

/**
 * "Download & install" of a newer release: hands the APK that Soffy
 * downloaded to Android's installer. Android asks the person before it
 * replaces the app, and the first time also whether Soffy may install apps at
 * all. Asked for from Rust (`src-tauri/src/installer.rs`), never from the
 * page: the only file it is given is the one the app itself downloaded.
 */
@TauriPlugin
class InstallerPlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun open(invoke: Invoke) {
    val path = invoke.getArgs().optString("path")
    activity.runOnUiThread {
      try {
        // The installer is another app: it reads the file through the app's
        // file provider, and only for this one start.
        val apk = FileProvider.getUriForFile(activity, activity.packageName + PROVIDER, File(path))
        activity.startActivity(
          Intent(Intent.ACTION_VIEW)
            .setDataAndType(apk, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        )
        invoke.resolve()
      } catch (err: Exception) {
        invoke.reject("Android could not open the installer: ${err.message}")
      }
    }
  }

  private companion object {
    /** As the manifest names the provider: the app id, then this. */
    const val PROVIDER = ".fileprovider"
  }
}
