package dev.negs.app

import android.graphics.Bitmap
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * The tone curve returned by `spektrafilm-native`'s `tone_curve` command:
 * grey-axis response across `stops` EV (`[lo, hi]`) through film (stops per
 * channel), print paper (log10 exposure per channel, or null when scanning
 * directly), and display-encoded sRGB output (`[r, g, b]` triples).
 */
data class ToneCurveData(
    val stopsMin: Double,
    val stopsMax: Double,
    val film: FloatArray,
    val paper: FloatArray,
    val rgb: FloatArray,
) {
    companion object {
        fun parse(answer: JsonObject): ToneCurveData? {
            val stopsPair = answer["stops"] as? JsonArray
            val stopsMin = stopsPair?.getOrNull(0)?.number() ?: -8.0
            val stopsMax = stopsPair?.getOrNull(1)?.number() ?: 8.0
            fun meanOfTriple(el: kotlinx.serialization.json.JsonElement, luma: Boolean): Float {
                val scalar = el.number()
                if (scalar != null) return scalar.toFloat()
                val triple = el as? JsonArray ?: return 0f
                val r = triple.getOrNull(0)?.number() ?: 0.0
                val g = triple.getOrNull(1)?.number() ?: r
                val b = triple.getOrNull(2)?.number() ?: r
                return (if (luma) 0.2126 * r + 0.7152 * g + 0.0722 * b else (r + g + b) / 3.0).toFloat()
            }
            fun curve(key: String, luma: Boolean): FloatArray {
                val arr = answer[key] as? JsonArray ?: return FloatArray(0)
                return FloatArray(arr.size) { i -> meanOfTriple(arr[i], luma) }
            }
            val film = curve("film", luma = false)
            val paper = curve("paper", luma = false)
            val rgb = curve("rgb", luma = true)
            return if (rgb.isEmpty() && film.isEmpty()) null else ToneCurveData(stopsMin, stopsMax, film, paper, rgb)
        }
    }

    override fun equals(other: Any?): Boolean =
        other is ToneCurveData && stopsMin == other.stopsMin && stopsMax == other.stopsMax &&
            film.contentEquals(other.film) && paper.contentEquals(other.paper) && rgb.contentEquals(other.rgb)

    override fun hashCode(): Int =
        (((stopsMin.hashCode() * 31 + stopsMax.hashCode()) * 31 + film.contentHashCode()) * 31 +
            paper.contentHashCode()) * 31 + rgb.contentHashCode()
}

/** Column-wise luminance waveform scope computed from a preview bitmap. */
data class LumaWaveform(val columns: Int, val rows: Int, val density: FloatArray) {
    companion object {
        fun compute(bitmap: Bitmap, columns: Int = 96, rows: Int = 40): LumaWaveform {
            val w = bitmap.width
            val h = bitmap.height
            if (w <= 0 || h <= 0) return LumaWaveform(columns, rows, FloatArray(columns * rows))
            val stepX = max(1, w / columns)
            val stepY = max(1, h / 64)
            val density = FloatArray(columns * rows)
            val rowBuf = IntArray(w)
            var peak = 0f
            var y = 0
            while (y < h) {
                bitmap.getPixels(rowBuf, 0, w, 0, y, w, 1)
                var x = 0
                while (x < w) {
                    val col = ((x.toLong() * columns) / w).toInt().coerceIn(0, columns - 1)
                    val px = rowBuf[x]
                    val r = (px ushr 16) and 0xFF
                    val g = (px ushr 8) and 0xFF
                    val b = px and 0xFF
                    val luma = (0.2126f * r + 0.7152f * g + 0.0722f * b) / 255f
                    val row = ((1f - luma.coerceIn(0f, 1f)) * (rows - 1)).roundToInt().coerceIn(0, rows - 1)
                    val idx = row * columns + col
                    density[idx] += 1f
                    if (density[idx] > peak) peak = density[idx]
                    x += stepX
                }
                y += stepY
            }
            if (peak > 0f) {
                val inv = 1f / peak
                for (i in density.indices) density[i] = kotlin.math.sqrt(density[i] * inv)
            }
            return LumaWaveform(columns, rows, density)
        }
    }

    override fun equals(other: Any?): Boolean =
        other is LumaWaveform && columns == other.columns && rows == other.rows && density.contentEquals(other.density)

    override fun hashCode(): Int = (columns * 31 + rows) * 31 + density.contentHashCode()
}

/** Cycle order when tapping the floating scope overlay on the photo stage. */
enum class ScopeMode {
    Histogram,
    Waveform;

    fun next(): ScopeMode = entries[(ordinal + 1) % entries.size]
}
