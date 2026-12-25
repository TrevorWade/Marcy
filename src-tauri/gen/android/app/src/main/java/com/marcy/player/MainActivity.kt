package com.marcy.player

import android.os.Bundle
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge

/**
 * Host Android launcher activity extending Tauri's `TauriActivity`.
 *
 * Responsibilities:
 * - Enables edge-to-edge system bar rendering before `super.onCreate`.
 * - Captures the Tauri [WebView] reference in [onWebViewCreate].
 * - Routes hardware/gesture Back presses to `window.__marcyHandleBack()` in the frontend
 *   so modals/drawers/navigation stacks can consume Back before backgrounding the task.
 *
 * Invariant: when Back is unhandled (or [appWebView] is not yet initialized), calls
 * `moveTaskToBack(true)` instead of `finish()` so active playback continues cleanly.
 */
class MainActivity : TauriActivity() {
  private var appWebView: WebView? = null

  /** Stores the WebView instance created by Tauri for Back-button JS dispatch. */
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    appWebView = webView
  }

  /** Enables edge-to-edge insets and registers the JS-delegating Back handler. */
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)

    onBackPressedDispatcher.addCallback(
      this,
      object : OnBackPressedCallback(true) {
        override fun handleOnBackPressed() {
          val wv = appWebView
          if (wv == null) {
            moveTaskToBack(true)
            return
          }
          // evaluateJavascript serializes boolean return values as JSON strings ("true"/"false").
          wv.evaluateJavascript(
            "(function(){ return window.__marcyHandleBack ? window.__marcyHandleBack() : false; })()"
          ) { result ->
            if (result != "true") {
              moveTaskToBack(true)
            }
          }
        }
      }
    )
  }
}
