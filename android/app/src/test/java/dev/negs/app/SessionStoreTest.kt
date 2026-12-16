package dev.negs.app

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class SessionStoreTest {
    @Rule
    @JvmField
    val tempFolder = TemporaryFolder()

    @Test
    fun roundTripPreservesAllFieldsAndWritesAtomically() {
        val dir = tempFolder.newFolder("session")
        val store = SessionStore(dir)

        val params = JsonObject(emptyMap())
            .with("prep.exposure_ev", 0.75.json())
            .with("io.scan_film", true.json())
            .with("film_render.development_time", JsonNull)
            .with("film_render.grain.rms_granularity", listOf(0.01, 0.02, 0.03).json())

        val original = SavedSession(
            photoPath = "/data/user/0/dev.negs.app/files/photo/DSC_6377.dng",
            photoName = "DSC_6377.dng",
            raw = true,
            film = "kodak_tri_x_400",
            paper = "ilford_multigrade_iv",
            params = params,
            crop = CropSettings(
                x = 0.1,
                y = 0.15,
                width = 0.7,
                height = 0.6,
                angle = -3.5,
                aspect = "custom",
                custom = 7.0 to 5.0,
            ),
            rotation = 3,
            flip = true,
            border = BorderSettings(
                enabled = true,
                style = BorderStyle.Keyline,
                export = false,
                instagram = true,
                width = 0.05,
                filmWidth = 0.02,
                line = 0.008,
                color = 0xF2EEE6,
                lineColor = 0x112233,
            ),
            matchEnabled = true,
            matchOffset = -0.35,
        )

        store.save(original)
        assertTrue(File(dir, "session.json").isFile)
        assertFalse(File(dir, "session.json.tmp").exists())

        val restored = store.load()
        assertNotNull(restored)
        assertEquals(original, restored)
    }

    @Test
    fun loadReturnsNullWhenMissingOrCorrupt() {
        val dir = tempFolder.newFolder("corrupt")
        val store = SessionStore(dir)
        assertNull(store.load())

        File(dir, "session.json").writeText("{not valid json")
        assertNull(store.load())

        File(dir, "session.json").writeText("""{"photoPath": ""}""")
        assertNull(store.load())
    }

    @Test
    fun clearDeletesSessionFile() {
        val dir = tempFolder.newFolder("clear")
        val store = SessionStore(dir)
        store.save(
            SavedSession(
                photoPath = "/tmp/a.jpg",
                photoName = "a.jpg",
                raw = false,
                film = "kodak_portra_400",
                paper = "kodak_portra_endura",
                params = JsonObject(emptyMap()),
                crop = CropSettings.Full,
                rotation = 0,
                flip = false,
                border = BorderSettings(),
                matchEnabled = false,
                matchOffset = 0.0,
            ),
        )
        assertNotNull(store.load())
        store.clear()
        assertNull(store.load())
    }

    @Test
    fun unknownBorderStyleAndUnnormalizedRotationRecoverCleanly() {
        val dir = tempFolder.newFolder("fallback")
        val store = SessionStore(dir)
        File(dir, "session.json").writeText(
            """
            {
              "photoPath": "/tmp/test.png",
              "film": "kodak_gold_200",
              "paper": "kodak_portra_endura",
              "params": {},
              "rotation": -1,
              "border": {"enabled": true, "style": "future_style"}
            }
            """.trimIndent(),
        )
        val restored = store.load()
        assertNotNull(restored)
        assertEquals("test.png", restored!!.photoName)
        assertEquals(3, restored.rotation)
        assertEquals(BorderStyle.Solid, restored.border.style)
        assertTrue(restored.border.enabled)
    }
}
