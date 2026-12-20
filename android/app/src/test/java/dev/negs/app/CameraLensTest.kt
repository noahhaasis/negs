package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CameraLensTest {

    private fun rearDesc(
        id: String,
        parentLogicalId: String? = null,
        focalMm: Float,
        sensorW: Float,
        sensorH: Float,
        aperture: Float,
        raw: Boolean = true,
        rawW: Int = 4080,
        rawH: Int = 3060,
        jpgW: Int = 4080,
        jpgH: Int = 3060,
        directlyOpenable: Boolean = true,
        isLogical: Boolean = false,
        physicalIds: List<String> = emptyList(),
        minZoom: Float = 1f,
        maxZoom: Float = 1f,
    ) = RawLensDescriptor(
        cameraId = id,
        parentLogicalId = parentLogicalId,
        facing = LensFacing.Back,
        isLogicalMultiCamera = isLogical,
        physicalIds = physicalIds,
        focalLengthMm = focalMm,
        sensorWidthMm = sensorW,
        sensorHeightMm = sensorH,
        aperture = aperture,
        supportsRaw = raw,
        maxRawWidth = if (raw) rawW else 0,
        maxRawHeight = if (raw) rawH else 0,
        maxJpegWidth = jpgW,
        maxJpegHeight = jpgH,
        directlyOpenable = directlyOpenable,
        minZoomRatio = minZoom,
        maxZoomRatio = maxZoom,
    )

    @Test
    fun oppoFindX9UltraQuadCameraDiscoveryAndSorting() {
        // Logical wrapper "0" exposing 4 physical rear sensors:
        // - UW (~15mm eq, f/2.0)
        // - Main (~23mm eq, f/1.6)
        // - 3x Tele (~70mm eq, f/2.4)
        // - 6x Periscope (~135mm eq, f/2.8)
        val descriptors = listOf(
            rearDesc(
                id = "0",
                focalMm = 6.7f,
                sensorW = 10.2f,
                sensorH = 7.65f,
                aperture = 1.6f,
                isLogical = true,
                physicalIds = listOf("2", "3", "4", "5"),
                minZoom = 0.6f,
                maxZoom = 120f,
            ),
            rearDesc("2", parentLogicalId = "0", focalMm = 2.6f, sensorW = 6.4f, sensorH = 4.8f, aperture = 2.0f, directlyOpenable = false),
            rearDesc("3", parentLogicalId = "0", focalMm = 6.7f, sensorW = 10.2f, sensorH = 7.65f, aperture = 1.6f, directlyOpenable = false),
            rearDesc("4", parentLogicalId = "0", focalMm = 14.2f, sensorW = 7.2f, sensorH = 5.4f, aperture = 2.4f, directlyOpenable = false),
            rearDesc("5", parentLogicalId = "0", focalMm = 20.5f, sensorW = 5.2f, sensorH = 3.9f, aperture = 2.8f, directlyOpenable = false),
            RawLensDescriptor(
                cameraId = "1",
                facing = LensFacing.Front,
                focalLengthMm = 3.2f,
                sensorWidthMm = 4.8f,
                sensorHeightMm = 3.6f,
                aperture = 2.4f,
                supportsRaw = true,
                maxRawWidth = 4000,
                maxRawHeight = 3000,
                maxJpegWidth = 4000,
                maxJpegHeight = 3000,
            ),
        )

        val catalog = CameraLensDiscovery.buildCatalog(descriptors)
        assertEquals(4, catalog.backLenses.size)
        assertEquals(1, catalog.frontLenses.size)
        assertEquals(1, catalog.defaultBackIndex)

        val labels = catalog.backLenses.map { it.zoomLabel }
        assertEquals("0.6×", labels[0])
        assertEquals("1×", labels[1])
        assertEquals("3×", labels[2])
        assertEquals("6×", labels[3])

        // All 4 lenses are sub-cameras not directly openable -> LogicalPhysicalStream via "0"
        catalog.backLenses.forEach { lens ->
            assertEquals(LensOpenMode.LogicalPhysicalStream, lens.openMode)
            assertEquals("0", lens.openCameraId)
            assertNotNull(lens.physicalCameraId)
            assertEquals("0", lens.fallbackLogicalId)
            assertNotNull(lens.fallbackZoomRatio)
            assertTrue(lens.supportsRaw)
        }
    }

    @Test
    fun deduplicatesStandaloneAndLogicalPhysicalPreferringRawAndDirect() {
        val descriptors = listOf(
            rearDesc(
                id = "0",
                focalMm = 6.7f,
                sensorW = 10.2f,
                sensorH = 7.65f,
                aperture = 1.6f,
                isLogical = true,
                physicalIds = listOf("2", "3"),
                minZoom = 0.6f,
                maxZoom = 30f,
            ),
            // Standalone direct UW with RAW
            rearDesc("2", parentLogicalId = null, focalMm = 2.6f, sensorW = 6.4f, sensorH = 4.8f, aperture = 2.0f, raw = true, directlyOpenable = true),
            // Duplicate logical sub-camera entry without RAW
            rearDesc("2", parentLogicalId = "0", focalMm = 2.6f, sensorW = 6.4f, sensorH = 4.8f, aperture = 2.0f, raw = false, directlyOpenable = false),
            // Standalone direct Main with RAW
            rearDesc("3", parentLogicalId = null, focalMm = 6.7f, sensorW = 10.2f, sensorH = 7.65f, aperture = 1.6f, raw = true, directlyOpenable = true),
            // Duplicate logical sub-camera entry with RAW
            rearDesc("3", parentLogicalId = "0", focalMm = 6.7f, sensorW = 10.2f, sensorH = 7.65f, aperture = 1.6f, raw = true, directlyOpenable = false),
        )

        val catalog = CameraLensDiscovery.buildCatalog(descriptors)
        assertEquals(2, catalog.backLenses.size)
        val uw = catalog.backLenses[0]
        assertEquals(LensOpenMode.DirectPhysical, uw.openMode)
        assertEquals("2", uw.openCameraId)
        assertTrue(uw.supportsRaw)
        assertEquals("0", uw.fallbackLogicalId)
        assertEquals("2", uw.fallbackPhysicalId)
    }

    @Test
    fun keepsJpegOnlyAuxiliaryLensWithRawFlagFalse() {
        val descriptors = listOf(
            rearDesc("0", focalMm = 6.7f, sensorW = 10.2f, sensorH = 7.65f, aperture = 1.6f, raw = true),
            rearDesc("4", focalMm = 18.0f, sensorW = 5.4f, sensorH = 4.05f, aperture = 3.0f, raw = false, jpgW = 4000, jpgH = 3000),
        )
        val catalog = CameraLensDiscovery.buildCatalog(descriptors)
        assertEquals(2, catalog.backLenses.size)
        assertTrue(catalog.backLenses[0].supportsRaw)
        assertFalse(catalog.backLenses[1].supportsRaw)
        assertEquals(0, catalog.backLenses[1].rawWidth)
        assertNull(catalog.backLenses[1].fallbackLogicalId)
    }

    @Test
    fun zoomLabelFormatting() {
        assertEquals("0.5×", CameraLensDiscovery.formatZoomLabel(0.52f))
        assertEquals("0.6×", CameraLensDiscovery.formatZoomLabel(0.61f))
        assertEquals("1×", CameraLensDiscovery.formatZoomLabel(0.98f))
        assertEquals("1×", CameraLensDiscovery.formatZoomLabel(1.03f))
        assertEquals("1.5×", CameraLensDiscovery.formatZoomLabel(1.52f))
        assertEquals("3×", CameraLensDiscovery.formatZoomLabel(2.96f))
        assertEquals("6×", CameraLensDiscovery.formatZoomLabel(5.94f))
        assertEquals("10×", CameraLensDiscovery.formatZoomLabel(10.01f))
    }

    @Test
    fun filtersOutInvalidDepthAndZeroFocalCameras() {
        val descriptors = listOf(
            rearDesc("0", focalMm = 6.7f, sensorW = 10.2f, sensorH = 7.65f, aperture = 1.6f),
            rearDesc("depth", focalMm = 0f, sensorW = 3.2f, sensorH = 2.4f, aperture = 2.0f),
            rearDesc("tiny", focalMm = 2f, sensorW = 0f, sensorH = 0f, aperture = 2.0f),
            rearDesc("nojpg", focalMm = 5f, sensorW = 6f, sensorH = 4.5f, aperture = 2.0f, jpgW = 0, jpgH = 0),
        )
        val catalog = CameraLensDiscovery.buildCatalog(descriptors)
        assertEquals(1, catalog.backLenses.size)
        assertEquals("0", catalog.backLenses[0].openCameraId)
    }
}
