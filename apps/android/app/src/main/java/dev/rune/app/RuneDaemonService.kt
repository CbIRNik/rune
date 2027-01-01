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
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import java.io.File
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicLong

class RuneDaemonService : Service() {

    companion object {
        private const val TAG = "RuneDaemonService"
        const val FG_CHANNEL_ID = "rune_daemon_fg"
        const val MSG_CHANNEL_ID = "rune_messages"
        private const val FG_NOTIFICATION_ID = 1001

        private val executor = Executors.newSingleThreadExecutor { r ->
            Thread(r, "rune-daemon-coord").apply { isDaemon = true }
        }
        private val bootLock = Any()
        private val assetExtractLock = Any()

        @Volatile
        var bootstrap: DaemonBootstrap? = null
            private set

        @Volatile
        var startupError: String? = null
            private set

        private var bootFuture: CompletableFuture<DaemonBootstrap>? = null

        const val ACTION_UPDATE_MEDIA_STATE = "dev.rune.app.ACTION_UPDATE_MEDIA_STATE"
        const val EXTRA_MEDIA_ACTIVE = "media_active"

        private val serviceGen = AtomicLong(0L)

        /**
         * Starts the foreground service safely (never throwing `ForegroundServiceStartNotAllowedException`
         * on Android 12–15) AND immediately initiates daemon boot without waiting for asynchronous
         * Android Service Binder scheduling.
         */
        fun ensureStarted(context: Context) {
            val appCtx = context.applicationContext
            // Advance generation BEFORE booting so a queued `Service.onDestroy()` from a previous
            // instance can never race and stop the daemon needed by the newly opened Activity.
            serviceGen.incrementAndGet()
            ensureBootStarted(appCtx)
            val intent = Intent(appCtx, RuneDaemonService::class.java)
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    appCtx.startForegroundService(intent)
                } else {
                    appCtx.startService(intent)
                }
            } catch (t: Throwable) {
                Log.w(TAG, "startForegroundService deferred/denied, falling back to background service/in-process daemon: ${t.message}")
                try {
                    appCtx.startService(intent)
                } catch (_: Throwable) {
                    // Embedded Rust daemon still runs cleanly inside this process even if Android 12+
                    // temporarily blocks FGS launch before Activity reaches RESUMED.
                }
            }
        }

        fun setMediaCallActive(context: Context, active: Boolean) {
            // Never launch a foreground service just to report "idle" (avoids Android 12+ FGS exceptions in onDestroy).
            if (!active && bootstrap == null) return
            val appCtx = context.applicationContext
            try {
                val intent = Intent(appCtx, RuneDaemonService::class.java).apply {
                    action = ACTION_UPDATE_MEDIA_STATE
                    putExtra(EXTRA_MEDIA_ACTIVE, active)
                }
                if (active && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    appCtx.startForegroundService(intent)
                } else {
                    appCtx.startService(intent)
                }
            } catch (_: Throwable) {
                // Ignore if service cannot be updated in background.
            }
        }

        /**
         * Idempotently starts (or returns the in-flight) single-flight boot future for `librune_android.so`.
         * Completely eliminates the old `readyLatch` replacement race where `MainActivity` could block
         * forever on an orphaned `CountDownLatch` while `Service.onCreate()` replaced it.
         */
        private fun ensureBootStarted(appContext: Context, forceRetry: Boolean = false): CompletableFuture<DaemonBootstrap> {
            synchronized(bootLock) {
                bootstrap?.let { ready ->
                    return CompletableFuture.completedFuture(ready)
                }
                val existing = bootFuture
                if (!forceRetry && existing != null && !existing.isCompletedExceptionally && !existing.isCancelled) {
                    return existing
                }
                val future = CompletableFuture<DaemonBootstrap>()
                bootFuture = future
                startupError = null
                executor.execute {
                    try {
                        bootstrap?.let { already ->
                            future.complete(already)
                            return@execute
                        }
                        val webDir = extractWebAssetsIfNeeded(appContext)
                        val res = NativeDaemon.start(appContext.filesDir.absolutePath, webDir.absolutePath)
                        res.onSuccess { boot ->
                            synchronized(bootLock) {
                                bootstrap = boot
                                startupError = null
                            }
                            future.complete(boot)
                        }.onFailure { err ->
                            val msg = err.message ?: err.toString()
                            Log.e(TAG, "NativeDaemon.start failed: $msg", err)
                            synchronized(bootLock) {
                                startupError = msg
                                if (bootFuture === future) {
                                    bootFuture = null
                                }
                            }
                            future.completeExceptionally(err)
                        }
                    } catch (t: Throwable) {
                        val msg = t.message ?: t.toString()
                        Log.e(TAG, "Unexpected Android daemon boot error: $msg", t)
                        synchronized(bootLock) {
                            startupError = msg
                            if (bootFuture === future) {
                                bootFuture = null
                            }
                        }
                        future.completeExceptionally(t)
                    }
                }
                return future
            }
        }

        fun awaitBootstrap(context: Context, timeoutSec: Long = 20, forceRetry: Boolean = false): Result<DaemonBootstrap> {
            bootstrap?.let { return Result.success(it) }
            val future = ensureBootStarted(context.applicationContext, forceRetry = forceRetry)
            return try {
                val boot = future.get(timeoutSec, TimeUnit.SECONDS)
                Result.success(boot)
            } catch (e: TimeoutException) {
                Result.failure(
                    IllegalStateException(startupError ?: "Timed out waiting for rune-daemon (${timeoutSec}s)"),
                )
            } catch (e: ExecutionException) {
                val cause = e.cause ?: e
                Result.failure(
                    IllegalStateException(cause.message ?: startupError ?: "Failed to start rune-daemon", cause),
                )
            } catch (e: InterruptedException) {
                Thread.currentThread().interrupt()
                Result.failure(IllegalStateException("Interrupted while starting rune-daemon"))
            } catch (t: Throwable) {
                Result.failure(IllegalStateException(t.message ?: "Failed to start rune-daemon", t))
            }
        }

        /**
         * Atomically extracts `assets/web` into `filesDir/web-dist` using a staging directory so
         * interrupted installs/updates or concurrent startups can NEVER leave partial/broken JS chunks.
         */
        private fun extractWebAssetsIfNeeded(context: Context): File {
            synchronized(assetExtractLock) {
                val filesDir = context.filesDir
                val targetDir = File(filesDir, "web-dist")
                val stampFile = File(targetDir, ".version-stamp")
                val assetsSubdir = File(targetDir, "assets")
                val pkgInfo = context.packageManager.getPackageInfo(context.packageName, 0)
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
                    assetsSubdir.isDirectory &&
                    (assetsSubdir.list()?.isNotEmpty() == true) &&
                    stampFile.isFile &&
                    runCatching { stampFile.readText().trim() == expectedStamp }.getOrDefault(false)
                ) {
                    return targetDir
                }

                // Clean up any stale temporary extraction directories from prior interrupted launches.
                filesDir.listFiles()?.forEach { child ->
                    if (child.name.startsWith("web-dist.tmp.") || child.name.startsWith("web-dist.old.")) {
                        runCatching { child.deleteRecursively() }
                    }
                }

                val stagingDir = File(filesDir, "web-dist.tmp.${System.currentTimeMillis()}")
                if (stagingDir.exists()) {
                    stagingDir.deleteRecursively()
                }
                if (!stagingDir.mkdirs()) {
                    throw IllegalStateException("Failed to create web-dist staging directory")
                }

                try {
                    copyAssetTree(context, "web", stagingDir)
                    val stagedIndex = File(stagingDir, "index.html")
                    if (!stagedIndex.isFile || stagedIndex.length() == 0L) {
                        throw IllegalStateException("Extracted web assets missing index.html")
                    }
                    File(stagingDir, ".version-stamp").writeText(expectedStamp)

                    val backupDir = File(filesDir, "web-dist.old.${System.currentTimeMillis()}")
                    if (targetDir.exists()) {
                        if (!targetDir.renameTo(backupDir)) {
                            targetDir.deleteRecursively()
                        }
                    }
                    if (!stagingDir.renameTo(targetDir)) {
                        // Fallback if rename across mount/dir state fails: copy cleanly into targetDir.
                        if (targetDir.exists()) targetDir.deleteRecursively()
                        stagingDir.copyRecursively(targetDir, overwrite = true)
                        stagingDir.deleteRecursively()
                    }
                    if (backupDir.exists()) {
                        runCatching { backupDir.deleteRecursively() }
                    }
                    return targetDir
                } catch (t: Throwable) {
                    runCatching { stagingDir.deleteRecursively() }
                    throw t
                }
            }
        }

        private fun copyAssetTree(context: Context, assetPath: String, destDir: File) {
            val children = context.assets.list(assetPath) ?: return
            if (children.isEmpty()) {
                destDir.parentFile?.mkdirs()
                context.assets.open(assetPath).use { input ->
                    destDir.outputStream().use { output ->
                        input.copyTo(output)
                    }
                }
            } else {
                destDir.mkdirs()
                for (child in children) {
                    copyAssetTree(context, "$assetPath/$child", File(destDir, child))
                }
            }
        }
    }

    private var cpuWakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var mediaCallActive = false
    private var instanceGen = 0L

    override fun onCreate() {
        super.onCreate()
        instanceGen = serviceGen.incrementAndGet()
        createNotificationChannels()
        startForegroundSafe(false)
        ensureBootStarted(applicationContext)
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
        ensureBootStarted(applicationContext)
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
        val destroyedGen = instanceGen
        updatePowerLocks(false)
        // Dispatch NativeDaemon.stop() on the single-threaded daemon executor so it NEVER blocks
        // the Android main UI thread (zero ANR!) and cleanly serializes with start() without
        // clobbering a recreated Service instance.
        executor.execute {
            if (serviceGen.get() != destroyedGen) {
                return@execute
            }
            try {
                NativeDaemon.stop()
            } finally {
                synchronized(bootLock) {
                    if (serviceGen.get() == destroyedGen) {
                        bootstrap = null
                        startupError = null
                        bootFuture = null
                    }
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
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                var fgTypes = ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
                if (mediaActive && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    fgTypes = fgTypes or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                    val hasMic = ContextCompat.checkSelfPermission(
                        this,
                        Manifest.permission.RECORD_AUDIO,
                    ) == PackageManager.PERMISSION_GRANTED
                    if (hasMic) {
                        fgTypes = fgTypes or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                    }
                }
                try {
                    startForeground(FG_NOTIFICATION_ID, notif, fgTypes)
                } catch (_: Throwable) {
                    // Fallback safely if OS denies microphone/media FGS in background on Android 14+.
                    startForeground(FG_NOTIFICATION_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
                }
            } else {
                startForeground(FG_NOTIFICATION_ID, notif)
            }
        } catch (t: Throwable) {
            // Never crash the app process on Android 12–15 `ForegroundServiceStartNotAllowedException`.
            Log.w(TAG, "startForeground denied by OS: ${t.message}")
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
}
