package dev.negs.app

import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import kotlin.io.path.createTempDirectory

class SidecarTest {
    @Test
    fun roundTripsUnknownKeysAndRefusesNewerSchema() {
        val dir = createTempDirectory("negs-sidecar").toFile()
        try {
            val photo = File(dir, "IMG_0001.DNG").apply { writeBytes(byteArrayOf(1, 2, 3)) }
            val edits = buildJsonObject {
                put("film", JsonPrimitive("kodak_portra_400"))
                put("paper", JsonPrimitive("kodak_portra_endura"))
                put("futureKey", JsonPrimitive("keep-me"))
            }
            val sc = Sidecar(
                variants = listOf(SidecarVariant("abcd1234", rating = 4, flag = PhotoFlag.Pick, edits = edits)),
                extra = mapOf("vendorNote" to JsonPrimitive("preserved")),
            )
            Sidecar.write(photo, sc)
            val back = Sidecar.read(photo)!!
            assertEquals(4, back.primary.rating)
            assertEquals(PhotoFlag.Pick, back.primary.flag)
            assertEquals("preserved", back.extra["vendorNote"].text())
            assertEquals("keep-me", back.primary.edits!!["futureKey"].text())

            // Newer schema must fail loudly and never be overwritten.
            Sidecar.sidecarFile(photo).writeText("""{"negs": 99, "variants": []}""")
            var refused = false
            try {
                Sidecar.read(photo)
            } catch (e: IllegalStateException) {
                refused = e.message.orEmpty().contains("newer")
            }
            assertTrue(refused)

            // Deleting empty primary removes the sidecar.
            val clean = File(dir, "IMG_0002.JPG").apply { writeBytes(byteArrayOf(1)) }
            Sidecar.write(clean, Sidecar(variants = listOf(SidecarVariant("11112222"))))
            assertFalse(Sidecar.sidecarFile(clean).exists())

            // Full edits (crop, border, brightnessMatch) + extra virtual copy survive round-trip.
            val fullPhoto = File(dir, "IMG_0003.DNG").apply { writeBytes(byteArrayOf(4, 5, 6)) }
            val encoded = Sidecar.encodeEdits(
                edit = Edit("kodak_portra_400", "kodak_portra_endura", buildJsonObject { put("prep", buildJsonObject { put("exposure_ev", JsonPrimitive(0.5)) }) }),
                crop = CropSettings(0.1, 0.2, 0.7, 0.6, angle = 2.5, aspect = "custom", custom = 4.0 to 5.0),
                rotation = 1,
                flip = true,
                border = BorderSettings(enabled = true, style = BorderStyle.Keyline, width = 0.05, line = 0.006, color = 0xF2EEE6, lineColor = 0x111111),
                brightnessMatch = Editor.Match(ev = 0.25, inputs = "ok", limited = true),
            )
            val multi = Sidecar(
                variants = listOf(
                    SidecarVariant("aaaa1111", rating = 5, flag = PhotoFlag.Pick, edits = encoded),
                    SidecarVariant("bbbb2222", rating = 2, flag = PhotoFlag.Reject, edits = null),
                ),
            )
            Sidecar.write(fullPhoto, multi)
            val restored = Sidecar.read(fullPhoto)!!
            assertEquals(2, restored.variants.size)
            assertEquals("bbbb2222", restored.variants[1].id)
            assertEquals(2, restored.variants[1].rating)
            val rEd = restored.primary.edits!!
            val rCrop = Sidecar.decodeCrop(rEd["crop"] as? kotlinx.serialization.json.JsonObject)
            assertEquals(0.1, rCrop.x, 1e-6)
            assertEquals(2.5, rCrop.angle, 1e-6)
            assertEquals("custom", rCrop.aspect)
            val rBorder = Sidecar.decodeBorder(rEd["border"] as? kotlinx.serialization.json.JsonObject)
            assertTrue(rBorder.enabled)
            assertEquals(BorderStyle.Keyline, rBorder.style)
            assertEquals(0xF2EEE6, rBorder.color)
            val rMatch = Sidecar.decodeBrightnessMatch(rEd["brightnessMatch"] as? kotlinx.serialization.json.JsonObject)!!
            assertEquals(0.25, rMatch.ev!!, 1e-6)
            assertTrue(rMatch.limited)
        } finally {
            dir.deleteRecursively()
        }
    }
}
