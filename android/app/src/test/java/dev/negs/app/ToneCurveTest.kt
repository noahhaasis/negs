package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ToneCurveTest {
    @Test
    fun parsesSpektrafilmNativeRgbTriplesAndStopsArray() {
        val raw = """
            {
              "stops": [-8.0, 8.0],
              "film": [[-7.5, -7.2, -7.0], [0.0, 0.1, 0.2], [7.8, 7.6, 7.4]],
              "paper": [[-1.5, -1.4, -1.3], [0.0, 0.0, 0.0], [1.2, 1.3, 1.4]],
              "rgb": [[0.02, 0.02, 0.03], [0.45, 0.46, 0.44], [0.97, 0.96, 0.95]]
            }
        """.trimIndent()
        val parsed = ToneCurveData.parse(Json.parseToJsonElement(raw).jsonObject)
        assertNotNull(parsed)
        parsed!!
        assertEquals(-8.0, parsed.stopsMin, 1e-9)
        assertEquals(8.0, parsed.stopsMax, 1e-9)
        assertEquals(3, parsed.film.size)
        assertEquals(3, parsed.paper.size)
        assertEquals(3, parsed.rgb.size)
        assertTrue("film mid should be ~0.1, got ${parsed.film[1]}", kotlin.math.abs(parsed.film[1] - 0.1f) < 1e-4f)
        assertTrue("rgb low should be > 0, got ${parsed.rgb[0]}", parsed.rgb[0] > 0.01f)
        assertTrue("rgb high should be > 0.9, got ${parsed.rgb[2]}", parsed.rgb[2] > 0.9f)
    }

    @Test
    fun handlesDirectScanNullPaper() {
        val raw = """{"stops": [-8.0, 8.0], "film": [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]], "paper": null, "rgb": [[0.1, 0.1, 0.1], [0.9, 0.9, 0.9]]}"""
        val parsed = ToneCurveData.parse(Json.parseToJsonElement(raw).jsonObject)!!
        assertEquals(0, parsed.paper.size)
        assertEquals(2, parsed.rgb.size)
    }
}
