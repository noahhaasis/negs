package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HistogramTest {
    private fun argb(r: Int, g: Int, b: Int): Int =
        (0xFF shl 24) or ((r and 0xFF) shl 16) or ((g and 0xFF) shl 8) or (b and 0xFF)

    @Test
    fun emptyInputReturnsZeroedHistogram() {
        val h = HistogramCalculator.computeFromArgb(IntArray(0), 0, 0)
        assertEquals(256, h.red.size)
        assertEquals(256, h.green.size)
        assertEquals(256, h.blue.size)
        assertEquals(256, h.luma.size)
        assertTrue(h.red.all { it == 0f })
        assertTrue(h.luma.all { it == 0f })
    }

    @Test
    fun solidMidGrayPeaksAtExpectedBin() {
        val pixels = IntArray(16) { argb(128, 128, 128) }
        val h = HistogramCalculator.computeFromArgb(pixels, 4, 4)
        assertEquals(1f, h.red[128], 1e-6f)
        assertEquals(1f, h.green[128], 1e-6f)
        assertEquals(1f, h.blue[128], 1e-6f)
        assertEquals(1f, h.luma[128], 1e-6f)
        assertEquals(0f, h.red[0], 1e-6f)
        assertEquals(0f, h.red[255], 1e-6f)
    }

    @Test
    fun pureColorComputesSeparateChannelsAndRec709Luma() {
        val pixels = IntArray(10) { argb(200, 0, 0) }
        val h = HistogramCalculator.computeFromArgb(pixels, 5, 2)
        assertEquals(1f, h.red[200], 1e-6f)
        assertEquals(1f, h.green[0], 1e-6f)
        assertEquals(1f, h.blue[0], 1e-6f)
        // Rec. 709 luma: (54 * 200 + 128) >> 8 = 42
        assertEquals(1f, h.luma[42], 1e-6f)
    }

    @Test
    fun extremeClippedSpikesDoNotFlattenMidtones() {
        // 90 clipped black pixels + 10 mid-gray pixels (100, 100, 100)
        val pixels = IntArray(100) { i -> if (i < 90) argb(0, 0, 0) else argb(100, 100, 100) }
        val h = HistogramCalculator.computeFromArgb(pixels, 10, 10)
        // Interior peak is 10 at bin 100, so bin 100 normalizes to 1.0f rather than 0.11f.
        assertEquals(1f, h.red[100], 1e-6f)
        assertEquals(1f, h.green[100], 1e-6f)
        assertEquals(1f, h.blue[100], 1e-6f)
        // Clipped bin 0 clamps to 1.0f.
        assertEquals(1f, h.red[0], 1e-6f)
    }

    @Test
    fun allExtremeImageStillNormalizesToOne() {
        val black = IntArray(9) { argb(0, 0, 0) }
        val hb = HistogramCalculator.computeFromArgb(black, 3, 3)
        assertEquals(1f, hb.red[0], 1e-6f)
        assertEquals(1f, hb.luma[0], 1e-6f)

        val white = IntArray(9) { argb(255, 255, 255) }
        val hw = HistogramCalculator.computeFromArgb(white, 3, 3)
        assertEquals(1f, hw.red[255], 1e-6f)
        assertEquals(1f, hw.luma[255], 1e-6f)
    }

    @Test
    fun cropRestrictsSampledPixels() {
        // Left half is (40, 40, 40), right half is (180, 180, 180)
        val w = 10
        val h = 4
        val pixels = IntArray(w * h) { idx ->
            val x = idx % w
            if (x < 5) argb(40, 40, 40) else argb(180, 180, 180)
        }
        val rightCrop = CropSettings(x = 0.5, y = 0.0, width = 0.5, height = 1.0)
        val hist = HistogramCalculator.computeFromArgb(pixels, w, h, rightCrop)
        assertEquals(0f, hist.red[40], 1e-6f)
        assertEquals(1f, hist.red[180], 1e-6f)
    }
}
