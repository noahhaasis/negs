package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PresetApplyTest {
    private fun obj(text: String) = Json.parseToJsonElement(text.trimIndent()).jsonObject

    /** The app's params: decimals as the sliders write them. */
    private val params = obj(
        """
        {"camera": {"exposure_compensation_ev": 0.815, "lens_blur_um": 0},
         "film_render": {"development_time": null, "grain": {"amount": 1, "rms_granularity": [6, 7, 8]}},
         "print_render": {"development_time": null},
         "prep": {"exposure_ev": 0.35, "contrast": 0.2},
         "io": {"scan_film": false}}
        """,
    )

    /** The same as the engine answers it: widened f32s, whole numbers with a fraction, keys in order. */
    private val restated = obj(
        """
        {"camera": {"exposure_compensation_ev": 0.8149999976158142, "lens_blur_um": 0.0},
         "film_render": {"development_time": null, "grain": {"amount": 1.0, "rms_granularity": [6.0, 7.0, 8.0]}},
         "io": {"scan_film": false},
         "prep": {"contrast": 0.20000000298023224, "exposure_ev": 0.3499999940395355},
         "print_render": {"development_time": null}}
        """,
    )

    private val before = EditSnapshot(
        Edit("kodak_portra_400", "kodak_portra_endura", params), CropSettings.Full, 1, false, BorderSettings(),
    )

    private fun answer(params: JsonObject, film: String = before.edit.film, paper: String = before.edit.paper, more: String = "") =
        obj("""{"film": "$film", "paper": "$paper", "params": $params $more}""")

    private fun status(
        film: String? = null, paper: String? = null, includes: String? = "{}", takes: Set<String> = emptySet(), border: BorderSettings? = null,
    ) = PresetStatus.Valid(film, paper, false, "{}", includes?.let(::obj), takes, border = border)

    private val mat = BorderSettings(enabled = true, style = BorderStyle.Keyline, width = 0.05, color = 0x102030)

    @Test
    fun aStandInFilmOrPaperIsNotThePresets() {
        val result = obj(
            """
            {"film": "kodak_gold_200", "paper": "kodak_supra_endura", "params": {"io": {"scan_film": false}}, "prep": true,
             "includes": {"film": false, "paper": false}, "takes": ["prep.contrast"],
             "border": {"enabled": true, "style": "35mm", "color": "#102030"}}
            """,
        )
        val chosen = PresetStatus.Valid.of(result, "{}")
        assertNull(chosen.film)
        assertNull(chosen.paper)
        assertEquals(setOf("prep.contrast"), chosen.takes)
        assertEquals(true, chosen.prep)
        assertEquals(BorderStyle.Strip35, chosen.border?.style)
        assertEquals(0x102030, chosen.border?.color)

        val whole = PresetStatus.Valid.of(
            obj("""{"film": "kodak_gold_200", "paper": "kodak_supra_endura", "params": {"io": {"scan_film": true}}, "includes": null, "border": null, "takes": []}"""),
            "{}",
        )
        assertEquals("kodak_gold_200", whole.film)
        assertEquals("kodak_supra_endura", whole.paper)
        assertEquals(true, whole.scan)
        assertNull(whole.includes)
        assertNull(whole.border)
    }

    @Test
    fun settingsAndBorderAreOneUndoStep() {
        val changed = restated.with("camera.lens_blur_um", 5.json())
        val after = status(border = mat).applied(before, answer(changed, film = "kodak_gold_200"))
        assertEquals("kodak_gold_200", after.edit.film)
        assertEquals(mat, after.border)
        assertEquals(5.json(), after.edit.params.at("camera.lens_blur_um")?.number()?.json())
        // What the preset didn't change keeps its spelling; the turn stays.
        assertEquals(params.at("camera.exposure_compensation_ev"), after.edit.params.at("camera.exposure_compensation_ev"))
        assertEquals(params.at("prep"), after.edit.params.at("prep"))
        assertEquals(1, after.rotation)

        val stack = UndoStack()
        stack.record(before)
        assertEquals(before, stack.undo(after))
        assertEquals(after, stack.redo(before))
        assertEquals(1, stack.undoSize)
    }

    @Test
    fun aBorderAloneLeavesTheEditAsItWas() {
        val after = status(border = mat).applied(before, answer(restated))
        assertEquals(before.edit, after.edit)
        // The render's key is the edit's text: unchanged, nothing develops.
        assertEquals(before.edit.toString(), after.edit.toString())
        assertEquals(mat, after.border)
    }

    @Test
    fun aPresetWithoutABorderKeepsThePhotographs() {
        val bordered = before.copy(border = mat)
        assertEquals(mat, status().applied(bordered, answer(restated)).border)
    }

    private fun shown(status: PresetStatus.Valid, edit: Edit, positive: Boolean = false) = status.shownThrough(edit) { positive }.toString()

    private fun Edit.with(path: String, value: Double) = copy(params = params.with(path, value.json()))

    @Test
    fun aTileFollowsOnlyWhatShowsThroughThePreset() {
        val preset = status(takes = setOf("camera.lens_blur_um", "prep.contrast", "film_render.grain.rms_granularity.1"))
        val edit = before.edit
        val key = shown(preset, edit)
        assertEquals(key, shown(preset, edit.with("camera.lens_blur_um", 9.0)))
        assertEquals(key, shown(preset, edit.with("prep.contrast", 0.5)))
        assertEquals(key, shown(preset, edit.with("film_render.grain.rms_granularity.1", 9.0)))
        assertNotEquals(key, shown(preset, edit.with("film_render.grain.rms_granularity.0", 9.0)))
        assertNotEquals(key, shown(preset, edit.with("camera.exposure_compensation_ev", 1.0)))
        // Its brightness is the photograph's own, also with Prep in the preset.
        assertNotEquals(key, shown(preset, edit.with("prep.exposure_ev", 1.0)))
        assertNotEquals(key, shown(preset, edit.copy(film = "kodak_gold_200")))
        assertNotEquals(key, shown(preset, edit.copy(paper = "kodak_supra_endura")))
    }

    @Test
    fun aTileIgnoresTheStocksThePresetBrings() {
        val preset = status("kodak_gold_200", "kodak_supra_endura")
        // The film's own grain, as a change of film leaves it.
        val edit = Edit("kodak_gold_200", "kodak_supra_endura", params.with("film_render.grain.rms_granularity", JsonNull))
        assertEquals(shown(preset, edit), shown(preset, edit.copy(film = "kodak_portra_400")))
        assertEquals(shown(preset, edit), shown(preset, edit.copy(paper = "kodak_portra_endura")))

        val whole = status("kodak_gold_200", "kodak_supra_endura", includes = null)
        assertEquals(shown(whole, edit), shown(whole, edit.copy(film = "kodak_portra_400", paper = "kodak_portra_endura")))
    }

    @Test
    fun anotherStocksPresetsDontShowOnATileUnlessUnticked() {
        val own = before.edit.copy(film = "kodak_gold_200")
        val other = before.edit
        val preset = status("kodak_gold_200")
        // The preset's film resets the other film's grain and development, so they can't show.
        assertEquals(shown(preset, other), shown(preset, other.with("film_render.grain.rms_granularity.0", 9.0)))
        assertEquals(shown(preset, other), shown(preset, other.with("film_render.development_time", 5.0)))
        // On its own film they stay the photograph's.
        assertNotEquals(shown(preset, own), shown(preset, own.with("film_render.grain.rms_granularity.0", 9.0)))

        val unticked = status("kodak_gold_200", includes = """{"film": true, "lab": {"except": ["film_render.grain.rms_granularity"]}}""")
        assertNotEquals(shown(unticked, other), shown(unticked, other.with("film_render.grain.rms_granularity.0", 9.0)))
    }

    @Test
    fun aFilmWithoutPaperFollowsWhetherTheOldFilmWasASlide() {
        val preset = status("kodak_gold_200")
        assertNotEquals(shown(preset, before.edit, positive = false), shown(preset, before.edit, positive = true))
    }
}
