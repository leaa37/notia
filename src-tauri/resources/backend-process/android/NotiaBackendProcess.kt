package com.gabriel.notia

import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Process
import android.util.Log
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import app.tauri.annotation.Command
import app.tauri.plugin.CHANNEL_PREFIX
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import com.fasterxml.jackson.core.JsonParser
import com.fasterxml.jackson.databind.DeserializationContext
import com.fasterxml.jackson.databind.JsonDeserializer
import com.fasterxml.jackson.databind.ObjectMapper
import com.fasterxml.jackson.databind.module.SimpleModule
import org.json.JSONObject
import java.io.File
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

/**
 * «Backend en un proceso aparte»: the application runs in the process
 * `:notia_backend` (this service) and the window's process only draws.
 *
 * - The window binds the service (`BackendProcessLink`) while it exists, so
 *   the backend keeps the window's priority; `setResident` and `beginWork`
 *   put this same service in the foreground when there is work to finish
 *   with the window closed.
 * - `nativeStart` starts the Rust application here; it serves the window on
 *   127.0.0.1 with a token (`daemon.json`), as the desktop daemon does.
 * - Rust calls the Kotlin plugins through `NotiaBackendBridge.call`. The
 *   calls that need the screen (picker, fingerprint, permissions, browser,
 *   clipboard) never come here: Rust sends them to the window.
 *
 * - With the option on, `NotiaSyncWorker` runs every 15 minutes with network
 *   (WorkManager): it binds the service, which starts the backend if Android
 *   had closed it, asks for one sync and lets it go.
 *
 * Off by default (Settings → «Backend en un proceso aparte»).
 */
object BackendProcess {
    const val WINDOW_FRONT = 1
    const val WINDOW_LEFT = 2
    const val SYNC = 3
    const val SYNC_DONE = 4
    private const val PERIODIC_SYNC = "notia-periodic-sync"
    private const val PERIODIC_MINUTES = 15L

    /** Keeps the periodic sync scheduled while the option is on, and only then. */
    fun schedulePeriodicSync(context: Context) {
        try {
            val work = WorkManager.getInstance(context.applicationContext)
            if (!enabled(context)) {
                work.cancelUniqueWork(PERIODIC_SYNC)
                return
            }
            val request = PeriodicWorkRequestBuilder<NotiaSyncWorker>(PERIODIC_MINUTES, TimeUnit.MINUTES)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            work.enqueueUniquePeriodicWork(PERIODIC_SYNC, ExistingPeriodicWorkPolicy.KEEP, request)
        } catch (_: Exception) {
        }
    }

    /** `background.separateProcess` of the device preferences. */
    fun enabled(context: Context): Boolean = try {
        val file = File(context.dataDir, "device-preferences.json")
        file.isFile && JSONObject(file.readText()).optJSONObject("background")?.optBoolean("separateProcess", false) == true
    } catch (_: Exception) {
        false
    }
}

/** The window's binding to the backend's process, and its lifecycle reports. */
class BackendProcessLink(private val activity: Activity) : ServiceConnection {
    private var messenger: Messenger? = null
    private var bound = false
    private var unsent: Int? = null

    fun bind() {
        if (bound || !BackendProcess.enabled(activity)) {
            return
        }
        bound = try {
            activity.bindService(
                Intent(activity, NotiaBackendService::class.java),
                this,
                Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT
            )
        } catch (_: Exception) {
            false
        }
    }

    fun unbind() {
        if (!bound) {
            return
        }
        try {
            activity.unbindService(this)
        } catch (_: Exception) {
        }
        bound = false
        messenger = null
    }

    /** The window came to the front or left it: Rust decides what to do. */
    fun report(what: Int) {
        val target = messenger
        if (target == null) {
            unsent = if (bound) what else null
            return
        }
        send(target, what)
    }

    private fun send(target: Messenger, what: Int) {
        try {
            target.send(Message.obtain(null, what))
        } catch (_: Exception) {
        }
    }

    override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
        val target = service?.let { Messenger(it) } ?: return
        messenger = target
        unsent?.let { send(target, it) }
        unsent = null
    }

    override fun onServiceDisconnected(name: ComponentName?) {
        messenger = null
    }
}

