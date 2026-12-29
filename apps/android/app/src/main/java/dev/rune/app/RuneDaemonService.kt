package dev.rune.app

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

class RuneDaemonService : Service() {

    companion object {
        const val FG_CHANNEL_ID = "rune_daemon_fg"
        const val MSG_CHANNEL_ID = "rune_messages"
        private const val FG_NOTIFICATION_ID = 1001

        private val executor = Executors.newSingleThreadExecutor()

        @Volatile
        var bootstrap: DaemonBootstrap? = null
            private set

        @Volatile
        var startupError: String? = null
            private set

        const val ACTION_UPDATE_MEDIA_STATE = "dev.rune.app.ACTION_UPDATE_MEDIA_STATE"
        const val EXTRA_MEDIA_ACTIVE = "media_active"

        @Volatile
        private var readyLatch = CountDownLatch(1)

        private val serviceGen = AtomicLong(0L)

        fun ensureStarted(context: Context) {
            val intent = Intent(context, RuneDaemonService::class.java)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun setMediaCallActive(context: Context, active: Boolean) {
            try {
                val intent = Intent(context, RuneDaemonService::class.java).apply {
                    action = ACTION_UPDATE_MEDIA_STATE
                    putExtra(EXTRA_MEDIA_ACTIVE, active)
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    context.startForegroundService(intent)
                } else {
                    context.startService(intent)
                }
            } catch (_: Throwable) {
                // Ignore if service cannot be updated in background.
            }
        }

        fun awaitBootstrap(timeoutSec: Long = 15): Result<DaemonBootstrap> {
            bootstrap?.let { return Result.success(it) }
            readyLatch.await(timeoutSec, TimeUnit.SECONDS)
            bootstrap?.let { return Result.success(it) }
            return Result.failure(
                IllegalStateException(startupError ?: "Timed out waiting for rune-daemon"),
            )
        }
    }

    private var cpuWakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var mediaCallActive = false
    @Volatile
    private var serviceDestroyed = false
    private var instanceGen = 0L

    override fun onCreate() {
        super.onCreate()
        serviceDestroyed = false
        instanceGen = serviceGen.incrementAndGet()
        if (bootstrap == null) {
            readyLatch = CountDownLatch(1)
        }
        createNotificationChannels()
        startForegroundSafe(false)
        bootDaemonAsync()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_UPDATE_MEDIA_STATE) {
            val active = intent.getBooleanExtra(EXTRA_MEDIA_ACTIVE, false)
            mediaCallActive = active
            updatePowerLocks(active)
            startForegroundSafe(active)
        } else {
            startForegroundSafe(mediaCallActive)
        }
        if (bootstrap == null) {
            bootDaemonAsync()
        }
        return START_STICKY
    }

