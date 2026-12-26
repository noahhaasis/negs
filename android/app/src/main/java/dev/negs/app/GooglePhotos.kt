package dev.negs.app

import android.content.Intent
import android.net.Uri
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import kotlin.coroutines.coroutineContext

/**
 * Official Google Photos Picker API v1 client (`photospicker.googleapis.com`).
 *
 * Google removed the legacy `photoslibrary.readonly` scope on March 31, 2025,
 * so silent background browsing of a user's whole library is no longer
 * permitted for third-party apps. Two sanctioned paths are supported:
 *
 * 1. **Built-in Android Photo Picker** (`PickMultipleVisualMedia` /
 *    `PickVisualMedia`) — when Google Photos is selected as the cloud media
 *    provider in Android Settings, users can pick single or multiple photos
 *    directly from Google Photos with zero OAuth setup.
 * 2. **Google Photos Picker API v1** (`photospicker.mediaitems.readonly`) —
 *    using a user-supplied OAuth access token from their own Google Cloud
 *    project, creates a picking session, opens `pickerUri`, polls
 *    `mediaItemsSet`, lists picked items, and downloads originals (`=d`)
 *    atomically into the local Negs library folder.
 */
object GooglePhotos {
    const val BASE_URL = "https://photospicker.googleapis.com/v1"
    const val SCOPE = "https://www.googleapis.com/auth/photospicker.mediaitems.readonly"
    const val MAX_DOWNLOAD_BYTES = 512L * 1024L * 1024L
    const val MAX_PAGES = 50
    const val MAX_ITEMS = 5_000
    private const val CONNECT_TIMEOUT_MS = 15_000
    private const val READ_TIMEOUT_MS = 60_000
    private const val MAX_FILENAME_CHARS = 180
    private val RESERVED_WINDOWS_STEMS = setOf(
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    )

    data class PickerSession(
        val id: String,
        val pickerUri: String,
        val mediaItemsSet: Boolean = false,
        val pollIntervalMs: Long = 3_000L,
    )

    data class PickedMediaItem(
        val id: String,
        val filename: String,
        val mimeType: String,
        val baseUrl: String,
    )

    data class DownloadSummary(
        val downloaded: List<File>,
        val failed: List<Pair<String, String>>,
    )

    internal fun uniqueFilename(desired: String, existing: Set<String>): String {
        if (desired !in existing) return desired
        val dot = desired.lastIndexOf('.')
        val stem = if (dot > 0) desired.substring(0, dot) else desired
        val ext = if (dot > 0) desired.substring(dot) else ""
        var n = 2
        while (true) {
            val candidate = "$stem-$n$ext"
            if (candidate !in existing) return candidate
            n++
        }
    }

    fun safeFilename(raw: String, fallbackId: String): String {
        val cleaned = buildString(raw.length) {
            for (c in raw) {
                when {
                    c in charArrayOf('/', '\\', ':', '*', '?', '"', '<', '>', '|') -> append('_')
                    c in '\u202A'..'\u202E' || c in '\u2066'..'\u2069' -> append('_')
                    c.code < 0x20 || c.code == 0x7F -> append('_')
                    else -> append(c)
                }
            }
        }
        val trimmed = cleaned.trim().trimStart('.').trimEnd { it == '.' || it.isWhitespace() }
        val base = if (trimmed.isEmpty() || trimmed == "..") "gphotos_$fallbackId.jpg" else trimmed
        val dot = base.lastIndexOf('.')
        val stem = if (dot > 0 && dot < base.length - 1) base.substring(0, dot) else base
        val ext = if (dot > 0 && dot < base.length - 1) base.substring(dot) else ""
        val safeStem = if (stem.uppercase() in RESERVED_WINDOWS_STEMS) "_$stem" else stem
        val maxStem = (MAX_FILENAME_CHARS - ext.length).coerceAtLeast(16)
        return safeStem.take(maxStem) + ext
    }

    fun parseSession(obj: JsonObject): PickerSession? {
        val id = obj["id"].text()?.takeIf { it.isNotEmpty() } ?: return null
        val pickerUri = obj["pickerUri"].text()?.takeIf { it.isNotEmpty() } ?: return null
        val ready = obj["mediaItemsSet"].bool() ?: false
        val pollConfig = obj["pollingConfig"] as? JsonObject
        val rawInterval = pollConfig?.get("pollInterval")?.text()
        val pollMs = parseDurationMs(rawInterval) ?: 3_000L
        return PickerSession(id, pickerUri, ready, pollMs.coerceIn(1_000L, 15_000L))
    }

