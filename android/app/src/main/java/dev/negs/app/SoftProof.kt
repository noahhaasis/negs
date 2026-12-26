package dev.negs.app

import android.graphics.Bitmap
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.max
import kotlin.math.pow
import kotlin.math.roundToInt

/**
 * Universal viewing & cross-device export color proofing and calibration.
 *
 * Strictly **preview-only**: exports never apply [DeviceViewingOffset], paper
 * white/black simulation, or ambient surround adjustments. Matches desktop Rust
 * `crates/negs-app/src/soft_proof.rs` primaries, Bradford adaptation, soft
 * gamut-compression knee, calibration card bands, and numeric proof stats.
 */
object SoftProof {
    enum class ProofProfile(val id: String, val title: String) {
        Srgb("srgb", "sRGB (Web / Standard Phone)"),
        DisplayP3("display_p3", "Display P3 (OLED Phone / Mac)"),
        AdobeRgb("adobe_rgb", "Adobe RGB (Print Lab)"),
        Rec2020("rec2020", "Rec. 2020 (Wide Gamut)"),
        MattePaper("matte_paper", "Matte Paper (D50)"),
        GlossyPaper("glossy_paper", "Glossy Paper (D50)");

        val isPaper: Boolean get() = this == MattePaper || this == GlossyPaper

        val primaries: Array<DoubleArray>
            get() = when (this) {
                Srgb, MattePaper, GlossyPaper -> SRGB_PRIMARIES
                DisplayP3 -> DISPLAY_P3_PRIMARIES
                AdobeRgb -> ADOBE_RGB_PRIMARIES
                Rec2020 -> REC2020_PRIMARIES
            }

        val paperBlackLift: Double
            get() = when (this) {
                MattePaper -> 0.025
                GlossyPaper -> 0.006
                else -> 0.0
            }

        val paperWhiteScale: DoubleArray
            get() = when (this) {
                MattePaper -> doubleArrayOf(0.955, 0.945, 0.900)
                GlossyPaper -> doubleArrayOf(0.985, 0.982, 0.962)
                else -> doubleArrayOf(1.0, 1.0, 1.0)
            }

        companion object {
            fun fromId(id: String): ProofProfile = entries.firstOrNull { it.id == id } ?: Srgb
        }
    }

    enum class ProofIntent(val id: String, val title: String) {
        Perceptual("perceptual", "Perceptual"),
        RelativeColorimetric("relative", "Relative"),
    }

    enum class AmbientPreset(val id: String, val label: String, val nits: Int, val surroundGammaBias: Double) {
        DimStudio("dim_studio", "Dim 80 cd/m²", 80, 0.0),
        Office("office", "Office 120 cd/m²", 120, -0.02),
        DaylightPhone("daylight_phone", "Phone 350 cd/m²", 350, -0.05),
        OutdoorSun("outdoor_sun", "Sun 800 cd/m²", 800, -0.09);

        companion object {
            fun fromId(id: String): AmbientPreset = entries.firstOrNull { it.id == id } ?: Office
        }
    }

    data class DeviceViewingOffset(
        val gammaOffset: Double = 0.0,
        val blackLift: Double = 0.0,
        val whiteKelvinShift: Double = 0.0,
    ) {
        fun clamped(): DeviceViewingOffset = DeviceViewingOffset(
            gammaOffset = if (gammaOffset.isFinite()) gammaOffset.coerceIn(-0.25, 0.25) else 0.0,
            blackLift = if (blackLift.isFinite()) blackLift.coerceIn(0.0, 0.06) else 0.0,
            whiteKelvinShift = if (whiteKelvinShift.isFinite()) whiteKelvinShift.coerceIn(-1500.0, 1500.0) else 0.0,
        )

        val isIdentity: Boolean
            get() {
                val c = clamped()
                return abs(c.gammaOffset) < 1e-6 && abs(c.blackLift) < 1e-6 && abs(c.whiteKelvinShift) < 1.0
            }
    }