/** The backend's process. Declared with `android:process=":notia_backend"`. */
class NotiaBackendService : ContinuityPlugin.ContinuityService() {
    private val windowEvents = Messenger(Handler(Looper.getMainLooper()) { message ->
        when (message.what) {
            BackendProcess.WINDOW_FRONT -> NotiaBackendBridge.windowCameToFront()
            BackendProcess.WINDOW_LEFT -> NotiaBackendBridge.windowLeft()
            BackendProcess.SYNC -> {
                // Off the main thread: a sync takes seconds or minutes.
                val reply = message.replyTo
                Thread({
                    val finished = try {
                        NotiaBackendBridge.nativeSyncOnce()
                    } catch (_: Throwable) {
                        false
                    }
                    try {
                        reply?.send(Message.obtain(null, BackendProcess.SYNC_DONE, if (finished) 1 else 0, 0))
                    } catch (_: Exception) {
                    }
                }, "notia-periodic-sync").start()
            }
        }
        true
    })

    override fun onCreate() {
        super.onCreate()
        // The foreground of this process is this service, not the window's.
        ContinuityPlugin.foregroundService = NotiaBackendService::class.java
        val failure = try {
            System.loadLibrary("notia_lib")
            NotiaBackendBridge.prepare(applicationContext)
            nativeStart(applicationContext, applicationContext.dataDir.absolutePath)
        } catch (error: Throwable) {
            error.javaClass.simpleName
        }
        if (failure != null) {
            // The window waits a while and then runs the application itself.
            Log.e(TAG, "the backend process did not start: $failure")
            stopSelf()
        }
    }

    override fun onBind(intent: Intent?): IBinder = windowEvents.binder

    companion object {
        private const val TAG = "notia"

        /** Starts the Rust application of this process once; `null` when it runs. */
        @JvmStatic
        external fun nativeStart(context: Context, dataDir: String): String?
    }
}

/** What Rust calls in the backend's process (`src-tauri/src/android_backend.rs`). */
object NotiaBackendBridge {
    private const val SUCCESS = 1L
    private const val ERROR = 2L
    private const val CALL_TIMEOUT_MINUTES = 15L
    private const val TAG = "notia"

    private val plugins = HashMap<String, Plugin>()
    private val nextId = AtomicLong(1)

    /** Reads the channels Rust sends (`__CHANNEL__:<id>`), as Tauri does. */
    internal val mapper: ObjectMapper = ObjectMapper()
        .registerModule(SimpleModule().addDeserializer(Channel::class.java, ChannelReader()))

    /**
     * The plugins whose calls run in this process. Built on the main thread
     * (an activity needs its looper); the fingerprint and the picker belong
     * to the window.
     */
    fun prepare(context: Context) {
        synchronized(plugins) {
            if (plugins.isNotEmpty()) {
                return
            }
            val host = HeadlessActivity(context)
            plugins["DirectoryPickerPlugin"] = DirectoryPickerPlugin(host)
            plugins["LibraryDatabasePlugin"] = LibraryDatabasePlugin(host)
            plugins["ContinuityPlugin"] = ContinuityPlugin(host)
            plugins["SpeechPermissionPlugin"] = SpeechPermissionPlugin(host)
            plugins["LocationPlugin"] = LocationPlugin(host)
        }
    }

    /**
     * Runs `command` of `plugin` with the JSON `args` and waits for its
     * answer: `{ "ok": true, "data": … }` or `{ "ok": false, "error": "…" }`.
     * Only methods marked `@Command` run.
     */
    @JvmStatic
    fun call(plugin: String, command: String, args: String): String {
        val target = synchronized(plugins) { plugins[plugin] } ?: return failure("Plugin nativo desconocido.")
        val method = try {
            target.javaClass.getMethod(command, Invoke::class.java)
        } catch (_: NoSuchMethodException) {
            return failure("Comando nativo desconocido.")
        }
        if (!method.isAnnotationPresent(Command::class.java)) {
            return failure("Comando nativo desconocido.")
        }
        val answer = CompletableFuture<String>()
        val invoke = Invoke(nextId.getAndIncrement(), command, SUCCESS, ERROR, { callback, data ->
            answer.complete(if (callback == SUCCESS) "{\"ok\":true,\"data\":$data}" else rejection(data))
        }, args, mapper)
        try {
            method.invoke(target, invoke)
        } catch (error: Exception) {
            Log.w(TAG, "native call $plugin.$command failed: ${error.javaClass.simpleName}")
            return failure("La llamada nativa falló.")
        }
        return try {
            answer.get(CALL_TIMEOUT_MINUTES, TimeUnit.MINUTES)
        } catch (_: Exception) {
            failure("La llamada nativa no respondió.")
        }
    }

