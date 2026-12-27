package dev.rune.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.ViewGroup
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.biometric.BiometricPrompt
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger

class MainActivity : AppCompatActivity() {

    private lateinit var rootContainer: FrameLayout
    private var webView: WebView? = null
    private var daemonBootstrap: DaemonBootstrap? = null
    private var allowedUiOrigin: String = ""
    private var fileChooserCallback: ValueCallback<Array<Uri>>? = null
    private var pendingWebPermissionRequest: PermissionRequest? = null
    private val notifIdGen = AtomicInteger(2000)
    private val bootExecutor = Executors.newSingleThreadExecutor()
    private val bioExecutor = Executors.newSingleThreadExecutor()
    private val pluginExecutor = Executors.newCachedThreadPool()
    private val mainHandler = Handler(Looper.getMainLooper())
    private var activeAudioMode: String = "idle"
    private val audioModeGuardRunnable = Runnable { applyAndroidHiFiAudioRouting() }

    private val fileChooserLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        val cb = fileChooserCallback
        fileChooserCallback = null
        if (cb == null) return@registerForActivityResult
        if (result.resultCode != RESULT_OK || result.data == null) {
            cb.onReceiveValue(null)
            return@registerForActivityResult
        }
        val data = result.data!!
        val uris = mutableListOf<Uri>()
        data.clipData?.let { clip ->
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i).uri?.let { uris.add(it) }
            }
        }
        if (uris.isEmpty()) {
            data.data?.let { uris.add(it) }
        }
        cb.onReceiveValue(if (uris.isEmpty()) null else uris.toTypedArray())
    }

    private val runtimePermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) { results ->
        val req = pendingWebPermissionRequest
        pendingWebPermissionRequest = null
        if (req != null) {
            val grantList = mutableListOf<String>()
            for (res in req.resources) {
                when (res) {
                    PermissionRequest.RESOURCE_AUDIO_CAPTURE -> {
                        val granted = results[Manifest.permission.RECORD_AUDIO] == true ||
                            hasPermission(Manifest.permission.RECORD_AUDIO)
                        if (granted) grantList.add(res)
                    }
                    PermissionRequest.RESOURCE_VIDEO_CAPTURE -> {
                        val granted = results[Manifest.permission.CAMERA] == true ||
                            hasPermission(Manifest.permission.CAMERA)
                        if (granted) grantList.add(res)
                    }
                }
            }
            if (grantList.isNotEmpty()) {
                req.grant(grantList.toTypedArray())
            } else {
                req.deny()
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        WindowCompat.getInsetsController(window, window.decorView)?.apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }

        rootContainer = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        ViewCompat.setOnApplyWindowInsetsListener(rootContainer) { view, windowInsets ->
            val insets = windowInsets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime(),
            )
            view.setPadding(insets.left, insets.top, insets.right, insets.bottom)
            windowInsets
        }
        setContentView(rootContainer)

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    val wv = webView
                    if (wv == null) {
                        moveTaskToBack(true)
                        return
                    }
                    wv.evaluateJavascript(
                        "(function(){ return Boolean(window.__runeHandleAndroidBack && window.__runeHandleAndroidBack()); })()",
                    ) { result ->
                        if (result != "true") {
                            moveTaskToBack(true)
                        }
                    }
                }
            },
        )

        requestNotificationPermissionIfNeeded()
        RuneDaemonService.ensureStarted(this)

        bootExecutor.execute {
            val res = RuneDaemonService.awaitBootstrap(20)
            runOnUiThread {
                res.onSuccess { bootstrap ->
                    initWebView(bootstrap)
                }.onFailure { err ->
                    showBootError(err.message ?: "Failed to start local rune-daemon")
                }
            }
        }
    }

    override fun onDestroy() {
        val boot = daemonBootstrap
        if (isFinishing && boot != null) {
            // Fire quick best-effort voice leave on explicit Activity finish (never on config change).
            Thread {
                postLocalDaemon(boot, "/v1/voice/leave-active", "{}")
            }.start()
        }
        pluginExecutor.shutdownNow()
        bioExecutor.shutdownNow()
        bootExecutor.shutdownNow()
        mainHandler.removeCallbacks(audioModeGuardRunnable)
        activeAudioMode = "idle"
        applyAndroidHiFiAudioRouting()
        webView?.let { wv ->
            rootContainer.removeView(wv)
            wv.destroy()
        }
        webView = null
        super.onDestroy()
    }

    private fun hasPermission(permission: String): Boolean {
        return ContextCompat.checkSelfPermission(this, permission) ==
            PackageManager.PERMISSION_GRANTED
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !hasPermission(Manifest.permission.POST_NOTIFICATIONS)
        ) {
            runtimePermissionLauncher.launch(arrayOf(Manifest.permission.POST_NOTIFICATIONS))
        }
    }

    private fun hasExternalHeadset(am: AudioManager): Boolean {
        return try {
            val outs = am.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
            outs.any { dev ->
                dev.type == AudioDeviceInfo.TYPE_WIRED_HEADSET ||
                    dev.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES ||
                    dev.type == AudioDeviceInfo.TYPE_USB_HEADSET ||
                    dev.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP ||
                    dev.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
                    (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                        (dev.type == AudioDeviceInfo.TYPE_BLE_HEADSET ||
                            dev.type == AudioDeviceInfo.TYPE_BLE_SPEAKER))
            }
        } catch (_: Throwable) {
            false
        }
    }

    /**
     * Prevents Android Chromium WebView from locking the audio HAL into `MODE_IN_COMMUNICATION`
     * + narrowband telephony DSP / Bluetooth HFP SCO ("barrel / call-mode" audio effect).
     * Keeps full 48kHz stereo `STREAM_MUSIC` (`MODE_NORMAL`) on speaker & Bluetooth A2DP!
     */
    private fun applyAndroidHiFiAudioRouting() {
        try {
            val am = getSystemService(AUDIO_SERVICE) as? AudioManager ?: return
            if (activeAudioMode == "idle") {
                am.mode = AudioManager.MODE_NORMAL
                @Suppress("DEPRECATION")
                am.isSpeakerphoneOn = false
                volumeControlStream = AudioManager.USE_DEFAULT_STREAM_TYPE
                return
            }
            volumeControlStream = AudioManager.STREAM_MUSIC
            am.mode = AudioManager.MODE_NORMAL
            @Suppress("DEPRECATION")
            if (am.isBluetoothScoOn) {
                am.stopBluetoothSco()
                am.isBluetoothScoOn = false
            }
            val externalHeadset = hasExternalHeadset(am)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                am.clearCommunicationDevice()
                if (!externalHeadset) {
                    val speaker = am.availableCommunicationDevices.firstOrNull {
                        it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
                    }
                    if (speaker != null) {
                        am.setCommunicationDevice(speaker)
                    }
                }
            } else {
                @Suppress("DEPRECATION")
                am.isSpeakerphoneOn = !externalHeadset
            }
        } catch (_: Throwable) {
            // Best-effort OEM audio routing.
        }
    }

    private fun scheduleHiFiAudioGuards(mode: String) {
        activeAudioMode = mode
        mainHandler.removeCallbacks(audioModeGuardRunnable)
        applyAndroidHiFiAudioRouting()
        if (mode != "idle") {
            // Re-assert MODE_NORMAL after Chromium's async getUserMedia audio-focus hook fires
            mainHandler.postDelayed(audioModeGuardRunnable, 280)
            mainHandler.postDelayed(audioModeGuardRunnable, 900)
            mainHandler.postDelayed(audioModeGuardRunnable, 2000)
        }
    }

    private fun showBootError(message: String) {
        val tv = TextView(this).apply {
            text = "Rune failed to start:\n$message"
            setTextColor(Color.parseColor("#E47D7D"))
            textSize = 14f
            setPadding(48, 96, 48, 48)
        }
        rootContainer.removeAllViews()
        rootContainer.addView(tv)
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun initWebView(bootstrap: DaemonBootstrap) {
        daemonBootstrap = bootstrap
        allowedUiOrigin = bootstrap.uiUrl
        val initScript = "window.__RUNE_DESKTOP_IPC__ = ${bootstrap.toWebBootstrapJson()};"

        val wv = WebView(this).apply {
            setBackgroundColor(Color.BLACK)
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
            overScrollMode = WebView.OVER_SCROLL_NEVER
            settings.apply {
                javaScriptEnabled = true
                domStorageEnabled = true
                databaseEnabled = true
                mediaPlaybackRequiresUserGesture = false
                useWideViewPort = true
                loadWithOverviewMode = true
                textZoom = 100
                setSupportZoom(false)
                builtInZoomControls = false
                displayZoomControls = false
                allowFileAccess = false
                allowContentAccess = true
                setSupportMultipleWindows(false)
                mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
                cacheMode = WebSettings.LOAD_DEFAULT
            }
            addJavascriptInterface(AndroidJsBridge(), "__RUNE_ANDROID__")
        }

        if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
            WebViewCompat.addDocumentStartJavaScript(wv, initScript, setOf(bootstrap.uiUrl))
        }

        wv.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(
                view: WebView?,
                request: WebResourceRequest?,
            ): Boolean {
                val url = request?.url?.toString() ?: return false
                if (url.startsWith(allowedUiOrigin) || url == "about:blank") {
                    return false
                }
                if (url.startsWith("https://") || url.startsWith("http://")) {
                    openExternalBrowser(url)
                }
                return true
            }

            override fun onPageStarted(view: WebView?, url: String?, favicon: android.graphics.Bitmap?) {
                super.onPageStarted(view, url, favicon)
                view?.evaluateJavascript(initScript, null)
            }
        }

        wv.webChromeClient = object : WebChromeClient() {
            override fun onPermissionRequest(request: PermissionRequest?) {
                if (request == null) return
                val origin = request.origin?.toString() ?: ""
                if (!origin.startsWith("http://127.0.0.1")) {
                    request.deny()
                    return
                }
                runOnUiThread {
                    val needed = mutableListOf<String>()
                    val immediatelyGrantable = mutableListOf<String>()
                    for (res in request.resources) {
                        when (res) {
                            PermissionRequest.RESOURCE_AUDIO_CAPTURE -> {
                                if (hasPermission(Manifest.permission.RECORD_AUDIO)) {
                                    immediatelyGrantable.add(res)
                                } else {
                                    needed.add(Manifest.permission.RECORD_AUDIO)
                                }
                            }
                            PermissionRequest.RESOURCE_VIDEO_CAPTURE -> {
                                if (hasPermission(Manifest.permission.CAMERA)) {
                                    immediatelyGrantable.add(res)
                                } else {
                                    needed.add(Manifest.permission.CAMERA)
                                }
                            }
                        }
                    }
                    if (needed.isEmpty()) {
                        if (immediatelyGrantable.isNotEmpty()) {
                            request.grant(immediatelyGrantable.toTypedArray())
                        } else {
                            request.deny()
                        }
                    } else {
                        pendingWebPermissionRequest?.deny()
                        pendingWebPermissionRequest = request
                        runtimePermissionLauncher.launch(needed.toTypedArray())
                    }
                }
            }

            override fun onShowFileChooser(
                webView: WebView?,
                filePathCallback: ValueCallback<Array<Uri>>?,
                fileChooserParams: FileChooserParams?,
            ): Boolean {
                fileChooserCallback?.onReceiveValue(null)
                fileChooserCallback = filePathCallback
                val intent = Intent(Intent.ACTION_GET_CONTENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "*/*"
                    putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                }
                return try {
                    fileChooserLauncher.launch(Intent.createChooser(intent, "Attach file"))
                    true
                } catch (_: Throwable) {
                    fileChooserCallback = null
                    false
                }
            }
        }

        rootContainer.removeAllViews()
        rootContainer.addView(wv)
        webView = wv
        wv.loadUrl(bootstrap.uiUrl)
    }

    private fun openExternalBrowser(url: String) {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        } catch (_: Throwable) {
            // No browser available.
        }
    }

    private fun postSystemNotification(title: String, body: String) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !hasPermission(Manifest.permission.POST_NOTIFICATIONS)
        ) {
            return
        }
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val pending = PendingIntent.getActivity(this, 1, openIntent, piFlags)

        val notification = NotificationCompat.Builder(this, RuneDaemonService.MSG_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title.ifBlank { "Rune" })
            .setContentText(body)
            .setAutoCancel(true)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(pending)
            .build()

        try {
            NotificationManagerCompat.from(this).notify(notifIdGen.incrementAndGet(), notification)
        } catch (_: SecurityException) {
            // Notification permission revoked by user.
        }
    }

    private fun launchApkInstaller(apkPath: String) {
        val file = File(apkPath)
        if (!file.isFile) {
            Toast.makeText(this, "Update APK not found", Toast.LENGTH_SHORT).show()
            return
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !packageManager.canRequestPackageInstalls()
        ) {
            Toast.makeText(
                this,
                "Allow Rune to install verified updates, then tap Install again",
                Toast.LENGTH_LONG,
            ).show()
            val settingsIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:$packageName"),
            )
            startActivity(settingsIntent)
            return
        }
        val uri = FileProvider.getUriForFile(this, "$packageName.fileprovider", file)
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        startActivity(installIntent)
    }

    inner class AndroidJsBridge {
        @JavascriptInterface
        fun notify(title: String, body: String) {
            runOnUiThread { postSystemNotification(title, body) }
        }

        @JavascriptInterface
        fun installApk(apkPath: String) {
            runOnUiThread { launchApkInstaller(apkPath) }
        }

        @JavascriptInterface
        fun requestPermissions() {
            runOnUiThread {
                val perms = mutableListOf(
                    Manifest.permission.RECORD_AUDIO,
                    Manifest.permission.CAMERA,
                )
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    perms.add(Manifest.permission.POST_NOTIFICATIONS)
                }
                val missing = perms.filter { !hasPermission(it) }
                if (missing.isNotEmpty()) {
                    runtimePermissionLauncher.launch(missing.toTypedArray())
                }
            }
        }

        @JavascriptInterface
        fun openExternalUrl(url: String) {
            if (url.startsWith("https://") || url.startsWith("http://")) {
                runOnUiThread { openExternalBrowser(url) }
            }
        }

        @JavascriptInterface
        fun isAndroid(): Boolean = true

        @JavascriptInterface
        fun listPlugins(): String {
            return YoutubeNewPipePlugin.listPluginsJson(this@MainActivity).toString()
        }

        @JavascriptInterface
        fun installPlugin(callbackId: String, pluginId: String) {
            pluginExecutor.execute {
                if (pluginId != YoutubeNewPipePlugin.PLUGIN_ID) {
                    resolvePluginCallback(
                        callbackId,
                        JSONObject().put("ok", false).put("error", "Unknown Android plugin: $pluginId"),
                    )
                    return@execute
                }
                try {
                    val status = YoutubeNewPipePlugin.installOrUpdate(this@MainActivity)
                    resolvePluginCallback(callbackId, JSONObject().put("ok", true).put("plugin", status))
                } catch (e: Throwable) {
                    resolvePluginCallback(
                        callbackId,
                        JSONObject().put("ok", false).put("error", e.message ?: "Failed to enable NewPipeExtractor"),
                    )
                }
            }
        }

        @JavascriptInterface
        fun updatePlugin(callbackId: String, pluginId: String) {
            installPlugin(callbackId, pluginId)
        }

        @JavascriptInterface
        fun removePlugin(callbackId: String, pluginId: String) {
            pluginExecutor.execute {
                if (pluginId != YoutubeNewPipePlugin.PLUGIN_ID) {
                    resolvePluginCallback(
                        callbackId,
                        JSONObject().put("ok", false).put("error", "Unknown Android plugin: $pluginId"),
                    )
                    return@execute
                }
                try {
                    val status = YoutubeNewPipePlugin.remove(this@MainActivity)
                    resolvePluginCallback(callbackId, JSONObject().put("ok", true).put("plugin", status))
                } catch (e: Throwable) {
                    resolvePluginCallback(
                        callbackId,
                        JSONObject().put("ok", false).put("error", e.message ?: "Failed to disable plugin"),
                    )
                }
            }
        }

        @JavascriptInterface
        fun resolveAudioUrl(callbackId: String, url: String) {
            pluginExecutor.execute {
                val boot = daemonBootstrap
                if (boot == null) {
                    resolvePluginCallback(callbackId, JSONObject().put("ok", false).put("error", "Daemon not ready"))
                    return@execute
                }
                try {
                    val extracted = YoutubeNewPipePlugin.resolveYoutubeAudio(this@MainActivity, url)
                    val hdrsJson = JSONObject()
                    for ((k, v) in extracted.headers) {
                        hdrsJson.put(k, v)
                    }
                    val regBody = JSONObject()
                        .put("source_url", extracted.sourceUrl)
                        .put("stream_url", extracted.streamUrl)
                        .put("title", extracted.title)
                        .put("author", extracted.author)
                        .put("duration_sec", extracted.durationSec)
                        .put("thumbnail_url", extracted.thumbnailUrl ?: JSONObject.NULL)
                        .put("mime_type", extracted.mimeType)
                        .put("source", "youtube")
                        .put("plugin_id", YoutubeNewPipePlugin.PLUGIN_ID)
                        .put("headers", hdrsJson)
                        .toString()

                    val registered = postLocalDaemon(boot, "/v1/audio-share/register", regBody)
                    if (registered == null || !registered.has("proxy_path")) {
                        val err = registered?.optString("error")?.takeIf { it.isNotBlank() }
                            ?: "Не удалось зарегистрировать аудиопоток в локальном прокси"
                        resolvePluginCallback(callbackId, JSONObject().put("ok", false).put("error", err))
                        return@execute
                    }
                    resolvePluginCallback(callbackId, JSONObject().put("ok", true).put("track", registered))
                } catch (e: Throwable) {
                    resolvePluginCallback(
                        callbackId,
                        JSONObject().put("ok", false).put("error", e.message ?: "YouTube extraction error"),
                    )
                }
            }
        }

        @JavascriptInterface
        fun setAudioMode(mode: String) {
            val normalized = when (mode.lowercase()) {
                "voice", "music" -> mode.lowercase()
                else -> "idle"
            }
            runOnUiThread {
                scheduleHiFiAudioGuards(normalized)
            }
        }

        @JavascriptInterface
        fun biometricStatus(profileId: String): String {
            val supported = BiometricVault.isSupported(this@MainActivity)
            val enrolled = supported && BiometricVault.hasStoredSecret(this@MainActivity, profileId)
            return JSONObject()
                .put("supported", supported)
                .put("enrolled", enrolled)
                .put("label", "Touch ID / Биометрия")
                .toString()
        }

        @JavascriptInterface
        fun enrollBiometric(callbackId: String, profileId: String, password: String) {
            bioExecutor.execute {
                val boot = daemonBootstrap
                if (boot == null) {
                    resolveBioCallback(callbackId, JSONObject().put("ok", false).put("error", "Daemon not ready"))
                    return@execute
                }
                if (!BiometricVault.isSupported(this@MainActivity)) {
                    resolveBioCallback(callbackId, JSONObject().put("ok", false).put("error", "Биометрия не настроена на этом устройстве"))
                    return@execute
                }
                val verifyResp = postLocalDaemon(
                    boot,
                    "/v1/biometric/verify-password",
                    JSONObject().put("profile_id", profileId).put("password", password).toString(),
                )
                if (verifyResp == null || !verifyResp.optBoolean("ok", false)) {
                    val errMsg = verifyResp?.optString("error")?.takeIf { it.isNotBlank() }
                        ?: "Неверный локальный пароль устройства"
                    resolveBioCallback(callbackId, JSONObject().put("ok", false).put("error", errMsg))
                    return@execute
                }
                runOnUiThread {
                    showBiometricPrompt(
                        title = "Включить вход по биометрии",
                        subtitle = "Подтвердите отпечатком пальца или лицом для профиля Rune",
                        onSuccess = {
                            bioExecutor.execute {
                                try {
                                    BiometricVault.encryptAndStore(this@MainActivity, profileId, password)
                                    postLocalDaemon(
                                        boot,
                                        "/v1/biometric/set-flag",
                                        JSONObject().put("profile_id", profileId).put("enabled", true).toString(),
                                    )
                                    resolveBioCallback(callbackId, JSONObject().put("ok", true))
                                } catch (e: Throwable) {
                                    BiometricVault.deleteSecret(this@MainActivity, profileId)
                                    resolveBioCallback(
                                        callbackId,
                                        JSONObject().put("ok", false).put("error", e.message ?: "Keystore error"),
                                    )
                                }
                            }
                        },
                        onError = { msg ->
                            resolveBioCallback(callbackId, JSONObject().put("ok", false).put("error", msg))
                        },
                    )
                }
            }
        }

        @JavascriptInterface
        fun disableBiometric(callbackId: String, profileId: String) {
            bioExecutor.execute {
                BiometricVault.deleteSecret(this@MainActivity, profileId)
                daemonBootstrap?.let { boot ->
                    postLocalDaemon(
                        boot,
                        "/v1/biometric/set-flag",
                        JSONObject().put("profile_id", profileId).put("enabled", false).toString(),
                    )
                }
                resolveBioCallback(callbackId, JSONObject().put("ok", true))
            }
        }

        @JavascriptInterface
        fun unlockBiometric(callbackId: String, profileId: String) {
            val boot = daemonBootstrap
            if (boot == null) {
                resolveBioCallback(callbackId, JSONObject().put("ok", false).put("error", "Daemon not ready"))
                return
            }
            if (!BiometricVault.hasStoredSecret(this@MainActivity, profileId)) {
                resolveBioCallback(
                    callbackId,
                    JSONObject().put("ok", false).put("error", "Биометрия не настроена для этого профиля"),
                )
                return
            }
            runOnUiThread {
                showBiometricPrompt(
                    title = "Вход в Rune",
                    subtitle = "Подтвердите биометрию для разблокировки профиля",
                    onSuccess = {
                        bioExecutor.execute {
                            val secret = try {
                                BiometricVault.decryptSecret(this@MainActivity, profileId)
                            } catch (_: Throwable) {
                                null
                            }
                            if (secret.isNullOrEmpty()) {
                                BiometricVault.deleteSecret(this@MainActivity, profileId)
                                postLocalDaemon(
                                    boot,
                                    "/v1/biometric/set-flag",
                                    JSONObject().put("profile_id", profileId).put("enabled", false).toString(),
                                )
                                resolveBioCallback(
                                    callbackId,
                                    JSONObject().put("ok", false).put("error", "Ключ биометрии сброшен — войдите по паролю"),
                                )
                                return@execute
                            }
                            val cmdBody = JSONObject()
                                .put("type", "unlock_profile")
                                .put("profile_id", profileId)
                                .put("password", secret)
                                .toString()
                            val events = postLocalDaemonArray(boot, "/v1/command", cmdBody)
                            if (events == null) {
                                resolveBioCallback(callbackId, JSONObject().put("ok", false).put("error", "Нет ответа от локального демона"))
                                return@execute
                            }
                            var unlockedPid: String? = null
                            var unlockedRuneId: String? = null
                            var errorMsg: String? = null
                            for (i in 0 until events.length()) {
                                val ev = events.optJSONObject(i) ?: continue
                                when (ev.optString("type")) {
                                    "profile_unlocked" -> {
                                        unlockedPid = ev.optString("profile_id")
                                        unlockedRuneId = ev.optString("rune_id")
                                    }
                                    "error" -> errorMsg = ev.optString("message")
                                }
                            }
                            if (unlockedPid != null) {
                                resolveBioCallback(
                                    callbackId,
                                    JSONObject()
                                        .put("ok", true)
                                        .put("profile_id", unlockedPid)
                                        .put("rune_id", unlockedRuneId ?: ""),
                                )
                            } else {
                                BiometricVault.deleteSecret(this@MainActivity, profileId)
                                postLocalDaemon(
                                    boot,
                                    "/v1/biometric/set-flag",
                                    JSONObject().put("profile_id", profileId).put("enabled", false).toString(),
                                )
                                resolveBioCallback(
                                    callbackId,
                                    JSONObject()
                                        .put("ok", false)
                                        .put("error", errorMsg ?: "Пароль изменился — войдите по паролю и включите биометрию заново"),
                                )
                            }
                        }
                    },
                    onError = { msg ->
                        resolveBioCallback(callbackId, JSONObject().put("ok", false).put("error", msg))
                    },
                )
            }
        }
    }

    private fun showBiometricPrompt(
        title: String,
        subtitle: String,
        onSuccess: () -> Unit,
        onError: (String) -> Unit,
    ) {
        val executor = ContextCompat.getMainExecutor(this)
        val prompt = BiometricPrompt(
            this,
            executor,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    onSuccess()
                }

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    onError(errString.toString().ifBlank { "Отменено пользователем" })
                }
            },
        )
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setSubtitle(subtitle)
            .setNegativeButtonText("Отмена")
            .setAllowedAuthenticators(BiometricVault.AUTHENTICATORS)
            .build()
        prompt.authenticate(info)
    }

    private fun resolveBioCallback(callbackId: String, payload: JSONObject) {
        val quotedId = JSONObject.quote(callbackId)
        val quotedJson = JSONObject.quote(payload.toString())
        runOnUiThread {
            webView?.evaluateJavascript(
                "window.__runeAndroidBioCallback && window.__runeAndroidBioCallback($quotedId, $quotedJson);",
                null,
            )
        }
    }

    private fun resolvePluginCallback(callbackId: String, payload: JSONObject) {
        val quotedId = JSONObject.quote(callbackId)
        val quotedJson = JSONObject.quote(payload.toString())
        runOnUiThread {
            webView?.evaluateJavascript(
                "window.__runeAndroidPluginCallback && window.__runeAndroidPluginCallback($quotedId, $quotedJson);",
                null,
            )
        }
    }

    private fun postLocalDaemon(boot: DaemonBootstrap, path: String, jsonBody: String): JSONObject? {
        return try {
            val conn = (URL("${boot.baseUrl}$path").openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 5000
                readTimeout = 10000
                doOutput = true
                setRequestProperty("Authorization", "Bearer ${boot.token}")
                setRequestProperty("Content-Type", "application/json")
                setRequestProperty("Origin", boot.uiUrl)
            }
            conn.outputStream.use { it.write(jsonBody.toByteArray(Charsets.UTF_8)) }
            val stream = if (conn.responseCode in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.bufferedReader()?.use { it.readText() } ?: return null
            JSONObject(text)
        } catch (_: Throwable) {
            null
        }
    }

    private fun postLocalDaemonArray(boot: DaemonBootstrap, path: String, jsonBody: String): JSONArray? {
        return try {
            val conn = (URL("${boot.baseUrl}$path").openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 5000
                readTimeout = 15000
                doOutput = true
                setRequestProperty("Authorization", "Bearer ${boot.token}")
                setRequestProperty("Content-Type", "application/json")
                setRequestProperty("Origin", boot.uiUrl)
            }
            conn.outputStream.use { it.write(jsonBody.toByteArray(Charsets.UTF_8)) }
            val stream = if (conn.responseCode in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.bufferedReader()?.use { it.readText() } ?: return null
            JSONArray(text)
        } catch (_: Throwable) {
            null
        }
    }
}