    data class ProofOptions(
        val enabled: Boolean = false,
        val sourceSpace: ProofProfile = ProofProfile.Srgb,
        val targetProfile: ProofProfile = ProofProfile.Srgb,
        val intent: ProofIntent = ProofIntent.RelativeColorimetric,
        val simulatePaperWhite: Boolean = true,
        val simulateBlackInk: Boolean = true,
        val showGamutWarning: Boolean = false,
        val ambient: AmbientPreset = AmbientPreset.Office,
        val deviceOffset: DeviceViewingOffset = DeviceViewingOffset(),
    )

    data class ProofStats(
        val pixelCount: Int,
        val outOfGamutCount: Int,
        val outOfGamutPct: Double,
        val clippedHighlightPct: Double,
        val crushedShadowPct: Double,
        val mae: Double,
        val meanDelta: Double,
        val chromaDelta: Double,
        val psnr: Double,
    )

    private val SRGB_PRIMARIES = arrayOf(
        doubleArrayOf(0.64, 0.33),
        doubleArrayOf(0.30, 0.60),
        doubleArrayOf(0.15, 0.06),
        doubleArrayOf(0.3127, 0.3290),
    )
    private val DISPLAY_P3_PRIMARIES = arrayOf(
        doubleArrayOf(0.68, 0.32),
        doubleArrayOf(0.265, 0.69),
        doubleArrayOf(0.15, 0.06),
        doubleArrayOf(0.3127, 0.3290),
    )
    private val ADOBE_RGB_PRIMARIES = arrayOf(
        doubleArrayOf(0.64, 0.33),
        doubleArrayOf(0.21, 0.71),
        doubleArrayOf(0.15, 0.06),
        doubleArrayOf(0.3127, 0.3290),
    )
    private val REC2020_PRIMARIES = arrayOf(
        doubleArrayOf(0.708, 0.292),
        doubleArrayOf(0.170, 0.797),
        doubleArrayOf(0.131, 0.046),
        doubleArrayOf(0.3127, 0.3290),
    )
    private val D65_XY = doubleArrayOf(0.3127, 0.3290)
    private val BRADFORD = arrayOf(
        doubleArrayOf(0.8951, 0.2664, -0.1614),
        doubleArrayOf(-0.7502, 1.7135, 0.0367),
        doubleArrayOf(0.0389, -0.0685, 1.0296),
    )

    val CALIBRATION_PATCHES = arrayOf(
        intArrayOf(119, 119, 119),
        intArrayOf(194, 150, 130),
        intArrayOf(115, 82, 68),
        intArrayOf(224, 52, 46),
        intArrayOf(56, 178, 76),
        intArrayOf(42, 92, 210),
        intArrayOf(0, 172, 198),
        intArrayOf(242, 198, 64),
    )

    fun srgbDecode(v: Double): Double {
        val x = v.coerceIn(0.0, 1.0)
        return if (x <= 0.04045) x / 12.92 else ((x + 0.055) / 1.055).pow(2.4)
    }

    fun srgbEncode(v: Double): Double {
        val x = v.coerceIn(0.0, 1.0)
        return if (x <= 0.0031308) x * 12.92 else 1.055 * x.pow(1.0 / 2.4) - 0.055
    }

    private fun xyToXyz(xy: DoubleArray) = doubleArrayOf(xy[0] / xy[1], 1.0, (1.0 - xy[0] - xy[1]) / xy[1])