    fun windowCameToFront() {
        (synchronized(plugins) { plugins["ContinuityPlugin"] } as? ContinuityPlugin)?.onResume()
    }

    fun windowLeft() {
        (synchronized(plugins) { plugins["ContinuityPlugin"] } as? ContinuityPlugin)?.onPause()
    }

    /** Rust's backend ended (the window turned the option off): the process goes. */
    @JvmStatic
    fun stopped(reason: String?) {
        if (reason != null) {
            Log.e(TAG, "the backend process stopped")
        }
        Handler(Looper.getMainLooper()).post { Process.killProcess(Process.myPid()) }
    }

    /** A message of a plugin for the Rust channel `id`. */
    @JvmStatic
    external fun nativeChannelSend(id: Long, data: String)

    /** One sync of the copy with its host; whether it finished. */
    @JvmStatic
    external fun nativeSyncOnce(): Boolean

    private fun rejection(data: String): String = failure(
        try {
            JSONObject(data).optString("message").ifBlank { "La llamada nativa falló." }
        } catch (_: Exception) {
            "La llamada nativa falló."
        }
    )

    private fun failure(message: String): String = JSONObject().put("ok", false).put("error", message).toString()
}

private class ChannelReader : JsonDeserializer<Channel>() {
    override fun deserialize(parser: JsonParser, context: DeserializationContext): Channel {
        val text = context.readValue(parser, String::class.java)
        val id = text.removePrefix(CHANNEL_PREFIX).toLongOrNull() ?: throw IllegalArgumentException("Canal inválido.")
        return Channel(id, { data -> NotiaBackendBridge.nativeChannelSend(id, data) }, NotiaBackendBridge.mapper)
    }
}

/**
 * The plugins take an activity, but in the backend's process they only use
 * what any context offers (files, SAF, notifications, assets, services).
 * This activity is never shown: it answers those through the service's
 * context. Whatever needs a real screen is sent to the window instead.
 */
internal class HeadlessActivity(base: Context) : Activity() {
    init {
        // A context of its own, so nothing this activity registers on it
        // reaches the application's.
        attachBaseContext(base.createConfigurationContext(base.resources.configuration))
    }
}

/**
 * The periodic sync of the backend's process (every 15 minutes with
 * network). Binding the service starts the backend if Android had closed
 * it; the binding lasts until the sync answers, at most a little under the
 * ten minutes WorkManager gives a run.
 */
class NotiaSyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val context = applicationContext
        if (!BackendProcess.enabled(context)) {
            return Result.success()
        }
        val answered = CountDownLatch(1)
        var finished = false
        val replies = HandlerThread("notia-periodic-sync-reply").apply { start() }
        val reply = Messenger(Handler(replies.looper) { message ->
            if (message.what == BackendProcess.SYNC_DONE) {
                finished = message.arg1 == 1
                answered.countDown()
            }
            true
        })
        val connection = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
                try {
                    Messenger(service).send(Message.obtain(null, BackendProcess.SYNC).apply { replyTo = reply })
                } catch (_: Exception) {
                    answered.countDown()
                }
            }

            override fun onServiceDisconnected(name: ComponentName?) {
                answered.countDown()
            }
        }
        val bound = try {
            context.bindService(Intent(context, NotiaBackendService::class.java), connection, Context.BIND_AUTO_CREATE)
        } catch (_: Exception) {
            false
        }
        try {
            if (bound) {
                answered.await(SYNC_LIMIT_MINUTES, TimeUnit.MINUTES)
            }
        } finally {
            if (bound) {
                try {
                    context.unbindService(connection)
                } catch (_: Exception) {
                }
            }
            replies.quitSafely()
        }
        return if (finished) Result.success() else Result.retry()
    }

    private companion object {
        const val SYNC_LIMIT_MINUTES = 9L
    }
}
