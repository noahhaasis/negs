package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ExportOptionsTest {
    @Test
    fun formatAndColorSpaceLookupAndIds() {
        assertEquals(ExportFormat.Jpeg, ExportFormat.of("jpeg"))
        assertEquals(ExportFormat.Heic, ExportFormat.of("heic"))
        assertEquals(ExportFormat.Png, ExportFormat.of("png"))
        assertEquals(ExportFormat.Tiff, ExportFormat.of("tiff"))
        assertEquals(ExportFormat.Jpeg, ExportFormat.of("unknown"))
        assertEquals(ExportFormat.Jpeg, ExportFormat.of(null))

        assertEquals("sRGB", ExportColorSpace.Srgb.id)
        assertEquals("Display P3", ExportColorSpace.DisplayP3.id)
        assertEquals("Adobe RGB (1998)", ExportColorSpace.AdobeRgb.id)

        assertEquals(ExportColorSpace.Srgb, ExportColorSpace.of("sRGB"))
        assertEquals(ExportColorSpace.DisplayP3, ExportColorSpace.of("Display P3"))
        assertEquals(ExportColorSpace.AdobeRgb, ExportColorSpace.of("Adobe RGB (1998)"))
        assertEquals(ExportColorSpace.Srgb, ExportColorSpace.of("invalid"))
    }

    @Test
    fun effectiveBitDepthRespectsFormatRules() {
        assertEquals(8, ExportOptions(format = ExportFormat.Jpeg, bitDepth = 16).effectiveBitDepth())
        assertEquals(10, ExportOptions(format = ExportFormat.Heic, bitDepth = 10).effectiveBitDepth())
        assertEquals(8, ExportOptions(format = ExportFormat.Heic, bitDepth = 16).effectiveBitDepth())
        assertEquals(8, ExportOptions(format = ExportFormat.Png, bitDepth = 8).effectiveBitDepth())
        assertEquals(16, ExportOptions(format = ExportFormat.Png, bitDepth = 16).effectiveBitDepth())
        assertEquals(16, ExportOptions(format = ExportFormat.Tiff, bitDepth = 16).effectiveBitDepth())
        assertEquals(8, ExportOptions(format = ExportFormat.Tiff, bitDepth = 12).effectiveBitDepth())
    }

    @Test
    fun outputDimensionsPreserveAspectAndNeverEnlarge() {
        val full = ExportOptions(longEdgePx = null)
        assertEquals(6000 to 4000, full.outputDimensions(6000, 4000))

        val resize2048 = ExportOptions(longEdgePx = 2048)
        assertEquals(2048 to 1365, resize2048.outputDimensions(6000, 4000))
        assertEquals(1365 to 2048, resize2048.outputDimensions(4000, 6000))
        assertEquals(2048 to 2048, resize2048.outputDimensions(3000, 3000))

        // Never enlarges smaller images.
        assertEquals(1200 to 800, resize2048.outputDimensions(1200, 800))

        // Extreme aspect keeps short edge >= 1.
        assertEquals(100 to 1, ExportOptions(longEdgePx = 100).outputDimensions(10000, 1))
    }

    @Test
    fun fitJsonAndSaveOptionsJsonMatchEngineProtocol() {
        val jpeg = ExportOptions(
            format = ExportFormat.Jpeg,
            jpegQuality = 95,
            bitDepth = 16,
            longEdgePx = null,
            colorSpace = ExportColorSpace.DisplayP3,
            copyMetadata = false,
        )
        assertNull(jpeg.fitJson())
        val jpegSave = jpeg.saveOptionsJson()
        assertEquals(95.0, jpegSave["jpeg_quality"].number())
        assertEquals(false, jpegSave["copy_metadata"].bool())
        assertEquals("Display P3", jpegSave["color_space"].text())
        assertNull(jpegSave["bit_depth"])

        val tiff = ExportOptions(
            format = ExportFormat.Tiff,
            bitDepth = 16,
            longEdgePx = 2048,
            colorSpace = ExportColorSpace.AdobeRgb,
            copyMetadata = true,
        )
        assertEquals("""{"long_edge":2048}""", tiff.fitJson().toString())
        val tiffSave = tiff.saveOptionsJson()
        assertEquals(16.0, tiffSave["bit_depth"].number())
        assertEquals("Adobe RGB (1998)", tiffSave["color_space"].text())
        assertEquals(true, tiffSave["copy_metadata"].bool())

        val heic = ExportOptions(
            format = ExportFormat.Heic,
            jpegQuality = 90,
            bitDepth = 10,
            heicLossless = true,
            colorSpace = ExportColorSpace.DisplayP3,
        )
        val heicSave = heic.saveOptionsJson()
        assertEquals(10.0, heicSave["bit_depth"].number())
        assertEquals(true, heicSave["heic_lossless"].bool())
        assertEquals("Display P3", heicSave["color_space"].text())
    }

    @Test
    fun exportProgressFractionHandlesZeroAndClamping() {
        assertNull(ExportProgress("decode", 0, 0).fraction)
        assertEquals(0.25f, ExportProgress("render", 2, 8).fraction!!, 1e-6f)
        assertEquals(1.0f, ExportProgress("render", 10, 8).fraction!!, 1e-6f)
    }
}