    fun parseMediaItems(obj: JsonObject): Pair<List<PickedMediaItem>, String?> {
        val arr = obj["mediaItems"] as? JsonArray ?: return emptyList<PickedMediaItem>() to null
        val items = arr.mapNotNull { el ->
            val item = el as? JsonObject ?: return@mapNotNull null
            val id = item["id"].text()?.takeIf { it.isNotEmpty() } ?: return@mapNotNull null
            val mf = item["mediaFile"] as? JsonObject ?: return@mapNotNull null
            val baseUrl = mf["baseUrl"].text()?.takeIf { it.isNotEmpty() } ?: return@mapNotNull null
            val mime = mf["mimeType"].text() ?: "image/jpeg"
            val name = mf["filename"].text()?.takeIf { it.isNotEmpty() } ?: "gphotos_$id.jpg"
            // Only keep image/RAW items Negs can develop; skip videos.
            if (mime.startsWith("video/", ignoreCase = true)) return@mapNotNull null
            PickedMediaItem(id, name, mime, baseUrl)
        }
        val nextPageToken = obj["nextPageToken"].text()?.takeIf { it.isNotEmpty() }
        return items to nextPageToken
    }

    /** Parse RFC-style protobuf duration strings like `"5s"` or `"2.5s"`. */
    fun parseDurationMs(text: String?): Long? {
        val trimmed = text?.trim()?.removeSuffix("s") ?: return null
        val seconds = trimmed.toDoubleOrNull() ?: return null
        return if (seconds > 0.0 && seconds.isFinite()) (seconds * 1000.0).toLong() else null
    }

    /** Redact bearer tokens if an upstream error message echoes headers/query fragments. */
    private fun sanitizeError(message: String, accessToken: String): String {
        val base = if (accessToken.isNotEmpty()) message.replace(accessToken, "[redacted]") else message
        return base.take(240)
    }

    /** Create an interactive Photos Picker session. */
    suspend fun createSession(accessToken: String): PickerSession = withContext(Dispatchers.IO) {
        val conn = openConn("$BASE_URL/sessions", "POST", accessToken)
        try {
            conn.doOutput = true
            conn.setRequestProperty("Content-Type", "application/json")
            conn.outputStream.use { it.write("{}".toByteArray(Charsets.UTF_8)) }
            val body = readJson(conn, accessToken)
            parseSession(body) ?: error("Invalid Google Photos Picker session response")
        } finally {
            conn.disconnect()
        }
    }

    /** Intent to launch the Google-hosted picker UI in the default browser / Custom Tab. */
    fun pickerIntent(session: PickerSession): Intent {
        val target = if (session.pickerUri.endsWith("/autoclose")) session.pickerUri else "${session.pickerUri.trimEnd('/')}/autoclose"
        return Intent(Intent.ACTION_VIEW, Uri.parse(target))
    }

    /** Poll until the user confirms their selection (`mediaItemsSet == true`) or [maxWaitMs] elapses. */
    suspend fun waitForSelection(
        accessToken: String,
        session: PickerSession,
        maxWaitMs: Long = 300_000L,
    ): Boolean {
        val deadline = System.currentTimeMillis() + maxWaitMs.coerceAtLeast(1_000L)
        var interval = session.pollIntervalMs
        while (System.currentTimeMillis() < deadline) {
            coroutineContext.ensureActive()
            val current = withContext(Dispatchers.IO) {
                val conn = openConn("$BASE_URL/sessions/${encode(session.id)}", "GET", accessToken)
                try {
                    parseSession(readJson(conn, accessToken))
                } finally {
                    conn.disconnect()
                }
            } ?: return false
            if (current.mediaItemsSet) return true
            interval = current.pollIntervalMs
            delay(interval)
        }
        return false
    }

