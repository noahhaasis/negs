package dev.negs.app

import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.roundToLong

enum class FlashMode { Off, Auto, On }

enum class GridMode { Off, Thirds, Golden }

data class ExposureSettings(
    val manual: Boolean = false,
    val evSteps: Int = 0,
    val iso: Int = 100,
    val shutterNs: Long = 10_000_000L,
    val manualFocus: Boolean = false,
    val focusDistance: Float = 0f,
)

data class LiveTelemetry(
    val iso: Int? = null,
    val shutterNs: Long? = null,
    val aperture: Float? = null,
    val focalLengthMm: Float? = null,
    val focusDistance: Float? = null,
)

/** Packed RGB8 3D lookup table parsed from a `.cube` file (R fastest, G middle, B slowest). */
data class Lut3D(
    val size: Int,
    val rgbBytes: ByteArray,
) {
    override fun equals(other: Any?): Boolean =
        this === other || (other is Lut3D && size == other.size && rgbBytes.contentEquals(other.rgbBytes))

    override fun hashCode(): Int = 31 * size + rgbBytes.contentHashCode()
}

/** Pure-Kotlin exposure, focus, EXIF orientation, metering, and filename helpers. */
object ExposureMath {
    /**
     * Safety ceiling for the shutter slider so bogus driver values (e.g. Long.MAX_VALUE)
     * never ruin the logarithmic range, while exposing real flagship limits (15s–32s+).
     */
    private const val MAX_SLIDER_SHUTTER_NS = 60_000_000_000L

    // Same constants as android.media.ExifInterface (kept pure-Kotlin for JVM unit tests).
    const val EXIF_ORIENTATION_NORMAL = 1
    const val EXIF_ORIENTATION_ROTATE_90 = 6
    const val EXIF_ORIENTATION_ROTATE_180 = 3
    const val EXIF_ORIENTATION_ROTATE_270 = 8

    fun effectiveMaxShutterNs(maxNs: Long, minNs: Long): Long =
        max(minNs, min(maxNs, MAX_SLIDER_SHUTTER_NS))

    fun shutterToSlider(ns: Long, minNs: Long, maxNs: Long): Float {
        val lo = max(minNs, 1L).toDouble()
        val hi = max(effectiveMaxShutterNs(maxNs, minNs), lo.toLong()).toDouble()
        if (hi <= lo) return 0f
        val clamped = ns.toDouble().coerceIn(lo, hi)
        return ((ln(clamped) - ln(lo)) / (ln(hi) - ln(lo))).toFloat().coerceIn(0f, 1f)
    }

    fun sliderToShutter(t: Float, minNs: Long, maxNs: Long): Long {
        val lo = max(minNs, 1L).toDouble()
        val hi = max(effectiveMaxShutterNs(maxNs, minNs), lo.toLong()).toDouble()
        if (hi <= lo) return lo.roundToLong()
        val u = t.coerceIn(0f, 1f).toDouble()
        return exp(ln(lo) + u * (ln(hi) - ln(lo))).roundToLong().coerceIn(lo.toLong(), hi.toLong())
    }

    fun isoToSlider(iso: Int, minIso: Int, maxIso: Int): Float {
        val lo = max(minIso, 1).toDouble()
        val hi = max(maxIso, lo.toInt()).toDouble()
        if (hi <= lo) return 0f
        val clamped = iso.toDouble().coerceIn(lo, hi)
        return ((ln(clamped) - ln(lo)) / (ln(hi) - ln(lo))).toFloat().coerceIn(0f, 1f)
    }

    fun sliderToIso(t: Float, minIso: Int, maxIso: Int): Int {
        val lo = max(minIso, 1).toDouble()
        val hi = max(maxIso, lo.toInt()).toDouble()
        if (hi <= lo) return lo.roundToInt()
        val u = t.coerceIn(0f, 1f).toDouble()
        return exp(ln(lo) + u * (ln(hi) - ln(lo))).roundToInt().coerceIn(lo.toInt(), hi.toInt())
    }

    fun formatShutter(ns: Long): String {
        if (ns <= 0L) return "—"
        val seconds = ns / 1_000_000_000.0
        return when {
            seconds >= 0.95 -> {
                val tenths = (seconds * 10.0).roundToInt()
                if (tenths % 10 == 0) "${tenths / 10}s" else "${tenths / 10}.${tenths % 10}s"
            }
            seconds >= 0.35 -> {
                val tenths = (seconds * 10.0).roundToInt()
                "0.${tenths}s"
            }
            else -> {
                val denom = (1_000_000_000.0 / ns).roundToInt().coerceAtLeast(1)
                "1/${denom}s"
            }
        }
    }

