package dev.negs.app

import android.graphics.Bitmap
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sqrt

/**
 * 256-bin RGB + luma histogram normalized to `0f..1f`, where `1f` is the peak
 * across RGB channels (excluding extreme 0/255 spikes when interior bins are
 * populated so clipped pixels do not flatten the midtones).
 */
data class RgbHistogram(
    val red: FloatArray,
    val green: FloatArray,
    val blue: FloatArray,
    val luma: FloatArray,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RgbHistogram) return false
        return red.contentEquals(other.red) &&
            green.contentEquals(other.green) &&
            blue.contentEquals(other.blue) &&
            luma.contentEquals(other.luma)
    }

    override fun hashCode(): Int {
        var result = red.contentHashCode()
        result = 31 * result + green.contentHashCode()
        result = 31 * result + blue.contentHashCode()
        result = 31 * result + luma.contentHashCode()
        return result
    }

    companion object {
        const val BINS = 256
        fun empty() = RgbHistogram(FloatArray(BINS), FloatArray(BINS), FloatArray(BINS), FloatArray(BINS))
    }
}

object HistogramCalculator {
    private const val MAX_SAMPLES = 65_536

    /** Pure-Kotlin histogram calculation on packed ARGB_8888 pixels. */
    fun computeFromArgb(
        pixels: IntArray,
        width: Int,
        height: Int,
        crop: CropSettings = CropSettings.Full,
    ): RgbHistogram {
        if (width <= 0 || height <= 0 || pixels.isEmpty()) return RgbHistogram.empty()
        val availRows = min(height, pixels.size / width)
        if (availRows <= 0) return RgbHistogram.empty()

        val x0 = (crop.x * width).roundToInt().coerceIn(0, width - 1)
        val y0 = (crop.y * availRows).roundToInt().coerceIn(0, availRows - 1)
        val x1 = ((crop.x + crop.width) * width).roundToInt().coerceIn(x0 + 1, width)
        val y1 = ((crop.y + crop.height) * availRows).roundToInt().coerceIn(y0 + 1, availRows)

        val rCounts = IntArray(RgbHistogram.BINS)
        val gCounts = IntArray(RgbHistogram.BINS)
        val bCounts = IntArray(RgbHistogram.BINS)
        val yCounts = IntArray(RgbHistogram.BINS)

        for (y in y0 until y1) {
            val rowOffset = y * width
            for (x in x0 until x1) {
                val px = pixels[rowOffset + x]
                val r = (px ushr 16) and 0xFF
                val g = (px ushr 8) and 0xFF
                val b = px and 0xFF
                val luma = (54 * r + 183 * g + 19 * b + 128) ushr 8
                rCounts[r]++
                gCounts[g]++
                bCounts[b]++
                yCounts[luma]++
            }
        }

        var interiorPeak = 0
        for (i in 1..254) {
            if (rCounts[i] > interiorPeak) interiorPeak = rCounts[i]
            if (gCounts[i] > interiorPeak) interiorPeak = gCounts[i]
            if (bCounts[i] > interiorPeak) interiorPeak = bCounts[i]
        }
        val peak = if (interiorPeak > 0) {
            interiorPeak
        } else {
            maxOf(rCounts[0], rCounts[255], gCounts[0], gCounts[255], bCounts[0], bCounts[255])
        }
        if (peak <= 0) return RgbHistogram.empty()

        val inv = 1f / peak.toFloat()
        val red = FloatArray(RgbHistogram.BINS)
        val green = FloatArray(RgbHistogram.BINS)
        val blue = FloatArray(RgbHistogram.BINS)
        val luma = FloatArray(RgbHistogram.BINS)
        for (i in 0 until RgbHistogram.BINS) {
            red[i] = (rCounts[i] * inv).coerceIn(0f, 1f)
            green[i] = (gCounts[i] * inv).coerceIn(0f, 1f)
            blue[i] = (bCounts[i] * inv).coerceIn(0f, 1f)
            luma[i] = (yCounts[i] * inv).coerceIn(0f, 1f)
        }
        return RgbHistogram(red, green, blue, luma)
    }

    /**
     * Computes the histogram of [bitmap] inside [crop], subsampling by stride
     * so at most ~65,536 pixels are read.
     */
    fun compute(bitmap: Bitmap, crop: CropSettings = CropSettings.Full): RgbHistogram {
        val bw = bitmap.width
        val bh = bitmap.height
        if (bw <= 0 || bh <= 0) return RgbHistogram.empty()

        val x0 = (crop.x * bw).roundToInt().coerceIn(0, bw - 1)
        val y0 = (crop.y * bh).roundToInt().coerceIn(0, bh - 1)
        val x1 = ((crop.x + crop.width) * bw).roundToInt().coerceIn(x0 + 1, bw)
        val y1 = ((crop.y + crop.height) * bh).roundToInt().coerceIn(y0 + 1, bh)

        val rw = x1 - x0
        val rh = y1 - y0
        val total = rw.toLong() * rh.toLong()
        val stride = max(1, ceil(sqrt(total.toDouble() / MAX_SAMPLES)).toInt())

        if (stride == 1) {
            val pixels = IntArray(rw * rh)
            bitmap.getPixels(pixels, 0, rw, x0, y0, rw, rh)
            return computeFromArgb(pixels, rw, rh)
        }

        val sw = (rw + stride - 1) / stride
        val sh = (rh + stride - 1) / stride
        val sampled = IntArray(sw * sh)
        val rowBuf = IntArray(rw)
        var dst = 0
        var y = y0
        while (y < y1 && dst < sampled.size) {
            bitmap.getPixels(rowBuf, 0, rw, x0, y, rw, 1)
            var x = 0
            while (x < rw && dst < sampled.size) {
                sampled[dst++] = rowBuf[x]
                x += stride
            }
            y += stride
        }
        return computeFromArgb(sampled, sw, sh)
    }
}
