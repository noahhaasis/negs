package dev.negs.app

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlin.math.abs

/*
 * The photograph's changed settings a preset can carry, as the New Preset
 * sheet lists them (negs-app edits.rs and preset_sheet.rs `changed_rows`).
 * The engine's group table places each one; titles and values are the
 * controls' own. One that does nothing on the photograph has no row: the
 * exporter saves its default.
 */

/** A setting changed on the photograph. */
data class PresetEdit(
    /** The engine's group (`preset_groups` id). */
    val group: String,
    /** Its entry in the file's choice: a params path, an array element or a `preset_joined` prefix. */
    val entry: String,
    val title: String,
    val value: String,
)

/** The route that reads the photograph as a scanned negative (negs-app negative.rs ROUTE). */
private const val NEGATIVE_ROUTE = "input > convert-film > print > scan"

val Edit.isNegative get() = params.at("workflow.route").text() == NEGATIVE_ROUTE

/** Params kept with the photograph rather than carried in presets (spektrafilm_core presets::KEPT). */
internal val KEPT_WITH_PHOTO = setOf(
    "io.lens_correction.enabled",
    "io.input_interpretation.mode",
    "io.input_interpretation.color_space",
    "io.input_interpretation.linear",
    "io.photo_long_side_px",
)

/** The params path a control sets; null for one that sets none a preset could carry. */
val Control.paramsPath: String?
    get() = when (this) {
        is Slider -> path
        is Toggle -> path
        is Choice -> path
        is StockLane -> path
        is ColorFilters -> path
        // The border is the sheet's own group; lens corrections, image size,
        // the match and the exposure above it are never saved; a note and a command hold nothing.
        is BorderControl, is ImageSizeControl, is LensSwitch, is MatchSwitch, is ExposureOffset, is MatchNote, is Action -> null
    }?.takeUnless { it in KEPT_WITH_PHOTO }

private class Setting(
    val path: String,
    val title: () -> String,
    /** Without one, as desktop writes a value no control shows. */
    val value: ((Edit, Catalog) -> String)? = null,
)

private fun number(value: JsonElement?, step: Double) = value.number()?.let { Controls.format(it, step) } ?: tr("Changed")

private fun onOff(on: Boolean) = if (on) tr("On") else tr("Off")

/** "as_shot" as "As shot"; a path's last part likewise. */
private fun words(text: String) = text.substringAfterLast('.').replace('_', ' ').replaceFirstChar { it.uppercase() }

/** A value no control shows, as desktop and the web write it. */
private fun plain(value: JsonElement?): String = when (value) {
    // A null element is an infinite Langmuir knee.
    is JsonArray -> value.joinToString(" / ") { if (it is JsonNull) "∞" else plain(it) }
    else -> value.bool()?.let(::onOff) ?: value.text()?.let(::words) ?: number(value, 0.0001)
}

private fun controlSetting(module: String?, control: Control): Setting? {
    val path = control.paramsPath ?: return null
    val title = { if (module == null) tr(control.label) else "${tr(module)} · ${tr(control.label)}" }
    return when (control) {
        is Slider -> Setting(path, title) { edit, _ -> number(edit.params.at(path), control.step) }
        is Toggle -> Setting(path, title) { edit, _ -> onOff(edit.params.at(path).bool() == true) }
        is Choice -> Setting(path, title) { edit, _ -> tr(Controls.optionTitle(edit.params.at(path).text() ?: "")) }
        is ColorFilters -> Setting(path, title) { edit, catalog ->
            tr(catalog.colorFilters.firstOrNull { it.key == edit.params.at(path).text() }?.name ?: "None")
        }
        // Only ever a row joined with its array's other lanes.
        is StockLane -> Setting(path, title)
        else -> null
    }
}

private fun developmentTime(path: String, title: () -> String) = Setting(path, title) { edit, _ ->
    edit.params.at(path).number()?.let { tr("{n} min", "n" to Controls.format(it, 0.01)) } ?: tr("Profile default")
}