    fun formatEv(ev: Float): String {
        val rounded = (ev * 10f).roundToInt() / 10f
        val sign = if (rounded > 0f) "+" else ""
        return String.format(Locale.US, "%s%.1f EV", sign, rounded)
    }

    fun formatFocusDistance(diopters: Float): String {
        if (!diopters.isFinite() || diopters <= 0.05f) return "∞"
        val meters = 1f / diopters
        return if (meters >= 1.0f) {
            String.format(Locale.US, "%.1fm", meters)
        } else {
            "${(meters * 100f).roundToInt().coerceAtLeast(1)}cm"
        }
    }

    /** Standard Camera2 JPEG rotation in degrees (0, 90, 180, 270). */
    fun computeJpegOrientation(sensorOrientation: Int, deviceDegrees: Int, frontFacing: Boolean): Int {
        val d = ((deviceDegrees + 45) / 90 * 90) % 360
        return if (frontFacing) {
            (sensorOrientation - d + 360) % 360
        } else {
            (sensorOrientation + d) % 360
        }
    }

    /** EXIF orientation tag matching [computeJpegOrientation] for `DngCreator.setOrientation`. */
    fun computeDngExifOrientation(sensorOrientation: Int, deviceDegrees: Int, frontFacing: Boolean): Int =
        when (computeJpegOrientation(sensorOrientation, deviceDegrees, frontFacing)) {
            90 -> EXIF_ORIENTATION_ROTATE_90
            180 -> EXIF_ORIENTATION_ROTATE_180
            270 -> EXIF_ORIENTATION_ROTATE_270
            else -> EXIF_ORIENTATION_NORMAL
        }

    /**
     * Maps a normalized tap point `(normX, normY)` in the current viewfinder (portrait or
     * landscape) into a clamped sensor active-array rectangle `[left, top, right, bottom]`.
     */
    fun mapTapToMeteringRect(
        normX: Float,
        normY: Float,
        activeWidth: Int,
        activeHeight: Int,
        sensorOrientation: Int,
        frontFacing: Boolean,
        boxFraction: Float = 0.14f,
        displayRotationDeg: Int = 0,
    ): IntArray {
        val w = max(activeWidth, 1)
        val h = max(activeHeight, 1)
        val vx = normX.coerceIn(0f, 1f)
        val vy = normY.coerceIn(0f, 1f)
        val adjX = if (frontFacing) 1f - vx else vx
        val effectiveOrientation = ((sensorOrientation - displayRotationDeg) % 360 + 360) % 360
        val (sx, sy) = when (effectiveOrientation) {
            90 -> vy to (1f - adjX)
            180 -> (1f - adjX) to (1f - vy)
            270 -> (1f - vy) to adjX
            else -> adjX to vy
        }
        val halfW = max((w * boxFraction * 0.5f).roundToInt(), 16)
        val halfH = max((h * boxFraction * 0.5f).roundToInt(), 16)
        val cx = (sx * w).roundToInt().coerceIn(0, w)
        val cy = (sy * h).roundToInt().coerceIn(0, h)
        val left = (cx - halfW).coerceIn(0, w - 1)
        val top = (cy - halfH).coerceIn(0, h - 1)
        val right = (cx + halfW).coerceIn(left + 1, w)
        val bottom = (cy + halfH).coerceIn(top + 1, h)
        return intArrayOf(left, top, right, bottom)
    }

