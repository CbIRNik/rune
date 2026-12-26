package dev.rune.app

import org.json.JSONObject

data class DaemonBootstrap(
    val uiUrl: String,
    val baseUrl: String,
    val token: String,
    val appVersion: String,
) {
    fun toWebBootstrapJson(): String {
        return JSONObject()
            .put("baseUrl", baseUrl)
            .put("token", token)
            .put("appVersion", appVersion)
            .toString()
    }
}

object NativeDaemon {
    init {
        System.loadLibrary("rune_android")
    }

    @JvmStatic
    private external fun startDaemon(dataDir: String, webDir: String): String
    @JvmStatic
    private external fun stopDaemon()

    fun start(dataDir: String, webDir: String): Result<DaemonBootstrap> {
        return try {
            val raw = startDaemon(dataDir, webDir)
            val json = JSONObject(raw)
            if (json.has("error")) {
                Result.failure(IllegalStateException(json.optString("error", "Unknown daemon error")))
            } else {
                Result.success(
                    DaemonBootstrap(
                        uiUrl = json.getString("uiUrl"),
                        baseUrl = json.getString("baseUrl"),
                        token = json.getString("token"),
                        appVersion = json.optString("appVersion", "0.1.11"),
                    ),
                )
            }
        } catch (t: Throwable) {
            Result.failure(t)
        }
    }

    fun stop() {
        try {
            stopDaemon()
        } catch (_: Throwable) {
            // Best-effort cleanup on service stop.
        }
    }
}