    private fun updatePowerLocks(active: Boolean) {
        try {
            if (active) {
                if (cpuWakeLock == null) {
                    val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager
                    cpuWakeLock = pm?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "rune:voice_call")?.apply {
                        setReferenceCounted(false)
                    }
                }
                if (cpuWakeLock?.isHeld == false) {
                    cpuWakeLock?.acquire(4 * 60 * 60 * 1000L) // bounded 4h safety timeout
                }
                if (wifiLock == null) {
                    val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                    val lockMode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                    } else {
                        @Suppress("DEPRECATION")
                        WifiManager.WIFI_MODE_FULL_HIGH_PERF
                    }
                    wifiLock = wm?.createWifiLock(lockMode, "rune:voice_wifi")?.apply {
                        setReferenceCounted(false)
                    }
                }
                if (wifiLock?.isHeld == false) {
                    wifiLock?.acquire()
                }
            } else {
                if (cpuWakeLock?.isHeld == true) cpuWakeLock?.release()
                if (wifiLock?.isHeld == true) wifiLock?.release()
            }
        } catch (_: Throwable) {
            // Best-effort wake/wifi locks.
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onTaskRemoved(rootIntent: Intent?) {
        // User swiped Rune away from Android Recents: immediately leave any active voice call
        // and send `call_leave` to peers so no ghost participant lingers in the voice room!
        val boot = bootstrap
        if (boot != null) {
            executor.execute {
                notifyLeaveActiveVoice(boot)
            }
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        serviceDestroyed = true
        val destroyedGen = instanceGen
        updatePowerLocks(false)
        // Dispatch NativeDaemon.stop() on the single-threaded daemon executor so it NEVER blocks
        // the Android main UI thread (zero ANR!) and cleanly serializes with start() without
        // clobbering a recreated Service instance's latch.
        executor.execute {
            try {
                if (serviceGen.get() == destroyedGen) {
                    NativeDaemon.stop()
                }
            } finally {
                if (serviceGen.get() == destroyedGen) {
                    bootstrap = null
                    startupError = null
                    readyLatch.countDown()
                    readyLatch = CountDownLatch(1)
                }
            }
        }
        super.onDestroy()
    }

    private fun notifyLeaveActiveVoice(boot: DaemonBootstrap) {
        try {
            val conn = (java.net.URL("${boot.baseUrl}/v1/voice/leave-active").openConnection() as java.net.HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 1500
                readTimeout = 2500
                doOutput = true
                setRequestProperty("Authorization", "Bearer ${boot.token}")
                setRequestProperty("Content-Type", "application/json")
                setRequestProperty("Origin", boot.uiUrl)
            }
            conn.outputStream.use { it.write("{}".toByteArray(Charsets.UTF_8)) }
            conn.responseCode
            conn.disconnect()
        } catch (_: Throwable) {
            // Best-effort cleanup on app swipe-away.
        }
    }

    private fun startForegroundSafe(mediaActive: Boolean) {
        val notif = buildForegroundNotification()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            var fgTypes = ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
            if (mediaActive) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    fgTypes = fgTypes or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                    val hasMic = ContextCompat.checkSelfPermission(
                        this,
                        Manifest.permission.RECORD_AUDIO,
                    ) == PackageManager.PERMISSION_GRANTED
                    if (hasMic) {
                        fgTypes = fgTypes or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                    }
                }
            }
            try {
                startForeground(FG_NOTIFICATION_ID, notif, fgTypes)
            } catch (_: SecurityException) {
                // Fallback safely if OS denies microphone FGS in background.
                startForeground(FG_NOTIFICATION_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
            }
        } else {
            startForeground(FG_NOTIFICATION_ID, notif)
        }
    }

    private fun createNotificationChannels() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = getSystemService(NotificationManager::class.java) ?: return

        val fgChannel = NotificationChannel(
            FG_CHANNEL_ID,
            "Rune Background Node",
            NotificationManager.IMPORTANCE_MIN,
        ).apply {
            description = "Keeps local E2EE daemon and P2P calls connected without Google servers"
            setShowBadge(false)
        }
        nm.createNotificationChannel(fgChannel)

        val msgChannel = NotificationChannel(
            MSG_CHANNEL_ID,
            "Rune Messages & Calls",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "Encrypted messages, whispers, and incoming calls"
            enableVibration(true)
        }
        nm.createNotificationChannel(msgChannel)
    }

    private fun buildForegroundNotification(): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val pending = PendingIntent.getActivity(this, 0, openIntent, piFlags)

        return NotificationCompat.Builder(this, FG_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Rune")
            .setContentText("E2EE P2P daemon active")
            .setOngoing(true)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_MIN)
            .setContentIntent(pending)
            .build()
    }

    private fun bootDaemonAsync() {
        executor.execute {
            if (serviceDestroyed) {
                readyLatch.countDown()
                return@execute
            }
            if (bootstrap != null) {
                readyLatch.countDown()
                return@execute
            }
            try {
                val webDir = extractWebAssetsIfNeeded()
                val res = NativeDaemon.start(filesDir.absolutePath, webDir.absolutePath)
                if (serviceDestroyed) {
                    NativeDaemon.stop()
                    return@execute
                }
                res.onSuccess { boot ->
                    bootstrap = boot
                    startupError = null
                }.onFailure { err ->
                    startupError = err.message ?: err.toString()
                }
            } catch (t: Throwable) {
                startupError = t.message ?: t.toString()
            } finally {
                readyLatch.countDown()
            }
        }
    }

    private fun extractWebAssetsIfNeeded(): File {
        val targetDir = File(filesDir, "web-dist")
        val stampFile = File(targetDir, ".version-stamp")
        val pkgInfo = packageManager.getPackageInfo(packageName, 0)
        val versionCode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            pkgInfo.longVersionCode
        } else {
            @Suppress("DEPRECATION")
            pkgInfo.versionCode.toLong()
        }
        val expectedStamp = "${pkgInfo.versionName}-$versionCode"

        if (
            targetDir.isDirectory &&
            File(targetDir, "index.html").isFile &&
            stampFile.isFile &&
            stampFile.readText().trim() == expectedStamp
        ) {
            return targetDir
        }

        if (targetDir.exists()) {
            targetDir.deleteRecursively()
        }
        targetDir.mkdirs()
        copyAssetTree("web", targetDir)
        stampFile.writeText(expectedStamp)
        return targetDir
    }

    private fun copyAssetTree(assetPath: String, destDir: File) {
        val children = assets.list(assetPath) ?: return
        if (children.isEmpty()) {
            destDir.parentFile?.mkdirs()
            assets.open(assetPath).use { input ->
                destDir.outputStream().use { output ->
                    input.copyTo(output)
                }
            }
        } else {
            destDir.mkdirs()
            for (child in children) {
                copyAssetTree("$assetPath/$child", File(destDir, child))
            }
        }
    }
}
