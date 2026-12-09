package dev.negs.app

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ParamsTest {
    @Test
    fun wholeFloatsSerializeAsIntegers() {
        assertEquals("4", 4.0.json().toString())
        assertEquals("1", 1.0f.json().toString())
        assertEquals("0", 0.0.json().toString())
        assertEquals("0", (-0.0).json().toString())
        assertEquals("-3", (-3.0).json().toString())
        assertEquals("2.5", 2.5.json().toString())
        assertEquals("0.01", 0.01.json().toString())
        assertEquals(Long.MAX_VALUE.toString(), Long.MAX_VALUE.json().toString())
        assertEquals("[1,2.5,0]", listOf(1.0, 2.5, -0.0).json().toString())
    }

    @Test
    fun halationBouncesSliderSerializesAsInteger() {
        val snapped = Controls.snap(4.0, 1.0, 5.0, 1.0)
        val params = JsonObject(emptyMap()).with("film_render.halation.halation_n_bounces", snapped.json())
        assertEquals("""{"film_render":{"halation":{"halation_n_bounces":4}}}""", params.toString())
        assertTrue(sameValue(params.at("film_render.halation.halation_n_bounces"), JsonPrimitive(4)))
    }
}
