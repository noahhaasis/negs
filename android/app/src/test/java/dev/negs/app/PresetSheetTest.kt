package dev.negs.app

import dev.negs.app.PresetFixture.catalog
import dev.negs.app.PresetFixture.edit
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.ObjectInputStream
import java.io.ObjectOutputStream

class PresetSheetTest {
    private val edited = edit(
        "camera.lens_blur_um" to 4.0.json(), "enlarger.print_exposure" to 1.2.json(),
        "io.raw_white_balance.mode" to "custom".json(), "io.raw_white_balance.temperature" to 5200.0.json(),
        "io.raw_white_balance.tint" to 1.02.json(), "io.output_cctf_encoding" to false.json(), "prep.exposure_ev" to 0.5.json(),
    )

    private fun sheet(edit: Edit = edited, border: BorderSettings = BorderSettings(), remembered: List<String>? = null) =
        PresetSheet.open("Portra 400", edit, border, catalog, remembered)

    private fun json(text: String): JsonElement = Json.parseToJsonElement(text)

    @Test
    fun theFirstSheetTicksAllButPrepAndBorderAndStartsClosed() {
        val sheet = sheet()
        assertEquals(PresetSection.entries.toList(), sheet.groups.map { it.section })
        for (group in sheet.groups) {
            val off = group.section == PresetSection.Prep || group.section == PresetSection.Border
            assertEquals(group.section.name, if (off) PresetTick.Off else PresetTick.On, group.tick)
            assertFalse(group.open)
        }
        assertEquals("Kodak Portra 400 on Kodak Professional Portra Endura", sheet.group(PresetSection.Film).value())
        assertEquals("2 changed", sheet.group(PresetSection.Lab).value())
        assertEquals("at default", sheet.group(PresetSection.Vignette).value())
        assertEquals("nothing set", sheet.group(PresetSection.Prep).value())
        assertEquals("no border", sheet.group(PresetSection.Border).value())
        assertFalse(sheet.group(PresetSection.Scan).canOpen)
        assertEquals("Custom, 5200 K, 1.02", sheet.group(PresetSection.WhiteBalance).rows.single().value)
        assertEquals(
            json("""{"film":true,"paper":true,"lab":{"except":[]},"scan":{"except":[]},"white_balance":{"except":[]},"vignette":{"except":[]}}"""),
            sheet.selection(),
        )
        assertNull(sheet.exportRequest()["border"])
    }

    @Test
    fun ticksMakeADashAndADashTurnsEverythingOn() {
        var sheet = sheet().toggleRow(PresetSection.Lab, 0)
        assertEquals(PresetTick.Mixed, sheet.group(PresetSection.Lab).tick)
        assertEquals("1 of 2 changed", sheet.group(PresetSection.Lab).value())
        assertEquals(json("""{"except":["camera.lens_blur_um"]}"""), sheet.selection()["lab"])
        sheet = sheet.toggleRest(PresetSection.Lab)
        assertEquals(json("""{"only":["enlarger.print_exposure"]}"""), sheet.selection()["lab"])
        sheet = sheet.toggle(PresetSection.Lab)
        assertEquals(PresetTick.On, sheet.group(PresetSection.Lab).tick)
        sheet = sheet.toggle(PresetSection.Lab)
        assertEquals(PresetTick.Off, sheet.group(PresetSection.Lab).tick)
        assertNull(sheet.selection()["lab"])
        // Nothing changed: the tick is "everything else" alone.
        sheet = sheet.setAll(false)
        assertFalse(sheet.canSave)
        sheet = sheet.toggle(PresetSection.Vignette)
        assertTrue(sheet.canSave)
        assertEquals(json("""{"film":false,"paper":false,"vignette":{"except":[]}}"""), sheet.selection())
        // A dimmed group can't be ticked.
        sheet = sheet.toggle(PresetSection.Border)
        assertEquals(PresetTick.Off, sheet.group(PresetSection.Border).tick)
        assertEquals(PresetTick.On, sheet.setAll(true).group(PresetSection.Film).tick)
        assertEquals(PresetTick.Off, sheet.setAll(true).group(PresetSection.Prep).tick)
        assertEquals(PresetTick.Mixed, sheet().toggleRow(PresetSection.Film, 0).group(PresetSection.Film).tick)
    }

    @Test
    fun onlyAGroupWithRowsOpens() {
        val sheet = sheet().setOpen(PresetSection.Lab, true).setOpen(PresetSection.Vignette, true)
        assertTrue(sheet.group(PresetSection.Lab).open)
        assertFalse(sheet.group(PresetSection.Vignette).open)
        assertFalse(sheet.setOpen(PresetSection.Lab, false).group(PresetSection.Lab).open)
    }

