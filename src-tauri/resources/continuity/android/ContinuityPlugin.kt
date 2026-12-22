package com.gabriel.notia

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ComponentCallbacks2
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PersistableBundle
import android.view.View
import android.webkit.WebView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Foreground continuity boundary for Android.
 *
 * Meeting/dictation capture and Telegram processing must survive the activity
 * being backgrounded or the screen being locked. A short-lived foreground
 * service with a notification declares that work to the OS so the process is
 * not frozen or killed while the WebView is hidden. The service is started
 * when a long operation begins and stopped when the last one finishes; the
 * type (`microphone` for voice capture, `dataSync` for network work) is chosen
 * by the caller and validated against the Android version.
 *
 * It also shows the fixed notification with the state of a client's link
 * with its host (`showConnectionStatus`) while the app is open. Rust decides
 * what it says; this only shows it.
 *
 * It also keeps the interface clear of the system bars (`load`).
 *
 * It reports the system's events to Rust through the channel of
 * `watchSystem`: the network coming and going, the window coming to the
 * front or leaving it, and memory running short. Rust decides what to do.
 *
 * `setResident` keeps a foreground service while the person wants Notia
 * running in the background («Mantener Notia activo en segundo plano»), so
 * the process, its open databases and the sync survive the window closing.
 */
@TauriPlugin
class ContinuityPlugin(private val activity: Activity) : Plugin(activity) {

    private var systemEvents: Channel? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var memoryCallback: ComponentCallbacks2? = null

