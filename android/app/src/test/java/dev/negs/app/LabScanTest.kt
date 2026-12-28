package dev.negs.app

import dev.negs.app.PresetFixture.catalog
import dev.negs.app.PresetFixture.edit
import kotlinx.serialization.json.JsonNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LabScanTest {
    private val negative = "kodak_portra_400"
    private val slide = "kodak_ektachrome_100"
    private val bw = "ilford_hp5_plus"

    private fun Edit.on(path: String) = params.at(path).bool()
    private fun Edit.text(path: String) = params.at(path).text()
    private fun start(film: String = negative) = edit().choosingFilm(film, catalog)

    @Test
    fun aScannerKeepsThePaper() {
        val paper = start().choosingPaper("kodak_supra_endura")
        val scanned = paper.choosingScanner("noritsu")
        assertEquals(true, scanned.on("lab_scan.active"))
        assertEquals("noritsu", scanned.text("lab_scan.scanner"))
        assertEquals("kodak_supra_endura", scanned.paper)
        assertEquals("negs.scanner.noritsu", scanned.outputEntry(slide = false))
        assertEquals(scanned, paper.choosingOutput(LabScan.entry("noritsu")))
    }

    @Test
    fun theRawNegativeTurnsTheScannerOff() {
        val raw = start().choosingScanner("frontier").choosingOutput(LabScan.RAW)
        assertEquals(false, raw.on("lab_scan.active"))
        assertEquals(true, raw.on("io.scan_film"))
        assertEquals(LabScan.RAW, raw.outputEntry(slide = false))
        assertEquals("Raw negative", raw.outputName(catalog))
    }

    @Test
    fun aPaperAlwaysPrintsOnASlideToo() {
        for (from in listOf(start(slide), start(slide).choosingScanner("neutral"), start().choosingFilmScan())) {
            val printed = from.choosingOutput("kodak_portra_endura")
            assertEquals(false, printed.on("lab_scan.active"))
            assertEquals(false, printed.on("io.scan_film"))
            assertEquals("kodak_portra_endura", printed.outputEntry(slide = from.film == slide))
        }
    }

    @Test
    fun aSlideScannedDirectlyHasNoEntry() {
        val direct = start(slide)
        assertEquals(true, direct.on("io.scan_film"))
        assertNull(direct.outputEntry(slide = true))
        assertEquals("Direct slide scan", direct.outputName(catalog))
        assertEquals(listOf("frontier", "noritsu", "neutral").map(LabScan::entry), LabScan.entries(slide = true).map { it.id })
        assertEquals(LabScan.RAW, LabScan.entries(slide = false).last().id)
    }

    @Test
    fun scanFilmDirectlyReadsOffUnderAScanner() {
        val scanned = start(slide).choosingScanner("frontier")
        assertFalse(scanned.scansFilm)
        val direct = scanned.withFilmScan(true)
        assertTrue(direct.scansFilm)
        assertEquals(false, direct.on("lab_scan.active"))
        assertEquals(false, direct.withFilmScan(false).on("io.scan_film"))
    }

    @Test
    fun aFilmChangeKeepsTheScannerAndThePaper() {
        val scanned = start().choosingPaper("kodak_supra_endura").choosingScanner("noritsu")
        for (film in listOf(bw, slide, negative)) {
            val next = scanned.choosingFilm(film, catalog)
            assertEquals(film, next.film)
            assertEquals("kodak_supra_endura", next.paper)
            assertEquals(true, next.on("lab_scan.active"))
            assertEquals("noritsu", next.text("lab_scan.scanner"))
            assertEquals(film == slide, next.on("io.scan_film"))
        }
        // Without one, a film brings its own paper.
        val printed = start().choosingPaper("kodak_supra_endura").choosingFilm(bw, catalog)
        assertEquals(catalog.stock(bw)!!.targetPrint, printed.paper)
    }

    @Test
    fun namesAndLutsNameTheScanner() {
        val printed = start()
        assertEquals("kodak_portra_400_kodak_portra_endura.cube", printed.lutName())
        val scanned = printed.choosingScanner("neutral")
        assertEquals("Neutral", scanned.outputName(catalog))
        assertEquals("kodak_portra_400_neutral.cube", scanned.lutName())
        assertEquals("kodak_portra_400_direct_scan.cube", printed.choosingFilmScan().lutName())
        val tuned = scanned.copy(params = scanned.params.with("lab_scan.tuning.gamma", 1.3.json()))
        assertEquals("Neutral, tuned", tuned.outputName(catalog))
        // The clicks are no tuning, and a reset value is none either.
        assertEquals("Neutral", scanned.copy(params = scanned.params.with("lab_scan.keys.d", 2.0.json())).outputName(catalog))
        assertEquals("Neutral", tuned.copy(params = tuned.params.with("lab_scan.tuning.gamma", JsonNull)).outputName(catalog))
    }

    private val sliders = Controls.LAB.filter { it.lab }.flatMap { s -> s.controls + s.groups.flatMap { it.controls } }.filterIsInstance<Slider>()

    @Test
    fun everyUnsetSliderHasEachScannersValueInItsRange() {
        val unset = sliders.filter { LabScan.hasDefault(it.path) }
        assertEquals(12, unset.size)
        for (film in listOf(negative, slide, bw)) for (scanner in LabScan.SCANNERS) for (slider in unset) {
            val value = LabScan.default(catalog.stock(film), scanner, slider.path)
            assertTrue("$film $scanner ${slider.path}: $value", value != null && value in slider.min..slider.max)
            // Null in the engine's defaults: unset until moved.
            assertNull(catalog.defaults.at(slider.path))
        }
        for (slider in sliders - unset.toSet()) assertEquals(slider.path, 0.0, catalog.defaults.at(slider.path).number()!!, 0.0)
    }

    @Test
    fun theDefaultsFollowTheScannerAndTheFilm() {
        fun gamma(film: String, scanner: String) = LabScan.default(catalog.stock(film), scanner, "lab_scan.tuning.gamma")
        assertEquals(1.4, gamma(negative, "frontier")!!, 1e-9)
        assertEquals(1.24, gamma(negative, "noritsu")!!, 1e-9)
        assertEquals(1.06, gamma(slide, "frontier")!!, 1e-9)
        assertEquals(1.44, gamma(bw, "frontier")!!, 1e-9)
        assertNull(LabScan.default(catalog.stock("kodak_portra_endura"), "frontier", "lab_scan.hypertone"))
    }

    @Test
    fun dampingAndProtectionsNeedASaturationAboveOne() {
        fun applies(film: String, scanner: String, saturation: Double? = null): List<Boolean> {
            var at = start(film).choosingScanner(scanner)
            if (saturation != null) at = at.copy(params = at.params.with("lab_scan.tuning.saturation", saturation.json()))
            return listOf("sat_damping", "skin_protect", "blue_protect").map {
                LabScan.applies("lab_scan.tuning.$it", at, catalog.stock(film))
            }
        }
        assertEquals(listOf(false, false, false), applies(negative, "frontier"))
        assertEquals(listOf(true, true, true), applies(negative, "noritsu"))
        assertEquals(listOf(true, true, true), applies(negative, "frontier", 1.02))
        assertEquals(listOf(false, false, false), applies(negative, "noritsu", 1.0))
        assertTrue(LabScan.applies("lab_scan.tuning.gamma", start(), catalog.stock(negative)))
    }

    @Test
    fun theColourTuningsAreForColourFilm() {
        val colour = sliders.filter { it.colorOnly }.map { it.path.substringAfterLast('.') }
        assertEquals(
            listOf("saturation", "sat_damping", "skin_protect", "blue_protect", "shadow_desat", "highlight_desat"), colour,
        )
    }

    @Test
    fun choosingIsOneUndoStep() {
        fun snapshot(at: Edit) = EditSnapshot(at, CropSettings.Full, 0, false, BorderSettings())
        val printed = snapshot(start())
        val scanned = snapshot(printed.edit.choosingScanner("frontier"))
        val stack = UndoStack()
        stack.record(printed)
        val undone = stack.undo(scanned)!!
        assertEquals(printed, undone)
        assertEquals("kodak_portra_endura", undone.edit.outputEntry(slide = false))
        assertEquals(scanned, stack.redo(undone))
        // Choosing what is chosen changes nothing, so records nothing.
        assertEquals(scanned.edit, scanned.edit.choosingScanner("frontier"))
        assertEquals(printed.edit, printed.edit.choosingPaper("kodak_portra_endura"))
    }

    @Test
    fun aRestoredSessionKeepsTheScanner() {
        val at = start().choosingScanner("noritsu")
        val saved = at.copy(params = at.params.with("lab_scan.tuning.toe", 2.0.json()).with("lab_scan.keys.c", 3.0.json()))
        val restored = restoredParams(catalog.defaults, saved.params)
        assertEquals(true, restored.at("lab_scan.active").bool())
        assertEquals("noritsu", restored.at("lab_scan.scanner").text())
        assertEquals(2.0, restored.at("lab_scan.tuning.toe").number()!!, 0.0)
        assertEquals(3.0, restored.at("lab_scan.keys.c").number()!!, 0.0)
    }

    @Test
    fun aScannersAutoBalanceSetsTheBrightness() {
        fun at(active: Boolean, auto: String) =
            start().copy(params = start().params.with("lab_scan.active", active.json()).with("lab_scan.auto", auto.json())).autoBalanced
        assertFalse("printed on paper", at(false, "color"))
        assertFalse(at(true, "off"))
        assertTrue(at(true, "density"))
        assertTrue(at(true, "color"))
        assertFalse(start().choosingScanner("frontier").autoBalanced)
    }

    @Test
    fun theKeysAreTheUsersOwnForTheBrightnessMatch() {
        assertTrue("lab_scan.keys" in Editor.MATCH_IGNORES)
        assertFalse(Editor.MATCH_IGNORES.any { it == "lab_scan" || it == "lab_scan.scanner" || it == "lab_scan.active" })
    }

    @Test
    fun theSheetNamesTheScannersSettings() {
        val at = start().choosingScanner("frontier")
        val changed = at.copy(params = at.params.with("lab_scan.auto", "color".json()).with("lab_scan.tuning.white", 0.975.json()))
        assertEquals(
            listOf("Auto balance" to "Density + Colour", "Scanner white" to "0.975"),
            presetEdits(changed, catalog).map { it.title to it.value },
        )
    }
}