/** The lab scanner's settings, which the app has no controls for (desktop LAB_SCAN_EDITS). */
private val LAB_SCAN = listOf<Pair<String, () -> String>>(
    "keys.c" to { tr("Cyan key") },
    "keys.m" to { tr("Magenta key") },
    "keys.y" to { tr("Yellow key") },
    "keys.d" to { tr("Density key") },
    "contrast" to { tr("Contrast") },
    "midtone_contrast" to { tr("Midtone contrast") },
    "highlights" to { tr("Highlights") },
    "shadows" to { tr("Shadows") },
    "hypertone" to { tr("HyperTone") },
    "auto" to { tr("Auto balance") },
    "tuning.gamma" to { tr("Scanner gamma") },
    "tuning.shoulder" to { tr("Scanner shoulder") },
    "tuning.toe" to { tr("Scanner toe") },
    "tuning.saturation" to { tr("Scanner saturation") },
    "tuning.sat_damping" to { tr("Vibrance damping") },
    "tuning.skin_protect" to { tr("Skin protection") },
    "tuning.blue_protect" to { tr("Blue protection") },
    "tuning.shadow_desat" to { tr("Shadow desat") },
    "tuning.highlight_desat" to { tr("Highlight desat") },
    "tuning.sat_in_film" to { tr("Film-stage saturation") },
    "tuning.shadow_tint" to { tr("Shadow tint") },
    "tuning.midtone_tint" to { tr("Midtone tint") },
    "tuning.highlight_tint" to { tr("Highlight tint") },
    "tuning.white" to { tr("Scanner white") },
    "tuning.black" to { tr("Scanner black") },
)

private val SECTIONS = Controls.PREP + Controls.LAB + Controls.OUTPUT

/** Every setting that can be a row, in the inspector's order. */
private val SETTINGS: List<Setting> = buildList {
    for (section in SECTIONS) {
        when (section.title) {
            "Film" -> add(developmentTime("film_render.development_time") { tr("Film development") })
            "Print" -> add(developmentTime("print_render.development_time") { tr("Print development") })
            "Scan & Color" -> LAB_SCAN.forEach { (key, title) -> add(Setting("lab_scan.$key", title)) }
        }
        val module = section.title.takeIf { it == "Vignette" }
        section.controls.mapNotNullTo(this) { controlSetting(module, it) }
        for (group in section.groups) {
            group.enable?.let { enable ->
                add(Setting(enable, { tr(group.title) }) { edit, _ -> onOff(edit.params.at(enable).bool() == true) })
            }
            group.controls.mapNotNullTo(this) { controlSetting(group.title.takeUnless { group.colorFilter }, it) }
        }
    }
    add(Setting("settings.use_cat16", { "${tr("Color Management")} · ${tr("CAT16 adaptation")}" }))
}

/** Switched modules by their params prefix, to name what has no control. */
private val MODULES = SECTIONS.flatMap { it.groups }
    .mapNotNull { group -> group.enable?.let { it.substringBeforeLast('.') to group.title } }.toMap()

private fun unlistedTitle(path: String): String {
    val parent = path.substringBeforeLast('.')
    val module = MODULES[parent]?.let { tr(it) } ?: words(parent)
    return "$module · ${words(path)}"
}

private fun joinedTitle(prefix: String) = when (prefix) {
    "io.raw_white_balance" -> tr("White balance")
    "film_render.grain.rms_granularity" -> "${tr("Grain")} · ${tr("Granularity")}"
    "film_render.grain.density_min" -> "${tr("Grain")} · ${tr("Minimum density")}"
    "film_render.grain.uniformity" -> "${tr("Grain")} · ${tr("Uniformity")}"
    "film_render.grain.particle_scale_sublayers" -> "${tr("Grain")} · ${tr("Grain size")}"
    else -> unlistedTitle(prefix)
}

private fun joinedValue(edit: Edit, catalog: Catalog, prefix: String): String {
    if (prefix == "io.raw_white_balance") {
        val mode = edit.params.at("$prefix.mode").text() ?: ""
        val title = tr(Controls.optionTitle(mode))
        if (mode != "custom") return title
        return "$title, ${number(edit.params.at("$prefix.temperature"), 1.0)} K, ${number(edit.params.at("$prefix.tint"), 0.01)}"
    }
    // A B&W film has one channel, but three grain sublayers like any other.
    val lanes = if (catalog.stock(edit.film)?.bw == true && !prefix.endsWith("particle_scale_sublayers")) 1 else 3
    val step = SECTIONS.flatMap { it.groups }.flatMap { it.controls }
        .firstNotNullOfOrNull { (it as? StockLane)?.takeIf { lane -> lane.path == prefix }?.step } ?: 0.01
    return (0 until lanes).joinToString(" / ") { number(edit.params.at("$prefix.$it"), step) }
}

