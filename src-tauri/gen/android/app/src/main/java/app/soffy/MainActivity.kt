package app.soffy

import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.math.roundToInt

class MainActivity : TauriActivity() {
  private var page: WebView? = null

  // The height of the status bar, and of a cutout in it, in the page's own pixels.
  private var insetTop = 0

  override fun onWebViewCreate(webView: WebView) {
    page = webView
    webView.addJavascriptInterface(Shell(), "soffyShell")
    tellInset()
  }

  // What the page tells the shell. The web view calls it on a thread of its own.
  inner class Shell {
    // How many sessions and tunnels are open: while there are any, KeepAlive
    // holds their connections through a stay in the background.
    @JavascriptInterface
    fun connected(open: Int) = runOnUiThread {
      if (open > 0) askToNotify()
      KeepAlive.keep(this@MainActivity, open.coerceAtLeast(0))
    }
  }

  // The notification that goes with open connections is only seen with this
  // permission; they stay open without it. Asked once, when the first opens.
  private fun askToNotify() {
    if (Build.VERSION.SDK_INT < 33 ||
      checkSelfPermission(NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
    ) {
      return
    }
    val asked = getPreferences(MODE_PRIVATE)
    if (asked.getBoolean(ASKED_TO_NOTIFY, false)) return
    asked.edit().putBoolean(ASKED_TO_NOTIFY, true).apply()
    requestPermissions(arrayOf(NOTIFICATIONS), 1)
  }

  override fun onResume() {
    super.onResume()
    KeepAlive.again(this)
  }

  // The page is drawn behind the status bar, so that the bar takes the colours
  // of whatever the page shows there. It has to know how far down its own
  // content may start; a page that is still loading is told again shortly.
  private fun tellInset(attempt: Int = 0) {
    val view = page ?: return
    view.evaluateJavascript("window.soffyInset ? (window.soffyInset($insetTop), true) : false") { told ->
      if (told != "true" && attempt < 100) view.postDelayed({ tellInset(attempt + 1) }, 100)
    }
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    // The app is dark whatever the system theme is: light icons in both bars.
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
      navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT)
    )
    // Added before the web view adds its own, so this one is asked last.
    // Back first closes what is open on the page: a sheet, an editor, a
    // session. With nothing left to close it sends the app to the background,
    // as Home does: finishing the activity would end every open session.
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        val view = page ?: return run { moveTaskToBack(true) }
        view.evaluateJavascript("window.soffyBack ? window.soffyBack() : false") { closed ->
          if (closed != "true") moveTaskToBack(true)
        }
      }
    })
    super.onCreate(savedInstanceState)

    // The window runs edge to edge: keep the page clear of the navigation
    // bar, a display cutout at the sides and the keyboard. Shrinking the page
    // for the keyboard is what keeps the terminal's last line, and the extra
    // keys under it, in view. The top is the page's own to fill.
    ViewCompat.setOnApplyWindowInsetsListener(findViewById(android.R.id.content)) { view, insets ->
      val taken = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.setPadding(taken.left, 0, taken.right, taken.bottom)
      insetTop = (taken.top / resources.displayMetrics.density).roundToInt()
      tellInset()
      WindowInsetsCompat.CONSUMED
    }

    // From Android 17 on, connections to the local network are refused until
    // the person allows them, and a server at home or at work is exactly
    // there. Asked once at the start: a refused connection only shows as a
    // timeout, far from anything that could explain it.
    if (Build.VERSION.SDK_INT >= 37 &&
      checkSelfPermission(LOCAL_NETWORK) != PackageManager.PERMISSION_GRANTED
    ) {
      requestPermissions(arrayOf(LOCAL_NETWORK), 0)
    }
  }

  private companion object {
    // Spelled out: the constant only exists when compiling against API 37.
    const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"

    // The same, for API 33.
    const val NOTIFICATIONS = "android.permission.POST_NOTIFICATIONS"
    const val ASKED_TO_NOTIFY = "asked-to-notify"
  }
}