    /**
     * Pure-Kotlin column-major 4×4 MVP matrix for the OpenGL ES 3.0 viewfinder:
     * computes `Scale(scaleX, scaleY, 1) * RotateZ(+displayRotationDeg)` so the
     * full sensor frame stays upright and aspect-correct in portrait and landscape.
     */
    fun computePreviewMvpMatrix(
        bufferWidth: Int,
        bufferHeight: Int,
        viewWidth: Int,
        viewHeight: Int,
        sensorOrientationDeg: Int,
        displayRotationDeg: Int,
    ): FloatArray {
        val bw = max(bufferWidth, 1).toFloat()
        val bh = max(bufferHeight, 1).toFloat()
        val vw = max(viewWidth, 1).toFloat()
        val vh = max(viewHeight, 1).toFloat()

        val relative = ((sensorOrientationDeg - displayRotationDeg) % 360 + 360) % 360
        val portraitFrame = relative == 90 || relative == 270
        val contentW = if (portraitFrame) bh else bw
        val contentH = if (portraitFrame) bw else bh
        val contentAspect = contentW / contentH
        val viewAspect = vw / vh

        val scaleX: Float
        val scaleY: Float
        if (contentAspect > viewAspect) {
            scaleX = 1f
            scaleY = viewAspect / contentAspect
        } else {
            scaleX = contentAspect / viewAspect
            scaleY = 1f
        }

        // RotateZ(+displayRotationDeg): keeps the landscape SurfaceTexture upright.
        val rot = ((displayRotationDeg % 360) + 360) % 360
        val (cosA, sinA) = when (rot) {
            0 -> 1f to 0f
            90 -> 0f to 1f
            180 -> -1f to 0f
            270 -> 0f to -1f
            else -> {
                val rad = Math.toRadians(rot.toDouble())
                kotlin.math.cos(rad).toFloat() to kotlin.math.sin(rad).toFloat()
            }
        }

        // Column-major Scale(scaleX, scaleY, 1) * RotateZ(angle)
        return floatArrayOf(
            scaleX * cosA, scaleY * sinA, 0f, 0f,
            -scaleX * sinA, scaleY * cosA, 0f, 0f,
            0f, 0f, 1f, 0f,
            0f, 0f, 0f, 1f,
        )
    }

    fun captureFileName(
        timestampMillis: Long,
        raw: Boolean,
        timeZone: TimeZone = TimeZone.getDefault(),
    ): String {
        val fmt = SimpleDateFormat("yyyyMMdd_HHmmss_SSS", Locale.US)
        fmt.timeZone = timeZone
        val ext = if (raw) "dng" else "jpg"
        return "NEGS_${fmt.format(Date(timestampMillis))}.$ext"
    }
}

/** Parses Adobe `.cube` 3D LUT files emitted by `spektrafilm-native`'s `export_lut`. */
object CubeLutParser {
    fun parse(cubeText: String): Lut3D {
        var size = -1
        var values: ByteArray? = null
        var count = 0
        var expected = 0

        for (rawLine in cubeText.lineSequence()) {
            val line = rawLine.trim()
            if (line.isEmpty() || line.startsWith('#')) continue
            val upper = line.uppercase(Locale.US)
            when {
                upper.startsWith("TITLE") ||
                    upper.startsWith("DOMAIN_MIN") ||
                    upper.startsWith("DOMAIN_MAX") ||
                    upper.startsWith("LUT_1D_SIZE") ||
                    upper.startsWith("LUT_1D_INPUT_RANGE") ||
                    upper.startsWith("LUT_3D_INPUT_RANGE") -> continue
                upper.startsWith("LUT_3D_SIZE") -> {
                    val parts = line.split(Regex("\\s+"))
                    val parsed = parts.getOrNull(1)?.toIntOrNull()
                        ?: throw IllegalArgumentException("Invalid LUT_3D_SIZE line: $line")
                    require(parsed in 2..129) { "Unsupported LUT_3D_SIZE: $parsed" }
                    size = parsed
                    expected = parsed * parsed * parsed
                    values = ByteArray(expected * 3)
                }
                else -> {
                    val buf = values ?: throw IllegalArgumentException("LUT data before LUT_3D_SIZE")
                    if (count >= expected) continue
                    val parts = line.split(Regex("\\s+"))
                    if (parts.size < 3) {
                        throw IllegalArgumentException("Invalid LUT row: $line")
                    }
                    val r = parts[0].toFloatOrNull() ?: throw IllegalArgumentException("Bad LUT float: ${parts[0]}")
                    val g = parts[1].toFloatOrNull() ?: throw IllegalArgumentException("Bad LUT float: ${parts[1]}")
                    val b = parts[2].toFloatOrNull() ?: throw IllegalArgumentException("Bad LUT float: ${parts[2]}")
                    require(r.isFinite() && g.isFinite() && b.isFinite()) { "Non-finite LUT value at entry $count" }
                    val offset = count * 3
                    buf[offset] = (r.coerceIn(0f, 1f) * 255f).roundToInt().toByte()
                    buf[offset + 1] = (g.coerceIn(0f, 1f) * 255f).roundToInt().toByte()
                    buf[offset + 2] = (b.coerceIn(0f, 1f) * 255f).roundToInt().toByte()
                    count++
                }
            }
        }
        val buf = values ?: throw IllegalArgumentException("Missing LUT_3D_SIZE header")
        require(count == expected) { "Truncated LUT: expected $expected entries, got $count" }
        return Lut3D(size = size, rgbBytes = buf)
    }
}
