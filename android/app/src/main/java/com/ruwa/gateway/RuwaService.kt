package com.ruwa.gateway

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import kotlin.concurrent.thread

class RuwaService : Service() {

    private var process: Process? = null
    private var logThread: Thread? = null
    private var wakeLock: PowerManager.WakeLock? = null
    @Volatile
    private var stopping = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        ensureChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopGateway()
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_RESTART -> {
                stopGateway()
                startGateway()
            }
            ACTION_START, null -> {
                startGateway()
            }
        }
        return START_STICKY
    }

    private fun startGateway() {
        if (process?.isAlive == true) return

        val config = RuwaConfigStore.load(this)
        promoteForeground("Starting ${config.mode.label} on :${config.port}…")
        RuwaState.setStatus(ServerStatus.STARTING, activeUrl = config.localUrl)

        val binary = File(applicationInfo.nativeLibraryDir, BINARY_NAME)
        if (!binary.exists()) {
            val msg = "Binary $BINARY_NAME not found in ${applicationInfo.nativeLibraryDir}. " +
                "Place aarch64-linux-android binary at app/src/main/jniLibs/arm64-v8a/$BINARY_NAME."
            RuwaState.appendLog("ERROR: $msg")
            RuwaState.setStatus(ServerStatus.ERROR, error = msg)
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return
        }

        val dataDir = File(filesDir, "ruwa").apply { mkdirs() }
        File(dataDir, "storages").mkdirs()
        val filesFolder = File(dataDir, "files").apply { mkdirs() }
        val dbFile = File(dataDir, "whatsapp.db")

        if (config.keepWakeLock) {
            acquireWakeLock()
        }

        val cmd = listOf(binary.absolutePath) + config.toArgs()
        RuwaState.appendLog("Starting: ${cmd.drop(1).joinToString(" ")}")

        try {
            stopping = false
            val pb = ProcessBuilder(cmd)
                .directory(dataDir)
                .redirectErrorStream(true)

            pb.environment().apply {
                put("DB_URI", "file:${dbFile.absolutePath}")
                put("WHATSAPP_FILES_FOLDER", filesFolder.absolutePath)
                put("HOME", dataDir.absolutePath)
                put("TMPDIR", cacheDir.absolutePath)
            }

            val proc = pb.start()
            process = proc
            RuwaState.setStatus(ServerStatus.RUNNING, activeUrl = config.localUrl)
            promoteForeground("Running ${config.mode.label} on ${config.host}:${config.port}")

            logThread = thread(start = true, isDaemon = true, name = "ruwa-log-reader") {
                try {
                    BufferedReader(InputStreamReader(proc.inputStream)).use { reader ->
                        var line: String?
                        while (reader.readLine().also { line = it } != null) {
                            line?.let { RuwaState.appendLog(it) }
                        }
                    }
                } catch (_: Exception) {
                    // Stream closed on process exit.
                }

                val code = try {
                    proc.waitFor()
                } catch (_: InterruptedException) {
                    -1
                }

                process = null
                releaseWakeLock()

                if (stopping) {
                    RuwaState.appendLog("Server stopped (exit $code).")
                    RuwaState.setStatus(ServerStatus.STOPPED)
                } else {
                    val err = "Process exited unexpectedly (code $code)"
                    RuwaState.appendLog("ERROR: $err")
                    RuwaState.setStatus(ServerStatus.ERROR, error = err)
                    stopForeground(STOP_FOREGROUND_REMOVE)
                    stopSelf()
                }
            }
        } catch (e: Exception) {
            val err = e.message ?: e.javaClass.simpleName
            RuwaState.appendLog("ERROR: failed to launch: $err")
            RuwaState.setStatus(ServerStatus.ERROR, error = err)
            releaseWakeLock()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
    }

    private fun stopGateway() {
        stopping = true
        val proc = process ?: run {
            RuwaState.setStatus(ServerStatus.STOPPED)
            releaseWakeLock()
            return
        }
        RuwaState.appendLog("Stopping server…")
        proc.destroy()
        try {
            logThread?.join(2000)
        } catch (_: InterruptedException) {
        }
        if (proc.isAlive) {
            proc.destroyForcibly()
        }
        process = null
        releaseWakeLock()
        RuwaState.setStatus(ServerStatus.STOPPED)
    }

    override fun onDestroy() {
        stopGateway()
        super.onDestroy()
    }

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "RuwaGateway::ServerLock").apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    private fun releaseWakeLock() {
        try {
            if (wakeLock?.isHeld == true) wakeLock?.release()
        } catch (_: Exception) {
        }
        wakeLock = null
    }

    private fun ensureChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val mgr = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.notif_channel_name),
                NotificationManager.IMPORTANCE_LOW
            ).apply {
                description = getString(R.string.notif_channel_desc)
            }
            mgr.createNotificationChannel(channel)
        }
    }

    private fun promoteForeground(text: String) {
        val notification = buildNotification(text)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIF_ID, notification)
        }
    }

    private fun buildNotification(text: String): Notification {
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val stopIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, RuwaService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_upload_done)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(text)
            .setOngoing(true)
            .setContentIntent(openIntent)
            .addAction(android.R.drawable.ic_media_pause, "Stop", stopIntent)
            .build()
    }

    companion object {
        const val BINARY_NAME = "libruwa.so"
        const val ACTION_START = "com.ruwa.gateway.START"
        const val ACTION_STOP = "com.ruwa.gateway.STOP"
        const val ACTION_RESTART = "com.ruwa.gateway.RESTART"

        private const val CHANNEL_ID = "ruwa_gateway_service"
        private const val NOTIF_ID = 1001

        fun start(context: Context) {
            val intent = Intent(context, RuwaService::class.java).setAction(ACTION_START)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun stop(context: Context) {
            context.startService(
                Intent(context, RuwaService::class.java).setAction(ACTION_STOP)
            )
        }

        fun restart(context: Context) {
            val intent = Intent(context, RuwaService::class.java).setAction(ACTION_RESTART)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }
    }
}