/** The name of the entry [path], as the sheet's rows have it. */
fun presetTitle(path: String, table: PresetTable): String =
    table.joined.firstOrNull { under(path, it) }?.let(::joinedTitle)
        ?: SETTINGS.firstOrNull { it.path == path }?.title?.invoke()
        ?: unlistedTitle(path)

private fun under(path: String, prefix: String) = path == prefix || path.startsWith("$prefix.")

private fun same(a: JsonElement?, b: JsonElement?): Boolean =
    if (a is JsonArray && b is JsonArray) a.size == b.size && a.indices.all { same(a[it], b[it]) }
    else sameValue(a, b)

/**
 * The lab scanner's tunings that act on colour film alone: spektrafilm_core
 * preset_selection `LAB_TUNING_COLOR_ONLY`.
 */
private val LAB_COLOR_ONLY = listOf(
    "saturation", "sat_damping", "skin_protect", "blue_protect", "shadow_desat", "highlight_desat",
    "sat_in_film", "shadow_tint", "midtone_tint", "highlight_tint",
).map { "lab_scan.tuning.$it" }
private val VIGNETTE_SHAPE = listOf("vignette.midpoint", "vignette.roundness", "vignette.feather")

/** Too weak to render, judged in f32 as the engine does (spektrafilm_io `VignetteParams::is_identity`). */
private fun vignetteOff(edit: Edit) = abs((edit.params.at("vignette.amount").number() ?: 0.0).toFloat()) < 1e-6f

/**
 * Whether the setting does nothing to this photograph, as the exporter judges
 * it (preset_selection `without_effect`). The scanner and whether it's on are
 * chosen with the paper, and have no row here.
 */
private fun withoutEffect(path: String, edit: Edit, bw: Boolean): Boolean = when {
    under(path, "lab_scan") -> edit.params.at("lab_scan.active").bool() != true || bw && LAB_COLOR_ONLY.any { under(path, it) }
    else -> vignetteOff(edit) && VIGNETTE_SHAPE.any { under(path, it) }
}

private fun changed(setting: Setting, edit: Edit, catalog: Catalog): Boolean {
    val path = setting.path
    // Whatever weight it has, a vignette that renders is a change.
    if (path == "vignette.amount") return !vignetteOff(edit)
    val value = edit.params.at(path)
    if (same(value, catalog.defaults.at(path))) return false
    // Null until set, and a whole preset writes the stocks' own values out:
    // those are no change.
    val own = when {
        path == "film_render.development_time" -> catalog.stock(edit.film)?.json.at("default_development_time")
        path == "print_render.development_time" -> catalog.stock(edit.paper)?.json.at("default_development_time")
        STOCK_PRESET_PATHS.any { under(path, it) } -> catalog.stock(edit.film)?.json.at(path.removePrefix("film_render."))
        else -> null
    }
    return own == null || !same(value, own)
}

/** The changed settings a preset can carry; those chosen together as one. */
fun presetEdits(edit: Edit, catalog: Catalog): List<PresetEdit> {
    val table = catalog.presets
    val negative = edit.isNegative
    // What the groups hold that no setting above names: listed once changed,
    // never saved unseen under "Everything else, at its default".
    val rest = table.groups.values.flatten()
        .filter { leaf -> SETTINGS.none { under(it.path, leaf) } }
        .map { leaf -> Setting(leaf, { unlistedTitle(leaf) }) }
    val bw = catalog.stock(edit.film)?.bw == true
    val rows = LinkedHashMap<String, PresetEdit>()
    for (setting in SETTINGS + rest) {
        if (!changed(setting, edit, catalog)) continue
        val joined = table.joined.firstOrNull { under(setting.path, it) }
        val entry = joined ?: setting.path
        if (withoutEffect(entry, edit, bw)) continue
        val group = table.groups.entries.firstOrNull { (_, paths) -> paths.any { under(entry, it) || under(it, entry) } }?.key
        // The paper group is the sheet's own Film and paper rows.
        if (group == null || group == "paper" || entry in rows) continue
        if (negative && table.notFromNegative.any { under(entry, it) }) continue
        rows[entry] = if (joined != null) {
            PresetEdit(group, entry, joinedTitle(joined), joinedValue(edit, catalog, joined))
        } else {
            PresetEdit(group, entry, setting.title(), setting.value?.invoke(edit, catalog) ?: plain(edit.params.at(entry)))
        }
    }
    return rows.values.toList()
}
