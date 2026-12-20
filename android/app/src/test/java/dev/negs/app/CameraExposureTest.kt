package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

class CameraExposureTest {

    @Test
    fun shutterAndIsoLogarithmicSliderRoundTrips() {
        val minNs = 100_000L // 1/10000s
        val maxNs = 30_000_000_000L // 30s (slider caps at 4s)
        val testSpeeds = listOf(100_000L, 1_000_000L, 8_000_000L, 16_666_667L, 500_000_000L, 4_000_000_000L)
        for (ns in testSpeeds) {
            val t = ExposureMath.shutterToSlider(ns, minNs, maxNs)
            val back = ExposureMath.sliderToShutter(t, minNs, maxNs)
            val relErr = kotlin.math.abs(back - ns).toDouble() / ns.toDouble()
            assertTrue("Shutter round-trip error $relErr for $ns ns", relErr < 0.002)
        }

        val minIso = 50
        val maxIso = 12800
        for (iso in listOf(50, 100, 200, 400, 800, 1600, 3200, 6400, 12800)) {
            val t = ExposureMath.isoToSlider(iso, minIso, maxIso)
            val back = ExposureMath.sliderToIso(t, minIso, maxIso)
            assertTrue("ISO round-trip $iso -> $back", kotlin.math.abs(back - iso) <= 1)
        }
    }

    @Test
    fun shutterEvAndFocusFormatting() {
        assertEquals("1/4000s", ExposureMath.formatShutter(250_000L))
        assertEquals("1/125s", ExposureMath.formatShutter(8_000_000L))
        assertEquals("0.5s", ExposureMath.formatShutter(500_000_000L))
        assertEquals("1s", ExposureMath.formatShutter(1_000_000_000L))
        assertEquals("2.5s", ExposureMath.formatShutter(2_500_000_000L))

        assertEquals("+0.7 EV", ExposureMath.formatEv(0.6667f))
        assertEquals("0.0 EV", ExposureMath.formatEv(0f))
        assertEquals("-1.3 EV", ExposureMath.formatEv(-1.333f))

        assertEquals("∞", ExposureMath.formatFocusDistance(0f))
        assertEquals("2.0m", ExposureMath.formatFocusDistance(0.5f))
        assertEquals("25cm", ExposureMath.formatFocusDistance(4.0f))
    }

    @Test
    fun orientationMappingForBackAndFrontSensors() {
        // Back sensor (90 deg) held upright (0 deg) -> 90 / EXIF ROTATE_90
        assertEquals(90, ExposureMath.computeJpegOrientation(90, 0, frontFacing = false))
        assertEquals(ExposureMath.EXIF_ORIENTATION_ROTATE_90, ExposureMath.computeDngExifOrientation(90, 0, frontFacing = false))

        // Back sensor rotated 90 CW -> 180 / EXIF ROTATE_180
        assertEquals(180, ExposureMath.computeJpegOrientation(90, 90, frontFacing = false))
        assertEquals(ExposureMath.EXIF_ORIENTATION_ROTATE_180, ExposureMath.computeDngExifOrientation(90, 90, frontFacing = false))

        // Back sensor rotated 270 -> 0 / EXIF NORMAL
        assertEquals(0, ExposureMath.computeJpegOrientation(90, 270, frontFacing = false))
        assertEquals(ExposureMath.EXIF_ORIENTATION_NORMAL, ExposureMath.computeDngExifOrientation(90, 270, frontFacing = false))

        // Front sensor (270 deg) rotated 90 -> 180
        assertEquals(180, ExposureMath.computeJpegOrientation(270, 90, frontFacing = true))
        assertEquals(ExposureMath.EXIF_ORIENTATION_ROTATE_180, ExposureMath.computeDngExifOrientation(270, 90, frontFacing = true))
    }

    @Test
    fun tapToMeteringRectIsClampedInsideSensorActiveArray() {
        val corners = listOf(0f to 0f, 1f to 0f, 0f to 1f, 1f to 1f, 0.5f to 0.5f)
        for ((x, y) in corners) {
            val r = ExposureMath.mapTapToMeteringRect(
                normX = x,
                normY = y,
                activeWidth = 4080,
                activeHeight = 3060,
                sensorOrientation = 90,
                frontFacing = false,
            )
            assertTrue(r[0] >= 0 && r[1] >= 0)
            assertTrue(r[2] <= 4080 && r[3] <= 3060)
            assertTrue(r[2] > r[0] && r[3] > r[1])
        }
        val center = ExposureMath.mapTapToMeteringRect(0.5f, 0.5f, 4000, 3000, 90, false)
        assertTrue(center[0] < 2000 && center[2] > 2000)
        assertTrue(center[1] < 1500 && center[3] > 1500)
    }

    @Test
    fun captureFileNameFormat() {
        val utc = TimeZone.getTimeZone("UTC")
        assertEquals("NEGS_19700101_000001_234.dng", ExposureMath.captureFileName(1234L, raw = true, timeZone = utc))
        assertEquals("NEGS_19700101_000001_234.jpg", ExposureMath.captureFileName(1234L, raw = false, timeZone = utc))
    }

    @Test
    fun cubeLutParserParsesValidGridAndClamps() {
        val cube = """
            # Created by Negs / spektrafilm
            TITLE "Test 2x2x2"
            LUT_3D_SIZE 2
            DOMAIN_MIN 0.0 0.0 0.0
            DOMAIN_MAX 1.0 1.0 1.0

            -0.1 0.0 0.0
            1.2 0.0 0.0
            0.0 1.0 0.0
            1.0 1.0 0.0
            0.0 0.0 1.0
            1.0 0.0 1.0
            0.0 1.0 1.0
            0.5 0.5 0.5
        """.trimIndent()
        val lut = CubeLutParser.parse(cube)
        assertEquals(2, lut.size)
        assertEquals(24, lut.rgbBytes.size)
        // Entry 0 clamped -0.1 -> 0
        assertEquals(0, lut.rgbBytes[0].toInt() and 0xFF)
        // Entry 1 clamped 1.2 -> 255
        assertEquals(255, lut.rgbBytes[3].toInt() and 0xFF)
        // Entry 7 (0.5, 0.5, 0.5) -> 128
        assertEquals(128, lut.rgbBytes[21].toInt() and 0xFF)
    }

