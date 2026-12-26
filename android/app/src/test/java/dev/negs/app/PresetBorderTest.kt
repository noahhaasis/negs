package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Test

class PresetBorderTest {
    private fun read(json: String) = BorderSettings.fromPreset(Json.parseToJsonElement(json).jsonObject)

    @Test
    fun everyStyleGoesBothWays() {
        for (style in BorderStyle.entries) {
            val border = BorderSettings(
                enabled = true, style = style, export = false, instagram = true, width = 0.05, filmWidth = 0.02,
                line = 0.008, color = 0xF2EEE6, lineColor = 0x000112,
            )
            val written = border.toPreset()
            assertEquals(border, BorderSettings.fromPreset(written))
            assertEquals("\"${style.id}\"", written["style"].toString())
            assertEquals("\"#f2eee6\"", written["color"].toString())
            assertEquals("\"#000112\"", written["lineColor"].toString())
        }
        assertEquals(
            listOf("white", "film", "keyline", "35mm"),
            BorderStyle.entries.map { it.id },
        )
    }

    @Test
    fun theWebsSolidIsThePlainMat() {
        assertEquals(BorderStyle.Solid, read("""{"enabled":true,"style":"solid"}""").style)
        assertEquals(BorderStyle.Solid, read("""{"enabled":true,"style":"white"}""").style)
        assertEquals("\"white\"", read("""{"enabled":true,"style":"solid"}""").toPreset()["style"].toString())
    }
}