    override fun load(webView: WebView) {
        keepContentClearOfSystemBars()
        // The renderer keeps its priority only while the window is visible,
        // so a hidden WebView never competes with the backend.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            try {
                webView.setRendererPriorityPolicy(WebView.RENDERER_PRIORITY_IMPORTANT, true)
            } catch (_: Exception) {
            }
        }
    }

    @Command
    fun watchSystem(invoke: Invoke) {
        val channel = try {
            invoke.parseArgs(SystemEventsArgs::class.java).onEvent
        } catch (_: Exception) {
            invoke.resolve(JSObject().put("ok", false).put("error", "El canal de eventos no es válido."))
            return
        }
        systemEvents = channel
        watchNetwork()
        watchMemory()
        invoke.resolve(JSObject().put("ok", true))
    }

    private fun report(type: String, fill: JSObject.() -> Unit = {}) {
        val channel = systemEvents ?: return
        try {
            channel.send(JSObject().put("type", type).apply(fill))
        } catch (_: Exception) {
        }
    }

    private fun watchNetwork() {
        if (networkCallback != null || Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return
        }
        try {
            val manager = activity.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    report("network") { put("available", true) }
                }

                override fun onLost(network: Network) {
                    report("network") { put("available", false) }
                }
            }
            manager.registerDefaultNetworkCallback(callback)
            networkCallback = callback
        } catch (_: Exception) {
        }
    }

    private fun watchMemory() {
        if (memoryCallback != null) {
            return
        }
        val callback = object : ComponentCallbacks2 {
            override fun onTrimMemory(level: Int) {
                report("trimMemory") { put("level", level) }
            }

            override fun onConfigurationChanged(newConfig: Configuration) {}

            @Deprecated("Deprecated in Java")
            override fun onLowMemory() {
                report("trimMemory") { put("level", ComponentCallbacks2.TRIM_MEMORY_COMPLETE) }
            }
        }
        activity.applicationContext.registerComponentCallbacks(callback)
        memoryCallback = callback
    }

    private fun stopWatching() {
        try {
            networkCallback?.let {
                val manager = activity.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
                manager.unregisterNetworkCallback(it)
            }
        } catch (_: Exception) {
        }
        networkCallback = null
        memoryCallback?.let { activity.applicationContext.unregisterComponentCallbacks(it) }
        memoryCallback = null
        systemEvents = null
    }

    override fun onResume() {
        report("foreground")
    }

    override fun onPause() {
        report("background")
    }

    @Command
    fun setResident(invoke: Invoke) {
        try {
            val enabled = invoke.getArgs().optBoolean("enabled", false)
            if (enabled && !resident.getAndSet(true)) {
                if (activeWork.incrementAndGet() == 1) {
                    startForegroundService("dataSync")
                }
            } else if (!enabled && resident.getAndSet(false)) {
                val token = activeWork.updateAndGet { current -> if (current <= 0) 0 else current - 1 }
                if (token == 0 && inForeground.get()) {
                    stopService()
                }
            }
            invoke.resolve(JSObject().put("ok", true).put("activeWork", activeWork.get()))
        } catch (error: SecurityException) {
            resident.set(false)
            invoke.resolve(JSObject().put("ok", false).put("error", "El sistema rechazó el servicio en primer plano: ${error.message}"))
        } catch (error: Exception) {
            invoke.resolve(JSObject().put("ok", false).put("error", error.message ?: "No se pudo mantener Notia activo."))
        }
    }

    /**
     * MainActivity draws edge to edge, but the WebView does not report the
     * tablet taskbar, the navigation bar or the caption bar of a desktop-mode
     * window as `env(safe-area-inset-*)`, so they covered the interface. The
     * content view that holds the WebView is padded by those bars (and the
     * display cutout) instead, and they are taken out of the insets the
     * WebView receives, so nothing is padded twice. The keyboard inset still
     * reaches the WebView, which `useKeyboardInset` relies on.
     */
    private fun keepContentClearOfSystemBars() {
        val content = activity.findViewById<View>(android.R.id.content) ?: return
        content.setBackgroundColor(SYSTEM_BARS_BACKGROUND)
        WindowCompat.getInsetsController(activity.window, content).apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
            )
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets.inset(bars)
        }
        ViewCompat.requestApplyInsets(content)
    }

    @Command
    fun beginWork(invoke: Invoke) {
        try {
            val workKind = invoke.getArgs().getString("workKind", null)
            val normalizedKind = when (workKind) {
                "microphone" -> "microphone"
                else -> "dataSync"
            }
            val token = activeWork.incrementAndGet()
            if (token == 1) {
                startForegroundService(normalizedKind)
            }
            invoke.resolve(JSObject().put("ok", true).put("activeWork", activeWork.get()))
        } catch (error: SecurityException) {
            activeWork.set(0)
            invoke.resolve(JSObject().put("ok", false).put("error", "El sistema rechazó el servicio en primer plano: ${error.message}"))
        } catch (error: Exception) {
            invoke.resolve(JSObject().put("ok", false).put("error", error.message ?: "No se pudo asegurar la continuidad en segundo plano."))
        }
    }

    /**
     * Opens an https address in the device's browser while the backend keeps
     * working, for example to sign in to a mail provider and come back to
     * the loopback redirect.
     */
    @Command
    fun openUrl(invoke: Invoke) {
        try {
            val uri = Uri.parse(invoke.getArgs().text("url"))
            if (uri.scheme != "https") {
                invoke.resolve(JSObject().put("ok", false).put("error", "Solo se abren direcciones https."))
                return
            }
            activity.startActivity(Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            invoke.resolve(JSObject().put("ok", true))
        } catch (error: Exception) {
            invoke.resolve(JSObject().put("ok", false).put("error", "No se pudo abrir el navegador."))
        }
    }

    /**
     * Copies a ColdPass secret marked as sensitive, so the system preview
     * hides it, and clears it after `clearAfterMs` if the clipboard still
     * holds it. Android only lets the app in the foreground read the
     * clipboard: when Notia is in the background the check cannot be made
     * and the secret stays, as anything copied by another app would.
     */
    @Command
    fun copySecret(invoke: Invoke) {
        try {
            val args = secretArgs(invoke.getArgs())
            val clipboard = activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val clip = ClipData.newPlainText(SECRET_LABEL, args.text)
            val sensitiveKey = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                ClipDescription.EXTRA_IS_SENSITIVE
            } else {
                "android.content.extra.IS_SENSITIVE"
            }
            clip.description.extras = PersistableBundle().apply { putBoolean(sensitiveKey, true) }
            val main = Handler(Looper.getMainLooper())
            main.post {
                try {
                    clipboard.setPrimaryClip(clip)
                } catch (_: Exception) {
                }
            }
            main.postDelayed({
                try {
                    val current = clipboard.primaryClip
                    val stillOurs = current != null &&
                        current.description.label?.toString() == SECRET_LABEL &&
                        current.itemCount > 0 &&
                        current.getItemAt(0).text?.toString() == args.text
                    if (stillOurs) {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                            clipboard.clearPrimaryClip()
                        } else {
                            clipboard.setPrimaryClip(ClipData.newPlainText("", ""))
                        }
                    }
                } catch (_: Exception) {
                }
            }, args.clearAfterMs.coerceIn(1_000L, 600_000L))
            invoke.resolve(JSObject().put("ok", true))
        } catch (error: Exception) {
            invoke.resolve(JSObject().put("ok", false).put("error", "No se pudo copiar al portapapeles."))
        }
    }

    @Command
    fun endWork(invoke: Invoke) {
        try {
            val token = activeWork.updateAndGet { current -> if (current <= 0) 0 else current - 1 }
            // A service still waiting for `startForeground` must not be
            // stopped: Android kills the app. It stops itself once it is in
            // the foreground and sees no work left.
            if (token == 0 && inForeground.get()) {
                stopService()
            }
            invoke.resolve(JSObject().put("ok", true).put("activeWork", token))
        } catch (_: Exception) {
            invoke.resolve(JSObject().put("ok", false))
        }
    }

    @Command
    fun showConnectionStatus(invoke: Invoke) {
        try {
            val args = invoke.getArgs()
            val kind = args.getString("kind", null) ?: "connecting"
            val title = args.getString("title", null) ?: "Notia"
            val text = args.getString("text", null) ?: ""
            askNotificationPermission()
            val manager = activity.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val channel = NotificationChannel(
                    CONNECTION_CHANNEL_ID,
                    "Conexión con el host",
                    NotificationManager.IMPORTANCE_LOW
                )
                channel.setShowBadge(false)
                manager.createNotificationChannel(channel)
            }
            val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(activity, CONNECTION_CHANNEL_ID)
            } else {
                @Suppress("DEPRECATION")
                Notification.Builder(activity)
            }
            builder
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setSmallIcon(connectionIcon(kind))
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setShowWhen(false)
            activity.packageManager.getLaunchIntentForPackage(activity.packageName)?.let { launch ->
                val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
                builder.setContentIntent(PendingIntent.getActivity(activity, 0, launch, flags))
            }
            manager.notify(CONNECTION_NOTIFICATION_ID, builder.build())
            invoke.resolve(JSObject().put("ok", true))
        } catch (_: Exception) {
            invoke.resolve(JSObject().put("ok", false).put("error", "No se pudo mostrar el estado de la conexión."))
        }
    }

    /**
     * Asks once for the permission to show notifications (Android 13+). In
     * the backend's own process Rust sends this call to the window, which
     * can show the dialog.
     */
    @Command
    fun askNotifications(invoke: Invoke) {
        askNotificationPermission()
        invoke.resolve(JSObject().put("ok", true))
    }

    @Command
    fun clearConnectionStatus(invoke: Invoke) {
        cancelConnectionStatus()
        invoke.resolve(JSObject().put("ok", true))
    }

    /** The notification lives while the app is open, not after it closes. */
    override fun onDestroy() {
        stopWatching()
        if (!activity.isChangingConfigurations && !resident.get()) {
            cancelConnectionStatus()
        }
        super.onDestroy()
    }

    private fun cancelConnectionStatus() {
        try {
            val manager = activity.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            manager.cancel(CONNECTION_NOTIFICATION_ID)
        } catch (_: Exception) {
        }
    }

    /** Android 13 hides the app's notifications until the person allows them. */
    private fun askNotificationPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || notificationsAsked.getAndSet(true)) {
            return
        }
        if (activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) {
            return
        }
        activity.runOnUiThread {
            try {
                activity.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFICATION_PERMISSION_REQUEST)
            } catch (_: Exception) {
            }
        }
    }

    private fun connectionIcon(kind: String): Int = when (kind) {
        "connected" -> android.R.drawable.presence_online
        "syncing" -> android.R.drawable.stat_notify_sync
        "failed" -> android.R.drawable.stat_notify_error
        "offline" -> android.R.drawable.presence_offline
        else -> android.R.drawable.stat_notify_sync_noanim
    }

    @Command
    fun workStatus(invoke: Invoke) {
        invoke.resolve(JSObject().put("activeWork", activeWork.get()))
    }

    private fun startForegroundService(workKind: String) {
        val intent = Intent(activity, foregroundService)
        intent.putExtra(EXTRA_WORK_KIND, workKind)
        inForeground.set(false)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            activity.startForegroundService(intent)
        } else {
            activity.startService(intent)
        }
    }

    private fun stopService() {
        activity.stopService(Intent(activity, foregroundService))
    }

    // Open: the backend's own process (`NotiaBackendService`) holds its
    // foreground with the same rules.
    open class ContinuityService : Service() {
        override fun onBind(intent: Intent?): IBinder? = null

        override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
            val workKind = intent?.getStringExtra(EXTRA_WORK_KIND) ?: "dataSync"
            val notification = buildNotification(workKind)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                try {
                    startForeground(NOTIFICATION_ID, notification, serviceType(workKind))
                } catch (_: SecurityException) {
                    // Microphone without permission: the work still needs to
                    // survive, and a service that never reaches the
                    // foreground brings the app down.
                    startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
                }
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }
            inForeground.set(true)
            // The work may have ended before the service got here.
            if (activeWork.get() == 0) {
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelfResult(startId)
            }
            // Resident: the system brings the service back if it had to stop it.
            return if (resident.get()) START_STICKY else START_NOT_STICKY
        }

        override fun onDestroy() {
            inForeground.set(false)
            super.onDestroy()
        }

        private fun serviceType(workKind: String): Int = if (workKind == "microphone") {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        } else {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
        }

        private fun buildNotification(workKind: String): Notification {
            val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val channel = NotificationChannel(
                    CHANNEL_ID,
                    "Trabajo continuo de Notia",
                    NotificationManager.IMPORTANCE_LOW
                )
                channel.setShowBadge(false)
                manager.createNotificationChannel(channel)
            }
            val text = when {
                workKind == "microphone" -> "Transcribiendo audio en segundo plano."
                resident.get() -> "Notia sigue activo para abrir al instante y sincronizar."
                else -> "Procesando una solicitud en segundo plano."
            }
            val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(this, CHANNEL_ID)
            } else {
                @Suppress("DEPRECATION")
                Notification.Builder(this)
            }
            return builder
                .setContentTitle("Notia")
                .setContentText(text)
                .setSmallIcon(android.R.drawable.ic_btn_speak_now)
                .setOngoing(true)
                .build()
        }

        private companion object {
            const val NOTIFICATION_ID = 0x4E0A
        }
    }

    companion object {
        const val EXTRA_WORK_KIND = "workKind"
        const val CHANNEL_ID = "notia-continuity"
        const val SECRET_LABEL = "Notia ColdPass"
        const val CONNECTION_CHANNEL_ID = "notia-host-connection"
        const val CONNECTION_NOTIFICATION_ID = 0x4E0B
        const val NOTIFICATION_PERMISSION_REQUEST = 0x4E0C
        // Ink of the dark theme, behind the system bars.
        const val SYSTEM_BARS_BACKGROUND = 0xFF0F1420.toInt()

        // Shared with the service, which outlives the plugin's calls.
        val activeWork = AtomicInteger(0)
        val inForeground = AtomicBoolean(false)
        // «Mantener Notia activo»: holds one unit of `activeWork` while on.
        val resident = AtomicBoolean(false)
        val notificationsAsked = AtomicBoolean(false)
        // The service whose foreground keeps the backend alive: this one in
        // the window's process, `NotiaBackendService` in the backend's own.
        @Volatile
        var foregroundService: Class<out Service> = ContinuityService::class.java
    }
}

// Public and `@InvokeArg`: Tauri's R8 rules keep it (see `StreamChannelArgs`).
@InvokeArg
class SystemEventsArgs {
    lateinit var onEvent: Channel
}

private data class SecretArgs(val text: String, val clearAfterMs: Long)

// Read by hand: `parseArgs` cannot build Kotlin data classes (Jackson has
// no Kotlin module here), so every call failed.
private fun JSObject.text(key: String): String =
    getString(key, null) ?: throw IllegalArgumentException("missing argument")

private fun secretArgs(args: JSObject) = SecretArgs(args.text("text"), args.optLong("clearAfterMs", 30_000L))