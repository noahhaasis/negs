package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CropFlipTest {
    private val eps = 1e-9

    @Test
    fun shownAndUnrotatedRoundTripForAllRotationsAndFlipStates() {
        val rect = CropRect(0.1, 0.2, 0.35, 0.45)
        for (flip in listOf(false, true)) {
            for (rot in -4..7) {
                val s = Crop.shown(rect, rot, flip)
                val back = Crop.unrotated(s, rot, flip)
                assertEquals("x flip=$flip rot=$rot", rect.x, back.x, eps)
                assertEquals("y flip=$flip rot=$rot", rect.y, back.y, eps)
                assertEquals("w flip=$flip rot=$rot", rect.width, back.width, eps)
                assertEquals("h flip=$flip rot=$rot", rect.height, back.height, eps)
            }
        }
    }

    @Test
    fun shownMirrorsHorizontallyBeforeRotation() {
        val rect = CropRect(0.1, 0.2, 0.3, 0.4)
        // Flip alone moves [0.1..0.4] -> [0.6..0.9]
        val flipped0 = Crop.shown(rect, rotation = 0, flip = true)
        assertEquals(0.6, flipped0.x, eps)
        assertEquals(0.2, flipped0.y, eps)
        assertEquals(0.3, flipped0.width, eps)
        assertEquals(0.4, flipped0.height, eps)

        // Flip then 90° CW: (x', y', w', h') = (1 - y - h, x, h, w) applied to flipped0
        val flipped1 = Crop.shown(rect, rotation = 1, flip = true)
        assertEquals(0.4, flipped1.x, eps)
        assertEquals(0.6, flipped1.y, eps)
        assertEquals(0.4, flipped1.width, eps)
        assertEquals(0.3, flipped1.height, eps)
    }

    @Test
    fun mapPointMatchesRustFlippedRotatedCwForAll8Orientations() {
        // Mirrors crates/spektrafilm-math/src/image.rs::ImageBuf::flipped_rotated_cw
        // Pixel center (px + 0.5, py + 0.5) on a 3x2 image.
        val w = 3.0
        val h = 2.0
        val full = CropSettings.Full

        fun pixelCenter(px: Int, py: Int) = Pt(px + 0.5, py + 0.5)

        // flip=true, rot=0 (EXIF 2: flip horizontal): (0, 0) -> (2, 0)
        val f0 = Crop.mapPoint(pixelCenter(0, 0), full, rotation = 0, w = w, h = h, editing = false, flip = true)
        assertEquals(2.5, f0.x, eps)
        assertEquals(0.5, f0.y, eps)

        // flip=true, rot=1 (EXIF 7: transverse): (0, 0) -> flip (2, 0) -> 90° CW (1, 2)
        val f1 = Crop.mapPoint(pixelCenter(0, 0), full, rotation = 1, w = w, h = h, editing = false, flip = true)
        assertEquals(1.5, f1.x, eps)
        assertEquals(2.5, f1.y, eps)

        // flip=true, rot=2 (EXIF 4: flip vertical): (0, 0) -> flip (2, 0) -> 180° (0, 1)
        val f2 = Crop.mapPoint(pixelCenter(0, 0), full, rotation = 2, w = w, h = h, editing = false, flip = true)
        assertEquals(0.5, f2.x, eps)
        assertEquals(1.5, f2.y, eps)

        // flip=true, rot=3 (EXIF 5: transpose): (1, 0) -> flip (1, 0) -> 270° CW (0, 1)
        val f3 = Crop.mapPoint(pixelCenter(1, 0), full, rotation = 3, w = w, h = h, editing = false, flip = true)
        assertEquals(0.5, f3.x, eps)
        assertEquals(1.5, f3.y, eps)
    }

    @Test
    fun editingOverlayAlignsWithCroppedOutputAcrossFlipRotationAndStraighten() {
        val w = 400.0
        val h = 200.0
        for (angle in listOf(0.0, 12.5, -8.0)) {
            val crop = CropSettings(x = 0.15, y = 0.2, width = 0.5, height = 0.45, angle = angle)
            // Inverse-straighten a point inside the crop back to source pixels.
            val sampleStraightened = Pt((crop.x + 0.1) * w, (crop.y + 0.15) * h)
            val sampleSource = Crop.turn(sampleStraightened, -angle, Pt(w / 2.0, h / 2.0))

            for (flip in listOf(false, true)) {
                for (rot in 0..3) {
                    val inFull = Crop.mapPoint(sampleSource, crop, rot, w, h, editing = true, flip = flip)
                    val inCropped = Crop.mapPoint(sampleSource, crop, rot, w, h, editing = false, flip = flip)

                    val (pw, ph) = Crop.turnedSize(w, h, rot)
                    val shownNorm = Crop.shown(crop.rect, rot, flip)
                    val shownOriginX = shownNorm.x * pw
                    val shownOriginY = shownNorm.y * ph

                    // The point's offset from the visible crop box origin in editing mode
                    // MUST equal its exact position in the cropped display output.
                    assertEquals("dx angle=$angle flip=$flip rot=$rot", inCropped.x, inFull.x - shownOriginX, 1e-6)
                    assertEquals("dy angle=$angle flip=$flip rot=$rot", inCropped.y, inFull.y - shownOriginY, 1e-6)
                }
            }
        }
    }

    @Test
    fun cropSessionToggleFlipAndDraggingMoveVisibleEdgeConsistently() {
        val initial = CropSettings(x = 0.1, y = 0.2, width = 0.4, height = 0.5)
        val session = CropSession(initial, sourceW = 1000, sourceH = 800, rotation = 0, flip = false)
        assertFalse(session.flip)
        assertEquals(100.0, session.shown.x, eps)

        session.toggleFlip()
        assertTrue(session.flip)
        // Same crop region now sits on the right side of the mirrored photo: [500..900]
        assertEquals(500.0, session.shown.x, eps)
        assertEquals(400.0, session.shown.width, eps)

        // Dragging the visible left edge 100px further left (x: 500 -> 400, w: 400 -> 500)
        // expands the unflipped crop on its right side (x stays 0.1, width grows 0.4 -> 0.5).
        session.shown = CropRect(400.0, 160.0, 500.0, 400.0)
        assertEquals(0.1, session.settings.x, eps)
        assertEquals(0.5, session.settings.width, eps)
        assertEquals(400.0, session.shown.x, eps)
        assertEquals(500.0, session.shown.width, eps)
    }

    @Test
    fun straightenWhileFlippedKeepsUnflippedCropInsideRotatedSource() {
        val session = CropSession(CropSettings.Full, sourceW = 1000, sourceH = 600, rotation = 0, flip = true)
        session.straighten(15.0)
        val s = session.settings
        val unflippedPx = CropRect(s.x * 1000.0, s.y * 600.0, s.width * 1000.0, s.height * 600.0)
        assertTrue(Crop.fits(unflippedPx, s.angle, 1000.0 to 600.0))
    }
}
