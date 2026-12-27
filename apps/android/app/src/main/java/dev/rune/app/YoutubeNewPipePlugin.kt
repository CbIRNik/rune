package dev.rune.app

import android.content.Context
import android.net.Uri
import org.json.JSONArray
import org.json.JSONObject
import org.schabi.newpipe.extractor.NewPipe
import org.schabi.newpipe.extractor.ServiceList
import org.schabi.newpipe.extractor.downloader.Downloader
import org.schabi.newpipe.extractor.downloader.Request
import org.schabi.newpipe.extractor.downloader.Response
import org.schabi.newpipe.extractor.exceptions.ReCaptchaException
import org.schabi.newpipe.extractor.exceptions.SignInConfirmNotBotException
import org.schabi.newpipe.extractor.stream.AudioStream
import org.schabi.newpipe.extractor.stream.DeliveryMethod
import org.schabi.newpipe.extractor.stream.StreamInfo
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

data class ResolvedNewPipeAudio(
    val sourceUrl: String,
    val streamUrl: String,
    val title: String,
    val author: String,
    val durationSec: Long,
    val thumbnailUrl: String?,
    val mimeType: String,
    val headers: Map<String, String>,
)

/**
 * Native Android Rune plugin (`youtube-newpipe`) powered by NewPipeExtractor v0.27.2.
 *
 * Uses NewPipeExtractor's VisionOS InnerTube client and official Firefox fallback User-Agent,
 * avoiding WEB-client PoToken/bot walls while keeping zero dependencies on listeners.
 */
