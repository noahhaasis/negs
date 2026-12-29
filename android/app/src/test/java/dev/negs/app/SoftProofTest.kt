package dev.negs.app

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class SoftProofTest {
    @Test
    fun srgbIdentityWithZeroOffsetIsExact() {
        val src = byteArrayOf(
            0, 0, 0, 255.toByte(),
            119, 119, 119, 255.toByte(),
            224.toByte(), 52, 46, 255.toByte(),
            255.toByte(), 255.toByte(), 255.toByte(), 128.toByte(),
        )
        val opts = SoftProof.ProofOptions(
            enabled = true,
            sourceSpace = SoftProof.ProofProfile.Srgb,
            targetProfile = SoftProof.ProofProfile.Srgb,
            intent = SoftProof.ProofIntent.RelativeColorimetric,
            ambient = SoftProof.AmbientPreset.DimStudio,
        )
        val (out, stats) = SoftProof.proofRgba8(src, 2, 2, opts)
        assertArrayEquals(src, out)
        assertEquals(0, stats.outOfGamutCount)
        assertTrue(stats.mae < 1e-6)
        assertTrue(stats.psnr.isInfinite())
    }

    @Test
    fun wideGamutP3RedFlagsOutOfGamutInSrgb() {
        val src = byteArrayOf(
            255.toByte(), 0, 0, 255.toByte(),
            119, 119, 119, 255.toByte(),
        )
        val opts = SoftProof.ProofOptions(
            enabled = true,
            sourceSpace = SoftProof.ProofProfile.DisplayP3,
            targetProfile = SoftProof.ProofProfile.Srgb,
            intent = SoftProof.ProofIntent.RelativeColorimetric,
            showGamutWarning = true,
            ambient = SoftProof.AmbientPreset.DimStudio,
        )
        val (out, stats) = SoftProof.proofRgba8(src, 2, 1, opts)
        assertEquals(1, stats.outOfGamutCount)
        assertEquals(50.0, stats.outOfGamutPct, 1e-6)
        assertEquals(235, out[0].toInt() and 0xFF)
        assertEquals(36, out[1].toInt() and 0xFF)
        assertEquals(178, out[2].toInt() and 0xFF)
        assertEquals(119, out[4].toInt() and 0xFF)
    }

    @Test
    fun mattePaperLiftsBlacksAndWarmsWhite() {
        val src = byteArrayOf(
            0, 0, 0, 255.toByte(),
            255.toByte(), 255.toByte(), 255.toByte(), 255.toByte(),
        )
        val opts = SoftProof.ProofOptions(
            enabled = true,
            sourceSpace = SoftProof.ProofProfile.Srgb,
            targetProfile = SoftProof.ProofProfile.MattePaper,
            ambient = SoftProof.AmbientPreset.DimStudio,
        )
        val (out, stats) = SoftProof.proofRgba8(src, 2, 1, opts)
        assertTrue("expected lifted black", (out[0].toInt() and 0xFF) > 30)
        assertTrue("expected warm white r > b", (out[4].toInt() and 0xFF) > (out[6].toInt() and 0xFF))
        assertTrue(stats.mae > 1.0)
    }

    @Test
    fun deviceOffsetGammaIsMonotonicAndClampsBadValues() {
        val mid = byteArrayOf(119, 119, 119, 255.toByte())
        val (darker, _) = SoftProof.proofRgba8(
            mid, 1, 1,
            SoftProof.ProofOptions(
                enabled = true,
                ambient = SoftProof.AmbientPreset.DimStudio,
                deviceOffset = SoftProof.DeviceViewingOffset(gammaOffset = 0.20),
            ),
        )
        val (brighter, _) = SoftProof.proofRgba8(
            mid, 1, 1,
            SoftProof.ProofOptions(
                enabled = true,
                ambient = SoftProof.AmbientPreset.DimStudio,
                deviceOffset = SoftProof.DeviceViewingOffset(gammaOffset = -0.20),
            ),
        )
        assertTrue((darker[0].toInt() and 0xFF) < 119)
        assertTrue((brighter[0].toInt() and 0xFF) > 119)
        val clamped = SoftProof.DeviceViewingOffset(Double.NaN, 99.0, -9999.0).clamped()
        assertEquals(0.0, clamped.gammaOffset, 1e-9)
        assertEquals(0.06, clamped.blackLift, 1e-9)
        assertEquals(-1500.0, clamped.whiteKelvinShift, 1e-9)
    }

    @Test
    fun calibrationCardIsDeterministicWithExpectedBands() {
        val a = SoftProof.generateCalibrationCardRgba8(160, 100)
        val b = SoftProof.generateCalibrationCardRgba8(160, 100)
        assertArrayEquals(a, b)
        assertEquals(0, a[0].toInt() and 0xFF)
        assertEquals(255, a[155 * 4].toInt() and 0xFF)
        val midIdx = (60 * 160 + 80) * 4
        assertEquals(119, a[midIdx].toInt() and 0xFF)
    }

    @Test
    fun crossPlatformGoldenVectorMatchesRust() {
        val src = byteArrayOf(
            200.toByte(), 90, 40, 255.toByte(),
            20, 180.toByte(), 210.toByte(), 255.toByte(),
            119, 119, 119, 255.toByte(),
        )
        val opts = SoftProof.ProofOptions(
            enabled = true,
            sourceSpace = SoftProof.ProofProfile.DisplayP3,
            targetProfile = SoftProof.ProofProfile.Srgb,
            intent = SoftProof.ProofIntent.RelativeColorimetric,
            ambient = SoftProof.AmbientPreset.Office,
            deviceOffset = SoftProof.DeviceViewingOffset(gammaOffset = 0.05, blackLift = 0.01, whiteKelvinShift = -300.0),
        )
        val (out, stats) = SoftProof.proofRgba8(src, 3, 1, opts)
        val ints = out.map { it.toInt() and 0xFF }
        assertEquals(listOf(200, 91, 45, 255, 86, 180, 205, 255, 120, 119, 116, 255), ints)
        assertEquals(1, stats.outOfGamutCount)
        assertEquals(4.9169, stats.mae, 1e-3)
        assertEquals(4.9143, stats.meanDelta, 1e-3)
    }
}