    /** Fetch all selected photo items across pages (capped at [MAX_PAGES] / [MAX_ITEMS]). */
    suspend fun listMediaItems(accessToken: String, sessionId: String): List<PickedMediaItem> =
        withContext(Dispatchers.IO) {
            val all = ArrayList<PickedMediaItem>()
            var pageToken: String? = null
            var pages = 0
            do {
                coroutineContext.ensureActive()
                if (pages >= MAX_PAGES || all.size >= MAX_ITEMS) break
                val query = buildString {
                    append("sessionId=").append(encode(sessionId)).append("&pageSize=100")
                    if (pageToken != null) append("&pageToken=").append(encode(pageToken))
                }
                val conn = openConn("$BASE_URL/mediaItems?$query", "GET", accessToken)
                val (items, next) = try {
                    parseMediaItems(readJson(conn, accessToken))
                } finally {
                    conn.disconnect()
                }
                val room = (MAX_ITEMS - all.size).coerceAtLeast(0)
                all.addAll(items.take(room))
                pageToken = next
                pages++
            } while (pageToken != null)
            all
        }

    /** Download original-resolution items (`=d`) into [destDir] using `.part` + atomic rename. */
    suspend fun downloadOriginals(
        accessToken: String,
        items: List<PickedMediaItem>,
        destDir: File,
        onProgress: ((done: Int, total: Int, name: String) -> Unit)? = null,
    ): DownloadSummary = withContext(Dispatchers.IO) {
        destDir.mkdirs()
        val downloaded = mutableListOf<File>()
        val failed = mutableListOf<Pair<String, String>>()
        val existing = destDir.list()?.toMutableSet() ?: mutableSetOf()
        items.forEachIndexed { idx, item ->
            coroutineContext.ensureActive()
            val safeName = safeFilename(item.filename, item.id)
            val unique = uniqueFilename(safeName, existing)
            onProgress?.invoke(idx + 1, items.size, unique)
            val target = File(destDir, unique)
            val part = File(destDir, ".$unique.part")
            val conn = openConn("${item.baseUrl}=d", "GET", accessToken)
            try {
                // `=d` requests the original un-recompressed bytes per Google Photos Picker API docs.
                val code = conn.responseCode
                if (code !in 200..299) {
                    val err = conn.errorStream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() } ?: "HTTP $code"
                    error(sanitizeError(if (code == 401) "Access token expired or unauthorized (HTTP 401)" else err, accessToken))
                }
                var totalBytes = 0L
                conn.inputStream.use { input ->
                    part.outputStream().use { out ->
                        val buf = ByteArray(1 shl 16)
                        while (true) {
                            coroutineContext.ensureActive()
                            val n = input.read(buf)
                            if (n < 0) break
                            totalBytes += n
                            if (totalBytes > MAX_DOWNLOAD_BYTES) error("File exceeds 512 MB limit")
                            out.write(buf, 0, n)
                        }
                    }
                }
                if (!part.renameTo(target)) {
                    part.copyTo(target, overwrite = true)
                    part.delete()
                }
                existing.add(unique)
                downloaded.add(target)
            } catch (e: CancellationException) {
                part.delete()
                throw e
            } catch (e: Exception) {
                part.delete()
                failed.add(unique to sanitizeError(e.message ?: "Download failed", accessToken))
            } finally {
                conn.disconnect()
            }
        }
        DownloadSummary(downloaded, failed)
    }

    /** Best-effort session cleanup after downloads finish or cancel. */
    suspend fun deleteSession(accessToken: String, sessionId: String) {
        withContext(Dispatchers.IO) {
            var conn: HttpURLConnection? = null
            try {
                conn = openConn("$BASE_URL/sessions/${encode(sessionId)}", "DELETE", accessToken)
                conn.responseCode
            } catch (_: Exception) {
                // Best-effort cleanup; ignore transient network errors.
            } finally {
                conn?.disconnect()
            }
        }
    }

    private fun openConn(url: String, method: String, accessToken: String): HttpURLConnection {
        val conn = (URL(url).openConnection() as HttpURLConnection)
        conn.requestMethod = method
        conn.connectTimeout = CONNECT_TIMEOUT_MS
        conn.readTimeout = READ_TIMEOUT_MS
        conn.setRequestProperty("Authorization", "Bearer $accessToken")
        return conn
    }

    private fun readJson(conn: HttpURLConnection, accessToken: String): JsonObject {
        val code = conn.responseCode
        val stream = if (code in 200..299) conn.inputStream else conn.errorStream
        val text = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }.orEmpty()
        if (code == 401) error("Access token expired or unauthorized (HTTP 401). Paste a fresh token and try again.")
        if (code !in 200..299) error("Google Photos API HTTP $code: ${sanitizeError(text, accessToken)}")
        return Json.parseToJsonElement(text).jsonObject
    }

    private fun encode(s: String): String = URLEncoder.encode(s, "UTF-8")
}