    @Test(expected = IllegalArgumentException::class)
    fun cubeLutParserRejectsTruncatedInput() {
        val bad = """
            LUT_3D_SIZE 2
            0.0 0.0 0.0
            1.0 0.0 0.0
        """.trimIndent()
        CubeLutParser.parse(bad)
    }

    private fun mulMat4Vec(m: FloatArray, x: Float, y: Float): Pair<Float, Float> {
        val rx = m[0] * x + m[4] * y + m[12]
        val ry = m[1] * x + m[5] * y + m[13]
        return rx to ry
    }

    @Test
    fun previewMvpMatrixRotatesUprightAndFitsAspectInPortraitAndLandscape() {
        // 4:3 sensor (1440x1080), sensorOrientation = 90
        // Portrait 1080x2400 (rotation 0): top of scene (0, +1) stays UP (0, +scaleY)
        val m0 = ExposureMath.computePreviewMvpMatrix(1440, 1080, 1080, 2400, 90, 0)
        val top0 = mulMat4Vec(m0, 0f, 1f)
        assertEquals(0f, top0.first, 1e-4f)
        assertTrue(top0.second > 0f && top0.second <= 1.0001f)
        val right0 = mulMat4Vec(m0, 1f, 0f)
        assertEquals(1f, right0.first, 1e-4f)
        assertEquals(0f, right0.second, 1e-4f)

        // Landscape 2400x1080 (rotation 90): RotateZ(+90°) maps (+1, 0) to (0, +1.0)
        // and scales width to (4/3)/(2400/1080) = 0.6.
        val m90 = ExposureMath.computePreviewMvpMatrix(1440, 1080, 2400, 1080, 90, 90)
        val top90 = mulMat4Vec(m90, 1f, 0f)
        assertEquals(0f, top90.first, 1e-4f)
        assertEquals(1f, top90.second, 1e-4f)
        val right90 = mulMat4Vec(m90, 0f, -1f)
        assertEquals(0.6f, right90.first, 1e-4f)
        assertEquals(0f, right90.second, 1e-4f)

        // Upside-down portrait (rotation 180): physical top (0, -1) rotates to screen UP (0, +scaleY)
        val m180 = ExposureMath.computePreviewMvpMatrix(1440, 1080, 1080, 2400, 90, 180)
        val top180 = mulMat4Vec(m180, 0f, -1f)
        assertEquals(0f, top180.first, 1e-4f)
        assertTrue(top180.second > 0f && top180.second <= 1.0001f)

        // Reverse landscape (rotation 270): RotateZ(+270°) maps (-1, 0) to (0, +1.0)
        val m270 = ExposureMath.computePreviewMvpMatrix(1440, 1080, 2400, 1080, 90, 270)
        val top270 = mulMat4Vec(m270, -1f, 0f)
        assertEquals(0f, top270.first, 1e-4f)
        assertEquals(1f, top270.second, 1e-4f)
    }

    @Test
    fun effectiveMaxShutterExposesTrueHardwareLimitUpTo60s() {
        val minNs = 100_000L
        assertEquals(15_000_000_000L, ExposureMath.effectiveMaxShutterNs(15_000_000_000L, minNs))
        assertEquals(30_000_000_000L, ExposureMath.effectiveMaxShutterNs(30_000_000_000L, minNs))
        assertEquals(60_000_000_000L, ExposureMath.effectiveMaxShutterNs(Long.MAX_VALUE, minNs))

        val t = ExposureMath.shutterToSlider(30_000_000_000L, minNs, 30_000_000_000L)
        assertEquals(1f, t, 1e-4f)
        assertEquals(30_000_000_000L, ExposureMath.sliderToShutter(t, minNs, 30_000_000_000L))
        assertEquals("30s", ExposureMath.formatShutter(30_000_000_000L))
    }

    @Test
    fun tapToMeteringRectAccountsForDisplayRotation() {
        // In landscape (displayRotationDeg = 90) with sensorOrientation = 90, effective = 0:
        // tapping near left edge (0.1, 0.5) maps near small X of active array.
        val leftTap = ExposureMath.mapTapToMeteringRect(
            normX = 0.1f,
            normY = 0.5f,
            activeWidth = 4000,
            activeHeight = 3000,
            sensorOrientation = 90,
            frontFacing = false,
            displayRotationDeg = 90,
        )
        val rightTap = ExposureMath.mapTapToMeteringRect(
            normX = 0.9f,
            normY = 0.5f,
            activeWidth = 4000,
            activeHeight = 3000,
            sensorOrientation = 90,
            frontFacing = false,
            displayRotationDeg = 90,
        )
        assertTrue("Expected left tap X < right tap X", leftTap[0] < rightTap[0])

        // Reverse landscape (displayRotationDeg = 270): left/right should invert relative to rotation 90.
        val revLeft = ExposureMath.mapTapToMeteringRect(
            normX = 0.1f,
            normY = 0.5f,
            activeWidth = 4000,
            activeHeight = 3000,
            sensorOrientation = 90,
            frontFacing = false,
            displayRotationDeg = 270,
        )
        assertTrue("Expected reverse landscape to flip tap mapping", revLeft[0] > leftTap[0])
    }
}
