package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class I18nTest {
    @Test
    fun languagesIncludesCzech() {
        assertTrue(I18n.LANGUAGES.any { it.first == "en" && it.second == "English" })
        assertTrue(I18n.LANGUAGES.any { it.first == "cs" && it.second == "Čeština" })
        assertTrue(I18n.LANGUAGES.any { it.first == "zh-CN" })
    }

    @Test
    fun parseHandlesCommentsEscapesAndCzechDiacritics() {
        val sample = """
            // Komentář s "uvozovkami"
            window.NEGS_I18N.dict = {
              "Open photo": "Otevřít fotografii",
              "Saved “{name}”": "Uloženo „{name}“",
              "Line\nbreak": "Řádek\nzlom",
            };
        """.trimIndent()
        val parsed = I18n.parse(sample)
        assertEquals("Otevřít fotografii", parsed["Open photo"])
        assertEquals("Uloženo „{name}“", parsed["Saved “{name}”"])
        assertEquals("Řádek\nzlom", parsed["Line\nbreak"])
    }
}
