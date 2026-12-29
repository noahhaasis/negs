package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class RetouchTest {
    @Test
    fun shownAndPhotoRoundTripAcrossCropFlipAndRotation() {
        val crop = CropSettings(x = 0.1, y = 0.15, width = 0.7, height = 0.65, angle = 7.5)
        for (rot in 0..3) {
            for (flip in listOf(false, true)) {
                val (px, py) = RetouchMath.shownToPhoto(0.32, 0.71, crop, rot, flip)
                val (u, v) = RetouchMath.photoToShown(px, py, crop, rot, flip)
                assertTrue("rot=$rot flip=$flip u=$u", abs(u - 0.32) < 1e-6)
                assertTrue("rot=$rot flip=$flip v=$v", abs(v - 0.71) < 1e-6)
            }
        }
    }

    @Test
    fun repairAndDodgeBurnRoundTripJson() {
        val repair = Repair(
            points = listOf(0.4 to 0.2, 0.45 to 0.25),
            radius = 0.012,
            sourceDx = 0.03,
            sourceDy = -0.02,
            lens = true,
        )
        val parsed = Repair.fromJson(repair.toSidecarJson())
        assertNotNull(parsed)
        assertEquals(2, parsed!!.points.size)
        assertEquals(true, parsed.lens)

        val adj = DodgeBurnAdjustment(
            stops = -0.75,
            on = true,
            edges = true,
            shape = DodgeBurnShape.Brush(listOf(BrushStroke(listOf(0.1 to 0.2), 0.05, 0.8))),
        )
        val parsedAdj = DodgeBurnAdjustment.fromJson(adj.toJson())
        assertNotNull(parsedAdj)
        assertEquals(-0.75, parsedAdj!!.stops, 1e-9)
        assertTrue(parsedAdj.edges)
        assertEquals("Dodge", parsedAdj.label)
    }

    @Test
    fun thinPointsPreservesStartAndEnd() {
        val dense = (0..100).map { i -> (i * 0.0005) to 0.5 }
        val thin = RetouchMath.thinPoints(dense, minDist = 0.01)
        assertEquals(dense.first(), thin.first())
        assertEquals(dense.last(), thin.last())
        assertTrue(thin.size < dense.size)
    }

    @Test
    fun presentedBoundsRoundTripsAcrossAspectBorderZoomAndPan() {
        val cases = listOf(
            // Portrait photo in landscape viewport
            Triple(1000.0 to 500.0, 2000.0 to 3000.0, 1.0 to (0.0 to 0.0)),
            // Landscape photo in portrait viewport with border
            Triple(400.0 to 800.0, 3000.0 to 2000.0, 1.0 to (0.0 to 0.0)),
            // Square zoomed & panned
            Triple(800.0 to 800.0, 2000.0 to 2000.0, 2.5 to (45.0 to -30.0)),
        )
        for ((view, photo, transform) in cases) {
            val (vw, vh) = view
            val (pw, ph) = photo
            val (zoom, pan) = transform
            val bounds = PresentedBounds.compute(
                viewW = vw, viewH = vh,
                photoW = pw, photoH = ph,
                borderW = pw + 200.0, borderH = ph + 200.0,
                borderX = 100.0, borderY = 100.0,
                zoom = zoom, panX = pan.first, panY = pan.second,
            )
            val (sx, sy) = bounds.toScreen(0.27, 0.64)
            assertTrue(bounds.contains(sx, sy))
            val (u, v) = bounds.toShown(sx, sy, clamp = false)
            assertTrue("u=$u", abs(u - 0.27) < 1e-4)
            assertTrue("v=$v", abs(v - 0.64) < 1e-4)
            // Corner outside border photo rect is rejected.
            assertTrue(!bounds.contains(bounds.left - 5.0, bounds.top - 5.0))
        }
    }
}
