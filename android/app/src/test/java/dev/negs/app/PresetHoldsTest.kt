package dev.negs.app

import dev.negs.app.PresetFixture.catalog
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PresetHoldsTest {
    private fun holds(includes: String) = PresetHolds.of(Json.parseToJsonElement(includes).jsonObject, catalog.presets)

    @Test
    fun aPresetSaysWhatItHolds() {
        val all = holds("""{"film":true,"paper":true,"lab":{"except":[]},"prep":{"except":[]}}""")
        assertEquals("Saves film and paper; Lab; Prep", all.description())
        assertEquals("Prep", presetTag(all, true))
        assertNull(all.keeps())
        val grain = holds("""{"film":false,"paper":false,"lab":{"only":["film_render.grain.amount"]}}""")
        assertEquals("Grain only" to "Saves Grain", grain.summary() to grain.description())
        assertNull(presetTag(grain, false))
        assertEquals("keeps the photo’s film", grain.keeps())
        val border = holds("""{"border":{"enabled":true}}""")
        assertEquals("Border only", border.summary())
        assertNull(presetTag(border, false))
        val without = holds("""{"film":true,"lab":{"except":["film_render.grain.amount"]},"border":{}}""")
        assertEquals("Saves film; Lab without Grain; border", without.description())
        assertEquals("Border", presetTag(without, false))
        assertEquals("keeps the photo’s paper", without.keeps())
    }

    @Test
    fun entriesAreNamedAsTheSheetsRows() {
        val holds = holds("""{"white_balance":{"only":["io.raw_white_balance"]},"scan":{"only":["lab_scan.keys.c","settings.use_cat16"]}}""")
        assertEquals(listOf("Cyan key, Color Management · CAT16 adaptation", "White balance"), holds.names)
    }

    @Test
    fun aPresetThatHoldsEverythingIsTaggedForItsPrep() {
        assertEquals("Prep", presetTag(null, true))
        assertNull(presetTag(null, false))
    }
}
