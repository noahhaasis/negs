package dev.negs.app

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject

/*
 * What the developed film is shown on: a paper it is printed on, a virtual
 * lab scanner, or the scanned film itself. The rules for choosing are
 * desktop's (negs-app state.rs `choosing`, `pair_film`,
 * `choosing_lab_scanner`, `choosing_raw_negative`).
 */

/** The lab scanners and the paper list's entries for them. */
object LabScan {
    val SCANNERS = listOf("frontier", "noritsu", "neutral")

    /* The paper list's entries that aren't papers, under desktop's tile ids. */
    private const val PREFIX = "negs.scanner."
    const val RAW = PREFIX + "raw"

    fun entry(scanner: String) = PREFIX + scanner
    fun isEntry(id: String) = id.startsWith(PREFIX)

    fun name(scanner: String) = when (scanner) {
        "noritsu" -> "Noritsu"
        "neutral" -> tr("Neutral")
        else -> "Frontier"
    }

    /**
     * The "Lab Scanners" group, shaped as papers so the paper list shows them
     * as its own (negs-app tray_rules.rs `with_scanners`): a slide has no
     * negative to show raw.
     */
    fun entries(slide: Boolean): List<Stock> =
        (SCANNERS.map { entry(it) to name(it) } + listOfNotNull((RAW to tr("Raw negative")).takeUnless { slide }))
            .map { (id, name) ->
                Stock(
                    id = id, name = name, paper = true, bw = false, positive = false, cinePrint = false, targetPrint = null,
                    fotufilm = false, manufacturerData = true, negsBuilt = false, grain = emptyMap(), json = JsonObject(emptyMap()),
                )
            }

    /** The settings that are null until set: the chosen scanner's own applies. */
    fun hasDefault(path: String) = path == "lab_scan.hypertone" || path.startsWith("lab_scan.tuning.")

    /** What an unset [path] is on [film]: the catalog's `lab_scan` for the scanner. */
    fun default(film: Stock?, scanner: String, path: String): Double? = film?.labScan?.get(scanner)?.get(path.substringAfterLast('.'))

    private val VIVID_ONLY = listOf("sat_damping", "skin_protect", "blue_protect").map { "lab_scan.tuning.$it" }

    /** Damping and the protections act on a boost only: a saturation above 1. */
    fun applies(path: String, edit: Edit, film: Stock?): Boolean {
        if (path !in VIVID_ONLY) return true
        val saturation = "lab_scan.tuning.saturation"
        return (edit.params.at(saturation).number() ?: default(film, edit.labScanner, saturation) ?: 1.0) > 1.0 + 1e-6
    }
}

val Edit.labScanActive get() = params.at("lab_scan.active").bool() == true

/**
 * A scanner whose Auto balance sets the brightness. Match camera brightness
 * rests then: solved on top of it, matches came out at −1.8 to −2.9 EV.
 */
val Edit.autoBalanced get() = labScanActive && (params.at("lab_scan.auto").text() ?: "off") != "off"

val Edit.labScanner: String get() = params.at("lab_scan.scanner").text()?.takeIf { it in LabScan.SCANNERS } ?: "frontier"

/** The film itself is scanned, without a lab scanner: a raw negative or a slide. */
val Edit.scansFilm get() = !labScanActive && params.at("io.scan_film").bool() == true

/** The scanner as desktop names it: "Frontier", "Frontier, tuned". */
fun Edit.scannerLabel(): String {
    val tuned = (params.at("lab_scan.tuning") as? JsonObject)?.values?.any { it !is JsonNull } == true
    val name = LabScan.name(labScanner)
    return if (tuned) tr("{scanner}, tuned", "scanner" to name) else name
}

/** The paper list's chosen entry: none for a [slide] scanned directly. */
fun Edit.outputEntry(slide: Boolean): String? = when {
    labScanActive -> LabScan.entry(labScanner)
    scansFilm -> LabScan.RAW.takeUnless { slide }
    else -> paper
}

/** What the film is shown on, by name. */
fun Edit.outputName(catalog: Catalog): String = when {
    labScanActive -> scannerLabel()
    scansFilm -> if (catalog.stock(film)?.positive == true) tr("Direct slide scan") else tr("Raw negative")
    else -> catalog.stock(paper)?.name ?: paper
}

/** The `.cube` name desktop suggests, naming the scanner of a lab scan. */
fun Edit.lutName(): String {
    val output = when {
        labScanActive -> labScanner
        scansFilm -> "direct_scan"
        else -> paper
    }
    return "${film}_$output.cube"
}

/**
 * A new film brings its own grain, DIR and halation presets; a slide scans
 * directly, and a film with a target paper prints on it (macOS
 * EditorModel.chooseFilm). A lab scanner stays on, and the paper with it.
 */
fun Edit.choosingFilm(id: String, catalog: Catalog): Edit {
    var next = params.with("film_render.development_time", JsonNull)
    for (path in STOCK_PRESET_PATHS) next = next.with(path, JsonNull)
    val film = catalog.stock(id) ?: return copy(film = id, params = next)
    next = next.with("io.scan_film", film.positive.json())
    var paper = this.paper
    if (!labScanActive && film.targetPrint != null && catalog.papers.any { it.id == film.targetPrint } && paper != film.targetPrint) {
        paper = film.targetPrint
        next = next.with("print_render.development_time", JsonNull)
    }
    return Edit(id, paper, next)
}

/** The paper list's entry [id]: a paper, a lab scanner or the raw negative. */
fun Edit.choosingOutput(id: String): Edit = when {
    id == LabScan.RAW -> choosingFilmScan()
    LabScan.isEntry(id) -> choosingScanner(LabScan.SCANNERS.first { LabScan.entry(it) == id })
    else -> choosingPaper(id)
}

/** A paper always prints, on a slide too. */
fun Edit.choosingPaper(id: String) = copy(
    paper = id,
    params = params.with("print_render.development_time", JsonNull)
        .with("lab_scan.active", false.json())
        .with("io.scan_film", false.json()),
)

/** A lab scanner; the paper is remembered. */
fun Edit.choosingScanner(scanner: String) =
    copy(params = params.with("lab_scan.active", true.json()).with("lab_scan.scanner", scanner.json()))

/** The scanned film itself: the raw negative, or a slide directly. */
fun Edit.choosingFilmScan() = copy(params = params.with("lab_scan.active", false.json()).with("io.scan_film", true.json()))

/** "Scan film directly". */
fun Edit.withFilmScan(on: Boolean) = if (on) choosingFilmScan() else copy(params = params.with("io.scan_film", false.json()))
