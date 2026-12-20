package dev.negs.app

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlin.math.max
import kotlin.math.roundToInt

enum class ExportFormat(val id: String, val label: String, val ext: String, val mime: String) {
    Jpeg("jpeg", "JPEG", "jpg", "image/jpeg"),
    Heic("heic", "HEIC", "heic", "image/heic"),
    Png("png", "PNG", "png", "image/png"),
    Tiff("tiff", "TIFF", "tiff", "image/tiff");

    companion object {
        fun of(id: String?): ExportFormat = entries.firstOrNull { it.id == id } ?: Jpeg
    }
}

enum class ExportColorSpace(val id: String, val label: String) {
    Srgb("sRGB", "sRGB"),
    DisplayP3("Display P3", "Display P3"),
    AdobeRgb("Adobe RGB (1998)", "Adobe RGB");

    companion object {
        fun of(id: String?): ExportColorSpace = entries.firstOrNull { it.id == id } ?: Srgb
    }
}

data class ExportOptions(
    val format: ExportFormat = ExportFormat.Jpeg,
    val jpegQuality: Int = 92,
    val bitDepth: Int = 8,
    val heicLossless: Boolean = false,
    val longEdgePx: Int? = null,
    val colorSpace: ExportColorSpace = ExportColorSpace.Srgb,
    val copyMetadata: Boolean = true,
) {
    fun effectiveBitDepth(): Int = when (format) {
        ExportFormat.Jpeg -> 8
        ExportFormat.Heic -> if (bitDepth == 10) 10 else 8
        ExportFormat.Png, ExportFormat.Tiff -> if (bitDepth == 16) 16 else 8
    }

    /**
     * Output dimensions after fitting the long edge to [longEdgePx], matching
     * `spektrafilm_io::resize::Fit::dimensions`: preserves aspect ratio and
     * never enlarges.
     */
    fun outputDimensions(w: Int, h: Int): Pair<Int, Int> {
        if (w <= 0 || h <= 0) return w to h
        val target = longEdgePx?.takeIf { it > 0 } ?: return w to h
        val edge = max(w, h)
        if (target >= edge) return w to h
        val scale = target.toDouble() / edge.toDouble()
        fun side(v: Int): Int = if (v == edge) target else max(1, (v * scale).roundToInt())
        return side(w) to side(h)
    }

    fun fitJson(): JsonObject? = longEdgePx?.takeIf { it > 0 }?.let {
        buildJsonObject { put("long_edge", it) }
    }

    fun saveOptionsJson(): JsonObject = buildJsonObject {
        put("jpeg_quality", jpegQuality.coerceIn(1, 100))
        put("copy_metadata", copyMetadata)
        put("color_space", colorSpace.id)
        if (format != ExportFormat.Jpeg) put("bit_depth", effectiveBitDepth())
        if (format == ExportFormat.Heic && heicLossless) put("heic_lossless", true)
    }
}

data class ExportProgress(val stage: String, val done: Int, val total: Int) {
    val fraction: Float? get() = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else null
}
