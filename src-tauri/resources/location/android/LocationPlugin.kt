package com.gabriel.notia

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Build
import android.os.Bundle
import android.os.CancellationSignal
import android.os.Looper
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/**
 * The location of this device, for «Compartir la ubicación de este
 * dispositivo». Rust decides when to read it and where it goes; this only
 * answers whether Android allows it, reads one position and shows the fixed
 * notification that says the device is sharing it.
 *
 * - `access`: whether the location is allowed while Notia is in use
 *   (precise or approximate) and «todo el tiempo».
 * - `requestPermissions` (Tauri's, by alias): `location` shows the system's
 *   dialog; `backgroundLocation` takes the person to the page where Android
 *   offers «Permitir todo el tiempo» (Android 11 and later).
 * - `currentLocation`: one fresh position, or the last one Android knows
 *   when it is recent. Never logs a position.
 * - `showNotice` / `clearNotice`: the notification lives while sharing is
 *   on, also with the app closed, so the sharing is never hidden.
 */
@TauriPlugin(
    permissions = [
        Permission(
            strings = [Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION],
            alias = "location"
        ),
        Permission(strings = [Manifest.permission.ACCESS_BACKGROUND_LOCATION], alias = "backgroundLocation")
    ]
)
class LocationPlugin(private val activity: Activity) : Plugin(activity) {

    private fun granted(permission: String): Boolean =
        activity.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun foregroundAllowed(): Boolean =
        granted(Manifest.permission.ACCESS_FINE_LOCATION) || granted(Manifest.permission.ACCESS_COARSE_LOCATION)

    // Before Android 10 the permission of the app in use covers the
    // background too.
    private fun backgroundAllowed(): Boolean = foregroundAllowed() &&
        (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || granted(Manifest.permission.ACCESS_BACKGROUND_LOCATION))

    @Command
    fun access(invoke: Invoke) {
        invoke.resolve(JSObject().put("foreground", foregroundAllowed()).put("background", backgroundAllowed()))
    }

    @Command
    fun currentLocation(invoke: Invoke) {
        if (!foregroundAllowed()) {
            invoke.resolve(failure("permission"))
            return
        }
        val manager = activity.getSystemService(Context.LOCATION_SERVICE) as? LocationManager
        if (manager == null) {
            invoke.resolve(failure("unavailable"))
            return
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && !manager.isLocationEnabled) {
            invoke.resolve(failure("disabled"))
            return
        }
        // Waiting for a fix blocks: never on the thread that called.
        Thread {
            try {
                val fresh = freshLocation(manager)
                val location = fresh ?: lastKnown(manager)
                if (location == null) {
                    invoke.resolve(failure("unavailable"))
                } else {
                    invoke.resolve(answer(location))
                }
            } catch (_: SecurityException) {
                invoke.resolve(failure("permission"))
            } catch (_: Exception) {
                invoke.resolve(failure("unavailable"))
            }
        }.start()
    }

    /** The provider that answers best with the permission Notia has. */
    private fun provider(manager: LocationManager): String? {
        val candidates = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            candidates.add(LocationManager.FUSED_PROVIDER)
        }
        candidates.add(LocationManager.NETWORK_PROVIDER)
        if (granted(Manifest.permission.ACCESS_FINE_LOCATION)) {
            candidates.add(LocationManager.GPS_PROVIDER)
        }
        return candidates.firstOrNull { name ->
            try {
                manager.allProviders.contains(name) && manager.isProviderEnabled(name)
            } catch (_: Exception) {
                false
            }
        }
    }

    @Suppress("DEPRECATION", "MissingPermission")
    private fun freshLocation(manager: LocationManager): Location? {
        val name = provider(manager) ?: return null
        val latch = CountDownLatch(1)
        var found: Location? = null
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val cancel = CancellationSignal()
            val executor = Executors.newSingleThreadExecutor()
            try {
                manager.getCurrentLocation(name, cancel, executor) { location ->
                    found = location
                    latch.countDown()
                }
                if (!latch.await(FIX_WAIT_SECONDS, TimeUnit.SECONDS)) {
                    cancel.cancel()
                }
            } finally {
                executor.shutdown()
            }
        } else {
            val listener = object : LocationListener {
                override fun onLocationChanged(location: Location) {
                    found = location
                    latch.countDown()
                }

                override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) {}
                override fun onProviderEnabled(provider: String) {}
                override fun onProviderDisabled(provider: String) {}
            }
            manager.requestSingleUpdate(name, listener, Looper.getMainLooper())
            if (!latch.await(FIX_WAIT_SECONDS, TimeUnit.SECONDS)) {
                manager.removeUpdates(listener)
            }
        }
        return found
    }

    /** The newest position Android already has, if it is recent. */
    @Suppress("MissingPermission")
    private fun lastKnown(manager: LocationManager): Location? {
        val newest = manager.allProviders
            .mapNotNull { name ->
                try {
                    manager.getLastKnownLocation(name)
                } catch (_: Exception) {
                    null
                }
            }
            .maxByOrNull { it.time } ?: return null
        val age = System.currentTimeMillis() - newest.time
        return if (age in 0..LAST_KNOWN_MAX_AGE_MS) newest else null
    }

    private fun answer(location: Location): JSObject {
        val result = JSObject()
            .put("ok", true)
            .put("latitude", location.latitude)
            .put("longitude", location.longitude)
            .put("at", if (location.time > 0) location.time else System.currentTimeMillis())
            .put("device", deviceName())
        if (location.hasAccuracy()) {
            result.put("accuracy", location.accuracy.toDouble())
        }
        return result
    }

    private fun failure(code: String): JSObject = JSObject().put("ok", false).put("code", code)

    private fun deviceName(): String {
        val maker = Build.MANUFACTURER.orEmpty().trim()
        val model = Build.MODEL.orEmpty().trim()
        return when {
            model.startsWith(maker, ignoreCase = true) -> model
            else -> "$maker $model".trim()
        }
    }

    @Command
    fun showNotice(invoke: Invoke) {
        try {
            val text = invoke.getArgs().getString("text", null) ?: ""
            val manager = activity.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val channel = NotificationChannel(CHANNEL_ID, "Ubicación compartida", NotificationManager.IMPORTANCE_LOW)
                channel.setShowBadge(false)
                manager.createNotificationChannel(channel)
            }
            val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(activity, CHANNEL_ID)
            } else {
                @Suppress("DEPRECATION")
                Notification.Builder(activity)
            }
            builder
                .setContentTitle("Notia comparte la ubicación")
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setSmallIcon(android.R.drawable.ic_menu_mylocation)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setShowWhen(false)
            activity.packageManager.getLaunchIntentForPackage(activity.packageName)?.let { launch ->
                val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
                builder.setContentIntent(PendingIntent.getActivity(activity, 1, launch, flags))
            }
            manager.notify(NOTIFICATION_ID, builder.build())
            invoke.resolve(JSObject().put("ok", true))
        } catch (_: Exception) {
            invoke.resolve(JSObject().put("ok", false))
        }
    }

    @Command
    fun clearNotice(invoke: Invoke) {
        try {
            val manager = activity.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            manager.cancel(NOTIFICATION_ID)
        } catch (_: Exception) {
        }
        invoke.resolve(JSObject().put("ok", true))
    }

    companion object {
        const val CHANNEL_ID = "notia-location"
        const val NOTIFICATION_ID = 0x4E0D
        const val FIX_WAIT_SECONDS = 30L
        const val LAST_KNOWN_MAX_AGE_MS = 30L * 60 * 1000
    }
}
