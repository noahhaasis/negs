package dev.negs.app

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlin.math.max
import kotlin.math.roundToInt

enum class ExportFormat(val id: String, val label: String, val ext: String, val mime: String) {
    Jpeg("jpeg", "JPEG", "jpg", "image/jpeg"),
    Png("png", "PNG", "png", "image/png"),
    Tiff("tiff", "TIFF", "tiff", "image/tiff");

    companion object {
        fun of(id: String?): ExportFormat = entries.firstOrNull { it.id == id } ?: Jpeg
    }
}

enum class ExportColorSpace(val id: String, val label: String, val requires16Bit: Boolean = false) {
    Srgb("sRGB", "sRGB"),
    DisplayP3("Display P3", "Display P3"),
    AdobeRgb("Adobe RGB (1998)", "Adobe RGB"),
    ProPhotoRgb("ProPhoto RGB", "ProPhoto", requires16Bit = true);

    companion object {
        fun of(id: String?): ExportColorSpace = entries.firstOrNull { it.id == id } ?: Srgb
    }
}

data class ExportOptions(
    val format: ExportFormat = ExportFormat.Jpeg,
    val jpegQuality: Int = 92,
    val bitDepth: Int = 8,
    val longEdgePx: Int? = null,
    val colorSpace: ExportColorSpace = ExportColorSpace.Srgb,
    val copyMetadata: Boolean = true,
) {
    fun effectiveBitDepth(): Int = when {
        format == ExportFormat.Jpeg -> 8
        colorSpace.requires16Bit -> 16
        bitDepth == 16 -> 16
        else -> 8
    }

    fun effectiveColorSpace(): ExportColorSpace =
        if (format == ExportFormat.Jpeg && colorSpace.requires16Bit) ExportColorSpace.DisplayP3 else colorSpace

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
        put("color_space", effectiveColorSpace().id)
        if (format != ExportFormat.Jpeg) put("bit_depth", effectiveBitDepth())
    }
}

data class ExportProgress(val stage: String, val done: Int, val total: Int) {
    val fraction: Float? get() = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else null
}
