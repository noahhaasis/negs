package dev.negs.app

import dev.negs.app.PresetFixture.applied
import dev.negs.app.PresetFixture.catalog
import dev.negs.app.PresetFixture.edit
import dev.negs.app.PresetFixture.saves
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PresetEditsTest {
    private fun rows(edit: Edit) = presetEdits(edit, catalog).map { Triple(it.group, it.title, it.value) }

    private val controls = (Controls.PREP + Controls.LAB + Controls.OUTPUT).flatMap { s -> s.controls + s.groups.flatMap { it.controls } }
    private val enables = (Controls.PREP + Controls.LAB + Controls.OUTPUT).flatMap { s -> s.groups.mapNotNull { it.enable } }
    private val carried = catalog.presets.groups.values.flatten()

    private fun under(path: String, prefix: String) = path == prefix || path.startsWith("$prefix.")
    private fun grouped(path: String) = carried.any { under(path, it) || under(it, path) }

    @Test
    fun everyControlHasAGroupOrIsNeverOffered() {
        for (control in controls) {
            val path = control.paramsPath
            if (path == null) {
                // Never offered, or the sheet's Border group: a new kind of
                // control without a path needs a decision here.
                assertTrue(
                    control.label,
                    control is BorderControl || control is LensSwitch || control is MatchSwitch || control is ExposureOffset ||
                        control is MatchNote || control is Action,
                )
            } else {
                assertTrue("$path has no preset group (regenerate the fixture?)", grouped(path))
            }
        }
        for (path in enables) assertTrue(path, grouped(path))
    }

    /** A value [value] isn't. */
    private fun other(value: JsonElement?): JsonElement = when {
        value is JsonArray -> JsonArray(value.map(::other))
        value.bool() != null -> (!value.bool()!!).json()
        value.number() != null -> (value.number()!! + 1).json()
        value.text() != null -> "changed".json()
        else -> 0.5.json()
    }

    private fun changedEdit(path: String): Edit {
        val current = catalog.defaults.at(path)
        // Grain arrays are null until set; give them lanes.
        val value = if (path.startsWith("film_render.grain.") && current == null) listOf(1.0, 2.0, 3.0).json() else other(current)
        return edit(path to value)
    }

    @Test
    fun everyControlShowsItsRowOnceChanged() {
        for (control in controls) {
            // The scanner is chosen with the paper: the sheet's Paper row.
            val path = control.paramsPath?.takeUnless { it in catalog.presets.groups["paper"].orEmpty() } ?: continue
            var changed = changedEdit(path)
            // The scanner's settings count while one is on.
            if (path.startsWith("lab_scan.")) changed = changed.copy(params = changed.params.with("lab_scan.active", true.json()))
            if (path.startsWith("vignette.")) changed = changed.copy(params = changed.params.with("vignette.amount", 20.0.json()))
            val entries = presetEdits(changed, catalog).map { it.entry }
            assertTrue("$path gives no row: $entries", entries.any { under(path, it) })
        }
    }

    /**
     * As the web's test of the same name (preset-edits.test.mjs): a row exactly
     * when the file saved with everything ticked changes. The fixture has what
     * the engine saves (preset-fixture.py).
     */
    @Test
    fun everySettingAPresetSavesHasARow() {
        val unseen = mutableListOf<String>()
        val nothing = mutableListOf<String>()
        var checked = 0
        for (photograph in saves["photographs"]!!.jsonArray.map { it.jsonObject }) {
            val base = photograph["base"]!!.jsonObject.toList().toTypedArray()
            val start = edit(photograph["film"].text()!!, photograph["paper"].text()!!, *base)
            val unsaved = photograph["unsaved"]!!.jsonArray.map { it.text()!! }.toSet()
            for ((name, change) in saves["changes"]!!.jsonObject + photograph["own"]!!.jsonObject) {
                val (path, value) = change.jsonArray
                val changed = start.copy(params = start.params.with(path.text()!!, value))
                // "… as the film's" names a setting given its stock's own value.
                val setting = name.substringBefore(" as ")
                // The sheet's rows, which have no Prep on a negative.
                val listed = PresetSheet.open("", changed, BorderSettings(), catalog, null).groups.flatMap { it.rows }
                    .any { it.entry.isNotEmpty() && (under(setting, it.entry) || under(it.entry, setting)) }
                val what = "$name on ${start.film} with ${photograph["base"]}"
                if (name !in unsaved && !listed) unseen += what
                if (name in unsaved && listed) nothing += what
                checked++
            }
        }
        assertEquals("saved without a row", emptyList<String>(), unseen)
        assertEquals("a row that saves nothing", emptyList<String>(), nothing)
        assertTrue("$checked changes", checked > 800)
    }

    @Test
    fun labScannerSettingsDontCountWhileTheScannerIsOff() {
        val settings = arrayOf(
            "lab_scan.keys.c" to 2.0.json(), "lab_scan.contrast" to 1.0.json(),
            "lab_scan.auto" to "color".json(), "lab_scan.tuning.gamma" to 1.3.json(),
        )
        assertEquals(emptyList<PresetEdit>(), presetEdits(edit(*settings), catalog))
        assertEquals(4, presetEdits(edit(*settings, "lab_scan.active" to true.json()), catalog).size)
    }

    @Test
    fun theColourTuningsDontCountOnABlackAndWhiteFilm() {
        val settings = arrayOf(
            "lab_scan.active" to true.json(), "lab_scan.tuning.saturation" to 1.5.json(),
            "lab_scan.tuning.shadow_tint" to listOf(0.1, 0.0, -0.1).json(), "lab_scan.tuning.gamma" to 1.3.json(),
        )
        fun entries(edit: Edit) = presetEdits(edit, catalog).map { it.entry }
        assertEquals(listOf("lab_scan.tuning.gamma"), entries(edit("ilford_hp5_plus", "ilford_mgrc_deluxe_grade2", *settings)))
        assertEquals(3, entries(edit(*settings)).size)
    }

    @Test
    fun theVignetteIsJudgedAsTheEngineJudgesItInF32() {
        fun entries(amount: Double) =
            presetEdits(edit("vignette.amount" to amount.json(), "vignette.midpoint" to 10.0.json()), catalog).map { it.entry }
        assertEquals(emptyList<String>(), entries(5e-7))
        // An f32 1e-6 written out in f64 is under 1e-6 there, and still renders.
        for (amount in listOf(1e-6f.toDouble(), 1e-6)) {
            assertEquals(listOf("vignette.amount", "vignette.midpoint"), entries(amount))
        }
    }

    @Test
    fun nothingChanged() {
        assertEquals(emptyList<PresetEdit>(), presetEdits(edit(), catalog))
    }

    @Test
    fun aStocksOwnValuesAreNoChange() {
        assertEquals(emptyList<PresetEdit>(), presetEdits(applied("kodak_portra_400", "kodak_portra_endura"), catalog))
        // B&W, with the development time written out.
        assertEquals(emptyList<PresetEdit>(), presetEdits(applied("ilford_hp5_plus", "ilford_mgrc_deluxe_grade2"), catalog))
        // A paper's own development time too.
        val times = listOf("film_render" to "ilford_hp5_plus", "print_render" to "kodak_2302").map { (side, stock) ->
            "$side.development_time" to catalog.stock(stock)!!.json.at("default_development_time")!!
        }.toTypedArray()
        assertEquals(emptyList<PresetEdit>(), presetEdits(edit("ilford_hp5_plus", "kodak_2302", *times), catalog))
    }

    @Test
    fun manyChangesInTheInspectorsOrder() {
        val changed = edit(
            "vignette.amount" to (-20.0).json(), "vignette.midpoint" to 40.0.json(),
            "prep.highlights" to (-20.0).json(), "prep.exposure_ev" to 0.5.json(),
            "camera.lens_blur_um" to 4.0.json(), "camera.exposure_compensation_ev" to 0.3.json(),
            "film_render.grain.active" to false.json(), "film_render.grain.amount" to 0.5.json(),
            "film_render.halation.halation_amount" to 1.25.json(),
            "enlarger.print_exposure" to 1.2.json(),
            "io.raw_white_balance.mode" to "custom".json(), "io.raw_white_balance.temperature" to 5200.0.json(),
            "io.raw_white_balance.tint" to 1.02.json(),
            "camera.auto_exposure_method" to "multi_zone".json(),
            "scanner.unsharp_mask.0" to 1.0.json(),
            "io.output_cctf_encoding" to false.json(), "io.photo_long_side_px" to 2000.0.json(),
        )
        assertEquals(
            listOf(
                Triple("white_balance", "White balance", "Custom, 5200 K, 1.02"),
                Triple("white_balance", "Metering", "Multi-Zone"),
                Triple("prep", "Highlights", "-20"),
                Triple("lab", "Negative exposure (EV)", "0.3"),
                Triple("lab", "Lens blur (µm)", "4"),
                Triple("lab", "Grain", "Off"),
                Triple("lab", "Grain · Amount", "0.5"),
                Triple("lab", "Halation · Amount", "1.25"),
                Triple("lab", "Enlarger · Print exposure", "1.2"),
                Triple("scan", "Scanner · Unsharp radius (px)", "1"),
                Triple("vignette", "Vignette · Amount", "-20"),
                Triple("vignette", "Vignette · Midpoint", "40"),
            ),
            rows(changed),
        )
        assertEquals("scanner.unsharp_mask.0", presetEdits(changed, catalog).first { it.group == "scan" }.entry)
    }

    @Test
    fun vignettesShapeNeedsAnAmount() {
        assertEquals(emptyList<PresetEdit>(), presetEdits(edit("vignette.midpoint" to 40.0.json(), "vignette.feather" to 10.0.json()), catalog))
    }

    @Test
    fun oneGrainArrayIsOneRow() {
        val changed = edit("film_render.grain.rms_granularity" to listOf(6.0, 4.5, 4.5).json())
        assertEquals(listOf(PresetEdit("lab", "film_render.grain.rms_granularity", "Grain · Granularity", "6 / 4.5 / 4.5")), presetEdits(changed, catalog))
    }

    @Test
    fun developmentTimesAndASlideFilmsRoute() {
        val bw = edit(
            "ilford_hp5_plus", "ilford_mgrc_deluxe_grade2",
            "film_render.development_time" to 14.0.json(), "print_render.development_time" to 6.5.json(),
        )
        assertEquals(
            listOf(Triple("lab", "Film development", "14 min"), Triple("lab", "Print development", "6.5 min")),
            rows(bw),
        )
        // Scan film directly goes with the paper.
        assertEquals(emptyList<PresetEdit>(), presetEdits(edit("kodak_ektachrome_100", "kodak_portra_endura", "io.scan_film" to true.json()), catalog))
        assertEquals(emptyList<PresetEdit>(), presetEdits(edit("film_render.development_time" to JsonNull), catalog))
    }

    @Test
    fun whatTheAppHasNoControlForShowsOnceChanged() {
        val changed = edit(
            "lab_scan.active" to true.json(), "lab_scan.scanner" to "noritsu".json(),
            "lab_scan.keys.c" to 2.0.json(), "lab_scan.tuning.gamma" to 1.4.json(),
            "settings.use_cat16" to false.json(), "settings.spectral_gaussian_blur" to 2.0.json(),
            "film_render.grain.monochrome" to true.json(),
            "film_render.halation.halation_strength" to listOf(0.1, 0.02, 0.0).json(),
        )
        assertEquals(
            listOf(
                Triple("scan", "Cyan key", "2"),
                Triple("scan", "Scanner gamma", "1.4"),
                Triple("scan", "Color Management · CAT16 adaptation", "Off"),
                Triple("lab", "Halation · Halation strength", "0.1 / 0.02 / 0"),
                Triple("scan", "Settings · Spectral gaussian blur", "2"),
            ),
            rows(changed),
        )
    }

    @Test
    fun arraysWithoutAControlShowTheirNumbers() {
        fun value(path: String, value: JsonElement) = presetEdits(edit("lab_scan.active" to true.json(), path to value), catalog).single().value
        assertEquals("0.1 / 0 / -0.1", value("lab_scan.tuning.shadow_tint", listOf(0.1, 0.0, -0.1).json()))
        // Four decimals, and ∞ for a knee that's switched off.
        assertEquals(
            "∞ / 0.375 / 0.0125",
            value("film_render.dir_couplers.langmuir_donor_k_rgb", JsonArray(listOf(JsonNull, 0.375.json(), 0.0125.json()))),
        )
    }

    @Test
    fun aNegativeOffersNothingOfItsFrame() {
        val negative = edit(
            "workflow.route" to "input > convert-film > print > scan".json(),
            "camera.lens_blur_um" to 4.0.json(), "enlarger.print_exposure" to 1.2.json(),
            "io.raw_white_balance.mode" to "daylight".json(), "film_render.base.scale" to 1.2.json(),
            "lab_scan.keys.c" to 2.0.json(),
        )
        assertEquals(listOf("camera.lens_blur_um"), presetEdits(negative, catalog).map { it.entry })
    }
}