object YoutubeNewPipePlugin {
    const val PLUGIN_ID = "youtube-newpipe"
    private const val ENGINE_VERSION = "0.27.2"
    private const val PREFS_NAME = "rune_plugins"
    private const val KEY_INSTALLED = "youtube_newpipe_installed"
    private const val KEY_INSTALLED_AT = "youtube_newpipe_installed_at"
    private const val KEY_UPDATED_AT = "youtube_newpipe_updated_at"
    private const val DEFAULT_USER_AGENT =
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:153.0) Gecko/20100101 Firefox/153.0"

    private val allowedYoutubeHosts = setOf(
        "youtube.com",
        "www.youtube.com",
        "m.youtube.com",
        "music.youtube.com",
        "youtu.be",
        "www.youtu.be",
    )

    @Volatile
    private var initialized = false

    @Volatile
    private var lastPlayerUserAgent: String = DEFAULT_USER_AGENT

    @Synchronized
    private fun ensureExtractorInit() {
        if (!initialized) {
            NewPipe.init(HttpUrlConnectionDownloader)
            initialized = true
        }
    }

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun isInstalled(context: Context): Boolean =
        prefs(context).getBoolean(KEY_INSTALLED, false)

    fun statusJson(context: Context): JSONObject {
        val p = prefs(context)
        val installed = p.getBoolean(KEY_INSTALLED, false)
        val installedAt = p.getLong(KEY_INSTALLED_AT, 0L)
        val updatedAt = p.getLong(KEY_UPDATED_AT, 0L)
        return JSONObject()
            .put("id", PLUGIN_ID)
            .put("name", "YouTube Audio")
            .put("engine", "NewPipeExtractor")
            .put("platform", "android")
            .put("capabilities", JSONArray().put("audio_resolver:youtube"))
            .put("installed", installed)
            .put("version", if (installed) ENGINE_VERSION else JSONObject.NULL)
            .put("sha256", JSONObject.NULL)
            .put("installed_at", if (installed && installedAt > 0L) installedAt else JSONObject.NULL)
            .put("last_updated_at", if (installed && updatedAt > 0L) updatedAt else JSONObject.NULL)
            .put("auto_update", true)
            .put("supported_on_platform", true)
            .put(
                "description",
                "Стриминг аудио с YouTube в звонках (Android · нативный плагин NewPipeExtractor, обновляется вместе с приложением; на Desktop используется yt-dlp)",
            )
            .put("error", JSONObject.NULL)
    }

    fun listPluginsJson(context: Context): JSONArray =
        JSONArray().put(statusJson(context))

    fun installOrUpdate(context: Context): JSONObject {
        ensureExtractorInit()
        val now = System.currentTimeMillis() / 1000L
        val p = prefs(context)
        val prevInstalledAt = p.getLong(KEY_INSTALLED_AT, 0L)
        p.edit()
            .putBoolean(KEY_INSTALLED, true)
            .putLong(KEY_INSTALLED_AT, if (prevInstalledAt > 0L) prevInstalledAt else now)
            .putLong(KEY_UPDATED_AT, now)
            .apply()
        return statusJson(context)
    }

    fun remove(context: Context): JSONObject {
        prefs(context).edit()
            .putBoolean(KEY_INSTALLED, false)
            .remove(KEY_INSTALLED_AT)
            .remove(KEY_UPDATED_AT)
            .apply()
        return statusJson(context)
    }

    fun validateYoutubeUrl(raw: String): String {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.length > 2048 || trimmed.startsWith("-")) {
            throw IllegalArgumentException("Укажите корректную ссылку на видео или трек YouTube")
        }
        val uri = Uri.parse(trimmed)
        val scheme = uri.scheme?.lowercase() ?: ""
        if (scheme != "http" && scheme != "https") {
            throw IllegalArgumentException("Поддерживаются только http:// и https:// ссылки YouTube")
        }
        val host = uri.host?.lowercase() ?: ""
        if (host !in allowedYoutubeHosts) {
            throw IllegalArgumentException(
                "В текущей версии поддерживаются только ссылки YouTube (youtube.com, music.youtube.com, youtu.be) и локальные аудиофайлы",
            )
        }
        return trimmed
    }

    fun resolveYoutubeAudio(context: Context, rawUrl: String): ResolvedNewPipeAudio {
        val safeUrl = validateYoutubeUrl(rawUrl)
        if (!isInstalled(context)) {
            throw IllegalStateException(
                "PLUGIN_NOT_INSTALLED: Плагин YouTube (NewPipeExtractor) не активирован. Включите его в 1 клик.",
            )
        }
        ensureExtractorInit()
        lastPlayerUserAgent = DEFAULT_USER_AGENT

        val info = try {
            StreamInfo.getInfo(ServiceList.YouTube, safeUrl)
        } catch (_: SignInConfirmNotBotException) {
            throw IllegalStateException(
                "YouTube временно ограничил анонимный доступ с этого IP/VPN. Переключите VPN-сервер или сеть и попробуйте снова.",
            )
        } catch (e: Throwable) {
            val msg = e.message ?: ""
            if (msg.contains("bot", ignoreCase = true) || msg.contains("LOGIN_REQUIRED", ignoreCase = true)) {
                throw IllegalStateException(
                    "YouTube временно ограничил анонимный доступ с этого IP/VPN. Переключите VPN-сервер или сеть и попробуйте снова.",
                )
            }
            throw e
        }

        val bestAudio = pickBestAudioStream(info.audioStreams)
        val streamUrl: String
        val mime: String
        if (bestAudio != null) {
            streamUrl = bestAudio.content
            mime = bestAudio.format?.getMimeType()?.takeIf { it.isNotBlank() } ?: "audio/mp4"
        } else {
            val muxed = info.videoStreams.firstOrNull {
                it.deliveryMethod == DeliveryMethod.PROGRESSIVE_HTTP &&
                    (it.content.startsWith("http://") || it.content.startsWith("https://"))
            } ?: throw IllegalStateException("Не удалось найти доступный аудиопоток для этого видео YouTube")
            streamUrl = muxed.content
            mime = muxed.format?.getMimeType()?.takeIf { it.isNotBlank() } ?: "video/mp4"
        }

        val thumb = info.thumbnails.lastOrNull()?.url?.takeIf { it.startsWith("http") }
        val durationSec = if (info.duration > 0L) info.duration else 0L

        return ResolvedNewPipeAudio(
            sourceUrl = safeUrl,
            streamUrl = streamUrl,
            title = info.name?.takeIf { it.isNotBlank() } ?: "YouTube Audio",
            author = info.uploaderName?.takeIf { it.isNotBlank() } ?: "YouTube",
            durationSec = durationSec,
            thumbnailUrl = thumb,
            mimeType = mime,
            headers = mapOf("User-Agent" to lastPlayerUserAgent),
        )
    }

    private fun pickBestAudioStream(streams: List<AudioStream>): AudioStream? {
        val candidates = streams.filter { stream ->
            val url = stream.content
            url.startsWith("http://") || url.startsWith("https://")
        }
        if (candidates.isEmpty()) return null
        val progressive = candidates.filter { it.deliveryMethod == DeliveryMethod.PROGRESSIVE_HTTP }
        val pool = if (progressive.isNotEmpty()) progressive else candidates
        return pool.maxByOrNull { stream ->
            val suffix = stream.format?.getSuffix()?.lowercase() ?: ""
            val formatBonus = when (suffix) {
                "m4a", "mp4" -> 500
                "webm", "opus" -> 420
                else -> 0
            }
            formatBonus + stream.averageBitrate.coerceAtLeast(0)
        }
    }

    private object HttpUrlConnectionDownloader : Downloader() {
        override fun execute(request: Request): Response {
            val method = request.httpMethod()
            val url = request.url()
            val body = request.dataToSend()
            val reqHeaders = request.headers()

            val hasCustomUa = reqHeaders.keys.any { it.equals("User-Agent", ignoreCase = true) }
            if (url.contains("/youtubei/v1/player")) {
                reqHeaders.entries.firstOrNull { it.key.equals("User-Agent", ignoreCase = true) }
                    ?.value?.firstOrNull()?.takeIf { it.isNotBlank() }
                    ?.let { lastPlayerUserAgent = it }
            }

            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = method
                connectTimeout = 15_000
                readTimeout = 20_000
                instanceFollowRedirects = true
                if (!hasCustomUa) {
                    setRequestProperty("User-Agent", DEFAULT_USER_AGENT)
                }
                for ((key, values) in reqHeaders) {
                    for (v in values) {
                        addRequestProperty(key, v)
                    }
                }
                if (body != null) {
                    doOutput = true
                    setRequestProperty("Content-Length", body.size.toString())
                }
            }

            try {
                if (body != null) {
                    conn.outputStream.use { it.write(body) }
                }
                val code = conn.responseCode
                val message = conn.responseMessage ?: ""
                if (code == 429) {
                    throw ReCaptchaException("reCaptcha Challenge requested", url)
                }
                val stream = if (code in 200..399) conn.inputStream else conn.errorStream
                val responseBody = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() } ?: ""

                val cleanHeaders = LinkedHashMap<String, List<String>>()
                for ((k, v) in conn.headerFields) {
                    if (k != null && v != null) {
                        cleanHeaders[k] = v
                    }
                }
                val latestUrl = conn.url?.toString() ?: url
                return Response(code, message, cleanHeaders, responseBody, latestUrl)
            } catch (e: ReCaptchaException) {
                throw e
            } catch (e: IOException) {
                throw e
            } finally {
                conn.disconnect()
            }
        }
    }
}