    private fun invert3(m: Array<DoubleArray>): Array<DoubleArray> {
        val det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) -
            m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) +
            m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
        fun c(a: Int, b: Int, c: Int, d: Int) = m[a][b] * m[c][d] - m[a][d] * m[c][b]
        return arrayOf(
            doubleArrayOf(c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det),
            doubleArrayOf(-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det),
            doubleArrayOf(c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det),
        )
    }

    private fun mul3(a: Array<DoubleArray>, b: Array<DoubleArray>): Array<DoubleArray> {
        val out = Array(3) { DoubleArray(3) }
        for (i in 0..2) {
            for (j in 0..2) {
                out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j]
            }
        }
        return out
    }

    private fun apply3(m: Array<DoubleArray>, r: Double, g: Double, b: Double): DoubleArray = doubleArrayOf(
        m[0][0] * r + m[0][1] * g + m[0][2] * b,
        m[1][0] * r + m[1][1] * g + m[1][2] * b,
        m[2][0] * r + m[2][1] * g + m[2][2] * b,
    )

    private fun rgbToXyzMatrix(primaries: Array<DoubleArray>): Array<DoubleArray> {
        val r = xyToXyz(primaries[0])
        val g = xyToXyz(primaries[1])
        val b = xyToXyz(primaries[2])
        val w = xyToXyz(primaries[3])
        val p = arrayOf(
            doubleArrayOf(r[0], g[0], b[0]),
            doubleArrayOf(r[1], g[1], b[1]),
            doubleArrayOf(r[2], g[2], b[2]),
        )
        val s = apply3(invert3(p), w[0], w[1], w[2])
        return arrayOf(
            doubleArrayOf(p[0][0] * s[0], p[0][1] * s[1], p[0][2] * s[2]),
            doubleArrayOf(p[1][0] * s[0], p[1][1] * s[1], p[1][2] * s[2]),
            doubleArrayOf(p[2][0] * s[0], p[2][1] * s[1], p[2][2] * s[2]),
        )
    }

    fun daylightXy(kelvin: Double): DoubleArray {
        val t = kelvin.coerceIn(4000.0, 10000.0)
        val x = if (t <= 7000.0) {
            -4.6070e9 / (t * t * t) + 2.9678e6 / (t * t) + 0.09911e3 / t + 0.244063
        } else {
            -2.0064e9 / (t * t * t) + 1.9018e6 / (t * t) + 0.24748e3 / t + 0.237040
        }
        val y = -3.0 * x * x + 2.87 * x - 0.275
        return doubleArrayOf(x, y)
    }

    private fun bradfordAdapt(fromXy: DoubleArray, toXy: DoubleArray): Array<DoubleArray> {
        val f = xyToXyz(fromXy)
        val t = xyToXyz(toXy)
        val src = apply3(BRADFORD, f[0], f[1], f[2])
        val dst = apply3(BRADFORD, t[0], t[1], t[2])
        val scale = arrayOf(
            doubleArrayOf(dst[0] / src[0], 0.0, 0.0),
            doubleArrayOf(0.0, dst[1] / src[1], 0.0),
            doubleArrayOf(0.0, 0.0, dst[2] / src[2]),
        )
        return mul3(invert3(BRADFORD), mul3(scale, BRADFORD))
    }

    private fun softCompressChannel(v: Double): Double = when {
        v > 1.0 -> 1.0 - 0.04 * (1.0 - exp(-(v - 1.0) * 4.0))
        v < 0.0 -> 0.02 * (1.0 - exp(-(-v) * 4.0))
        else -> v
    }

    private fun luma(r: Double, g: Double, b: Double) = 0.2126 * r + 0.7152 * g + 0.0722 * b

    /** Pure RGBA8 byte transform (testable on JVM without Android Bitmap). */
    fun proofRgba8(rgba: ByteArray, width: Int, height: Int, options: ProofOptions): Pair<ByteArray, ProofStats> {
        val px = width * height
        if (px <= 0 || rgba.size < px * 4) {
            return rgba.copyOf() to ProofStats(0, 0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, Double.POSITIVE_INFINITY)
        }
        val srcXyz = rgbToXyzMatrix(options.sourceSpace.primaries)
        val dstXyz = rgbToXyzMatrix(options.targetProfile.primaries)
        val srcToDst = mul3(invert3(dstXyz), srcXyz)
        val dstToSrc = mul3(invert3(srcXyz), dstXyz)
        val offset = options.deviceOffset.clamped()
        val whiteAdapt = if (abs(offset.whiteKelvinShift) >= 1.0) {
            mul3(invert3(srcXyz), mul3(bradfordAdapt(D65_XY, daylightXy(6504.0 + offset.whiteKelvinShift)), srcXyz))
        } else {
            null
        }
        val paperBlack = if (options.targetProfile.isPaper && options.simulateBlackInk) options.targetProfile.paperBlackLift else 0.0
        val paperWhite = if (options.targetProfile.isPaper && options.simulatePaperWhite) options.targetProfile.paperWhiteScale else doubleArrayOf(1.0, 1.0, 1.0)
        val totalGamma = (1.0 + offset.gammaOffset + options.ambient.surroundGammaBias).coerceIn(0.65, 1.45)
        val totalBlackLift = (paperBlack + offset.blackLift).coerceIn(0.0, 0.12)

        val out = rgba.copyOf()
        var oogCount = 0
        var hiCount = 0
        var loCount = 0
        var sumAbs = 0.0
        var sumSigned = 0.0
        var sumSq = 0.0
        var sumChroma = 0.0

        for (i in 0 until px) {
            val idx = i * 4
            val r0 = (rgba[idx].toInt() and 0xFF).toDouble()
            val g0 = (rgba[idx + 1].toInt() and 0xFF).toDouble()
            val b0 = (rgba[idx + 2].toInt() and 0xFF).toDouble()

            val dst = apply3(srcToDst, srgbDecode(r0 / 255.0), srgbDecode(g0 / 255.0), srgbDecode(b0 / 255.0))
            val oog = dst[0] < -0.002 || dst[0] > 1.002 || dst[1] < -0.002 || dst[1] > 1.002 || dst[2] < -0.002 || dst[2] > 1.002
            if (oog) oogCount++
            if (dst[0] > 0.996 || dst[1] > 0.996 || dst[2] > 0.996) hiCount++
            if (dst[0] < 0.004 && dst[1] < 0.004 && dst[2] < 0.004) loCount++

            val mapped = if (options.intent == ProofIntent.Perceptual) {
                doubleArrayOf(softCompressChannel(dst[0]), softCompressChannel(dst[1]), softCompressChannel(dst[2]))
            } else {
                doubleArrayOf(dst[0].coerceIn(0.0, 1.0), dst[1].coerceIn(0.0, 1.0), dst[2].coerceIn(0.0, 1.0))
            }

            var proof = apply3(dstToSrc, mapped[0], mapped[1], mapped[2])
            for (c in 0..2) {
                var v = proof[c].coerceIn(0.0, 1.0)
                v = totalBlackLift + v * max(0.0, paperWhite[c] - totalBlackLift)
                if (abs(totalGamma - 1.0) > 1e-6) v = v.pow(totalGamma)
                proof[c] = v.coerceIn(0.0, 1.0)
            }
            if (whiteAdapt != null) {
                val a = apply3(whiteAdapt, proof[0], proof[1], proof[2])
                proof = doubleArrayOf(a[0].coerceIn(0.0, 1.0), a[1].coerceIn(0.0, 1.0), a[2].coerceIn(0.0, 1.0))
            }

            val r1 = (srgbEncode(proof[0]) * 255.0).roundToInt().coerceIn(0, 255).toDouble()
            val g1 = (srgbEncode(proof[1]) * 255.0).roundToInt().coerceIn(0, 255).toDouble()
            val b1 = (srgbEncode(proof[2]) * 255.0).roundToInt().coerceIn(0, 255).toDouble()

            val y0 = luma(r0, g0, b0)
            val y1 = luma(r1, g1, b1)
            val delta = y1 - y0
            sumAbs += abs(delta)
            sumSigned += delta
            sumSq += delta * delta
            sumChroma += 0.5 * (abs((b1 - y1) - (b0 - y0)) + abs((r1 - y1) - (r0 - y0)))

            if (options.showGamutWarning && oog) {
                out[idx] = 235.toByte()
                out[idx + 1] = 36.toByte()
                out[idx + 2] = 178.toByte()
            } else {
                out[idx] = r1.toInt().toByte()
                out[idx + 1] = g1.toInt().toByte()
                out[idx + 2] = b1.toInt().toByte()
            }
        }
        val n = px.toDouble()
        val mse = sumSq / n
        val psnr = if (mse <= 1e-12) Double.POSITIVE_INFINITY else 10.0 * log10((255.0 * 255.0) / mse)
        return out to ProofStats(
            pixelCount = px,
            outOfGamutCount = oogCount,
            outOfGamutPct = oogCount * 100.0 / n,
            clippedHighlightPct = hiCount * 100.0 / n,
            crushedShadowPct = loCount * 100.0 / n,
            mae = sumAbs / n,
            meanDelta = sumSigned / n,
            chromaDelta = sumChroma / n,
            psnr = psnr,
        )
    }

    /** Generate the deterministic universal PC↔Phone calibration card (RGBA8). */
    fun generateCalibrationCardRgba8(width: Int, height: Int): ByteArray {
        val w = width.coerceAtLeast(16)
        val h = height.coerceAtLeast(16)
        val out = ByteArray(w * h * 4)
        val shadowHi = intArrayOf(3, 5, 10, 20, 235, 245, 250, 252)
        for (y in 0 until h) {
            val yf = y.toDouble() / h.toDouble()
            for (x in 0 until w) {
                val xf = x.toDouble() / w.toDouble()
                val rgb = when {
                    yf < 0.30 -> {
                        val v = (floor(xf * 16.0).toInt().coerceIn(0, 15) * 255.0 / 15.0).roundToInt()
                        intArrayOf(v, v, v)
                    }
                    yf < 0.50 -> {
                        val v = shadowHi[floor(xf * 8.0).toInt().coerceIn(0, 7)]
                        intArrayOf(v, v, v)
                    }
                    yf < 0.70 -> intArrayOf(119, 119, 119)
                    else -> CALIBRATION_PATCHES[floor(xf * 8.0).toInt().coerceIn(0, 7)]
                }
                val i = (y * w + x) * 4
                out[i] = rgb[0].toByte()
                out[i + 1] = rgb[1].toByte()
                out[i + 2] = rgb[2].toByte()
                out[i + 3] = 255.toByte()
            }
        }
        return out
    }

    /** Android Bitmap wrapper for preview rendering (never called during export). */
    fun proofBitmap(source: Bitmap, options: ProofOptions): Pair<Bitmap, ProofStats> {
        val w = source.width
        val h = source.height
        val argb = IntArray(w * h)
        source.getPixels(argb, 0, w, 0, 0, w, h)
        val rgba = ByteArray(w * h * 4)
        for (i in argb.indices) {
            val p = argb[i]
            val idx = i * 4
            rgba[idx] = ((p ushr 16) and 0xFF).toByte()
            rgba[idx + 1] = ((p ushr 8) and 0xFF).toByte()
            rgba[idx + 2] = (p and 0xFF).toByte()
            rgba[idx + 3] = ((p ushr 24) and 0xFF).toByte()
        }
        val (outRgba, stats) = proofRgba8(rgba, w, h, options)
        val outArgb = IntArray(w * h)
        for (i in outArgb.indices) {
            val idx = i * 4
            val r = outRgba[idx].toInt() and 0xFF
            val g = outRgba[idx + 1].toInt() and 0xFF
            val b = outRgba[idx + 2].toInt() and 0xFF
            val a = outRgba[idx + 3].toInt() and 0xFF
            outArgb[i] = (a shl 24) or (r shl 16) or (g shl 8) or b
        }
        return Bitmap.createBitmap(outArgb, w, h, Bitmap.Config.ARGB_8888) to stats
    }

    /** Render the universal PC↔Phone calibration card as an Android [Bitmap]. */
    fun calibrationCardBitmap(width: Int = 640, height: Int = 360): Bitmap {
        val w = width.coerceAtLeast(16)
        val h = height.coerceAtLeast(16)
        val rgba = generateCalibrationCardRgba8(w, h)
        val argb = IntArray(w * h)
        for (i in argb.indices) {
            val idx = i * 4
            val r = rgba[idx].toInt() and 0xFF
            val g = rgba[idx + 1].toInt() and 0xFF
            val b = rgba[idx + 2].toInt() and 0xFF
            argb[i] = (0xFF shl 24) or (r shl 16) or (g shl 8) or b
        }
        return Bitmap.createBitmap(argb, w, h, Bitmap.Config.ARGB_8888)
    }
}