    @Test
    fun groupsAreRememberedWithSingleTicksStartingOn() {
        val both = edit("camera.lens_blur_um" to 4.0.json(), "prep.highlights" to (-20.0).json())
        val bordered = BorderSettings(enabled = true)
        var first = sheet(both, bordered)
        assertEquals("Solid, white, 3%", first.group(PresetSection.Border).value())
        first = first.setAll(false).toggle(PresetSection.Lab).toggleRow(PresetSection.Lab, 0)
            .toggle(PresetSection.Prep).toggle(PresetSection.Border)
        // The lab's one row is off, "everything else" still on: it counts.
        val remembered = first.remembered()
        assertEquals(listOf("lab", "prep", "border"), remembered)
        assertEquals("\"white\"", first.exportRequest()["border"]!!.jsonObject["style"].toString())
        val saved = PresetSheet.decodeGroups(PresetSheet.encodeGroups(remembered))
        assertEquals(remembered, saved)
        assertNull(PresetSheet.decodeGroups(null))
        val next = sheet(both, bordered, saved)
        for (group in next.groups) {
            val on = group.section.id in remembered
            assertEquals(group.section.name, if (on) PresetTick.On else PresetTick.Off, group.tick)
        }
        // Dimmed on another photograph, Prep and Border keep their tick.
        val plain = sheet(remembered = saved)
        assertEquals(listOf("lab", "prep", "border"), plain.remembered())
        assertNull(plain.exportRequest()["border"])
        assertNull(plain.selection()["prep"])
    }

    @Test
    fun aNegativeOffersNothingOfItsFrame() {
        val negative = edited.copy(
            params = edited.params.with("workflow.route", "input > convert-film > print > scan".json()).with("prep.highlights", (-20.0).json()),
        )
        val sheet = sheet(negative, BorderSettings(enabled = true))
        assertEquals("not on a negative", sheet.group(PresetSection.Prep).value())
        assertFalse(sheet.group(PresetSection.Prep).canOpen)
        assertEquals(listOf("Lens blur (µm)"), sheet.group(PresetSection.Lab).rows.map { it.title })
        assertTrue(sheet.group(PresetSection.WhiteBalance).rows.isEmpty())
        assertEquals(PresetTick.Off, sheet.group(PresetSection.Border).tick)
        assertNull(sheet.group(PresetSection.Border).dimmed)
    }

    @Test
    fun thePaperRowSaysWhatTheFilmIsShownOn() {
        fun paper(edit: Edit) = sheet(edit).group(PresetSection.Film).rows[1].value
        assertEquals("not printed", paper(edit("kodak_ektachrome_100", "kodak_portra_endura", "io.scan_film" to true.json())))
        val scanner = edit("lab_scan.active" to true.json(), "lab_scan.scanner" to "noritsu".json())
        assertEquals("Noritsu", paper(scanner))
        assertEquals("Kodak Portra 400 on Noritsu", sheet(scanner).group(PresetSection.Film).value())
    }

    @Test
    fun savesTheCopyTakenWhenItOpened() {
        val sheet = sheet(border = BorderSettings(enabled = true, style = BorderStyle.Keyline)).toggle(PresetSection.Border)
        val request = sheet.exportRequest()
        assertEquals("\"kodak_portra_400\"", request["film"].toString())
        assertEquals("\"kodak_portra_endura\"", request["paper"].toString())
        assertEquals(edited.params, request["params"])
        assertEquals(BorderSettings(enabled = true, style = BorderStyle.Keyline).toPreset(), request["border"])
    }

    @Test
    fun survivesBeingSaved() {
        val sheet = sheet(border = BorderSettings(enabled = true)).rename("Darkroom").setOpen(PresetSection.Lab, true)
            .toggleRow(PresetSection.Lab, 1).copy(error = "taken")
        val bytes = serialized(sheet)
        val restored = ObjectInputStream(ByteArrayInputStream(bytes)).use { it.readObject() } as PresetSheet
        assertEquals(sheet, restored)
        assertEquals(sheet.exportRequest(), restored.exportRequest())
        assertNull(restored.rename("Other").error)
    }

    @Test
    fun isSmallEnoughForSavedState() {
        // Every number and switch off its default. Android gives all an
        // activity saves about 1 MB.
        fun changed(value: JsonElement): JsonElement = when {
            value is JsonObject -> JsonObject(value.mapValues { changed(it.value) })
            value is JsonArray -> JsonArray(value.map { changed(it) })
            value.bool() != null -> (!value.bool()!!).json()
            value.number() != null -> (value.number()!! + 1).json()
            else -> value
        }
        val heavy = edited.copy(params = changed(catalog.defaults) as JsonObject)
        val sheet = sheet(heavy, BorderSettings(enabled = true))
        val size = serialized(sheet).size
        println("heavy sheet: $size bytes, ${sheet.groups.sumOf { it.rows.size }} rows")
        assertTrue("$size bytes", size < 64 * 1024)
    }

    private fun serialized(sheet: PresetSheet) =
        ByteArrayOutputStream().also { out -> ObjectOutputStream(out).use { it.writeObject(sheet) } }.toByteArray()
}
