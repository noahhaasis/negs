package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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

    @Test
    fun anyColourSurvivesAPreset() {
        val border = read("""{"enabled":true,"color":"#EDE4D3","lineColor":"#3a7bd5"}""")
        assertEquals(0xEDE4D3, border.color)
        assertEquals(0x3A7BD5, border.lineColor)
        assertEquals("\"#ede4d3\"", border.toPreset()["color"].toString())
        assertEquals("\"#3a7bd5\"", border.toPreset()["lineColor"].toString())
    }

    /** The Custom dialog's field: six digits, the "#" optional. */
    @Test
    fun aTypedColourIsSixHexDigits() {
        assertEquals(0xEDE4D3, BorderSettings.parseHex("#EDE4D3"))
        assertEquals(0x0000FF, BorderSettings.parseHex(" 0000ff "))
        for (text in listOf("", "#", "#fff", "#EDE4D", "#EDE4D30", "#GGGGGG", "-00001", "+00001", "##000000")) {
            assertNull(text, BorderSettings.parseHex(text))
        }
    }
}
