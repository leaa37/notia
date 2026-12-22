package com.gabriel.notia

import android.os.Bundle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  // «Backend en un proceso aparte»: binds the backend's process before the
  // window's Rust looks for it (see NotiaBackendProcess.kt).
  private val backendProcess = BackendProcessLink(this)

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    backendProcess.bind()
    super.onCreate(savedInstanceState)
    BackendProcess.schedulePeriodicSync(this)
  }

  override fun onResume() {
    super.onResume()
    backendProcess.report(BackendProcess.WINDOW_FRONT)
  }

  override fun onPause() {
    backendProcess.report(BackendProcess.WINDOW_LEFT)
    super.onPause()
  }

  override fun onDestroy() {
    backendProcess.unbind()
    super.onDestroy()
  }
}
