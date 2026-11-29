package dev.sprknotes.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Ask for the microphone once, at first start (docs/android.md), and for the notification the
    // "transcribing" service shows on Android 13 and newer. If the person says no to the microphone,
    // Start reports that it is unavailable and nothing is captured.
    val wanted = mutableListOf<String>()
    if (!has(Manifest.permission.RECORD_AUDIO)) wanted.add(Manifest.permission.RECORD_AUDIO)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && !has(Manifest.permission.POST_NOTIFICATIONS)) {
      wanted.add(Manifest.permission.POST_NOTIFICATIONS)
    }
    if (wanted.isNotEmpty()) ActivityCompat.requestPermissions(this, wanted.toTypedArray(), PERMISSIONS_REQUEST)
  }

  // The page tells us when a session opens or closes, so the service (and its notification) lives
  // exactly as long as the session does. See app/ui/src/lib/mobile/keepAlive.ts.
  override fun onWebViewCreate(webView: WebView) {
    webView.addJavascriptInterface(Bridge(), "SprkAndroid")
  }

  private fun has(permission: String) =
    ContextCompat.checkSelfPermission(this, permission) == PackageManager.PERMISSION_GRANTED

  private inner class Bridge {
    @JavascriptInterface
    fun setActive(active: Boolean) {
      runOnUiThread {
        val service = Intent(this@MainActivity, TranscribeService::class.java)
        try {
          if (active && has(Manifest.permission.RECORD_AUDIO)) ContextCompat.startForegroundService(this@MainActivity, service)
          else stopService(service)
        } catch (_: Exception) {
          // Android refused the service (for example the app was not in the foreground). Transcribing
          // still works with the screen on; only screen-off use is affected.
        }
      }
    }
  }

  private companion object {
    const val PERMISSIONS_REQUEST = 1
  }
}
