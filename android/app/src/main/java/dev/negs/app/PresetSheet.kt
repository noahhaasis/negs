package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import java.io.Serializable

/*
 * The New Preset sheet's choices: which groups, and which of the photograph's
 * changed settings, a preset saves (negs-app preset_sheet.rs). A value that
 * java.io serializes, for rememberSaveable; every change makes a new one.
 */

/** A group of the sheet, in the sheet's order. */
enum class PresetSection(val id: String) {
    Film("film"),
    Lab("lab"),
    Scan("scan"),
    WhiteBalance("white_balance"),
    Prep("prep"),
    Vignette("vignette"),
    Border("border");

    val title: String
        get() = when (this) {
            Film -> tr("Film and paper")
            Lab -> tr("Lab")
            Scan -> tr("Scan")
            WhiteBalance -> tr("White balance and metering")
            Prep -> tr("Prep tone, color and detail")
            Vignette -> tr("Vignette")
            Border -> tr("Border")
        }

    /** Whether it ends in "Everything else, at its default". */
    val hasRest get() = this != Film && this != Border

    /** Whether it starts ticked before any preset was saved. */
    val onAtFirst get() = this != Prep && this != Border
}

/** [Mixed] is a dash: some of it. */
enum class PresetTick { Off, On, Mixed }

/** One setting of an open group. */
data class PresetRow(
    val title: String,
    val value: String,
    /** Its entry in the file's choice; empty for Film and Paper. */
    val entry: String,
    val ticked: Boolean = false,
) : Serializable

data class PresetGroup(
    val section: PresetSection,
    val rows: List<PresetRow>,
    /**
     * "Everything else, at its default", where the group has the line; for a
     * group with nothing changed, its tick, as for the border.
     */
    val rest: Boolean = false,
    val open: Boolean = false,
    /** Why it can't be saved: nothing set, or not from a negative. */
    val dimmed: String? = null,
    /** The film on its paper, or the border. */
    val summary: String = "",
    /** The group tick as remembered, kept while dimmed. */
    val remembered: Boolean = false,
) : Serializable {
    val tick: PresetTick
        get() {
            if (dimmed != null) return PresetTick.Off
            // The border has one tick and no rows: `rest` holds it.
            val ticks = rows.map { it.ticked } + listOfNotNull(rest.takeIf { section != PresetSection.Film })
            return when {
                ticks.distinct().size > 1 -> PresetTick.Mixed
                ticks.firstOrNull() == true -> PresetTick.On
                else -> PresetTick.Off
            }
        }

    val canOpen get() = section != PresetSection.Border && rows.isNotEmpty()

    /** The line at the right of the group's row. */
    fun value(): String {
        dimmed?.let { return it }
        if (section == PresetSection.Film || section == PresetSection.Border) return summary
        val ticked = rows.count { it.ticked }
        return when {
            rows.isEmpty() -> tr("at default")
            ticked > 0 && ticked < rows.size -> tr("{ticked} of {all} changed", "ticked" to ticked, "all" to rows.size)
            else -> tr("{all} changed", "all" to rows.size)
        }
    }

    internal fun withAll(on: Boolean) = if (dimmed != null) this else copy(rows = rows.map { it.copy(ticked = on) }, rest = on)
}

/** The open sheet: the edit and border as they were at New, and the ticks. */
data class PresetSheet(
    /** What the name field holds. */
    val name: String,
    /** Why the name was refused. */
    val error: String? = null,
    val groups: List<PresetGroup>,
    private val film: String,
    private val paper: String,
    /** The params and the border, as JSON text. */
    private val params: String,
    private val border: String,
) : Serializable {
    fun group(section: PresetSection) = groups.first { it.section == section }

    private fun update(section: PresetSection, change: (PresetGroup) -> PresetGroup) =
        copy(groups = groups.map { if (it.section == section) change(it) else it })

    /** A new name, and no complaint about the old one. */
    fun rename(name: String) = copy(name = name, error = null)

    /** A group's tick: all on from a dash or off, else off. */
    fun toggle(section: PresetSection) = update(section) { it.withAll(it.tick != PresetTick.On) }

    fun toggleRow(section: PresetSection, row: Int) = update(section) { group ->
        group.copy(rows = group.rows.mapIndexed { i, r -> if (i == row) r.copy(ticked = !r.ticked) else r })
    }

    fun toggleRest(section: PresetSection) = update(section) { it.copy(rest = !it.rest) }

    fun setOpen(section: PresetSection, open: Boolean) = update(section) { it.copy(open = open && it.canOpen) }

    fun setAll(on: Boolean) = copy(groups = groups.map { it.withAll(on) })

    val canSave get() = groups.any { it.tick != PresetTick.Off }

    /** The groups to start ticked next time: a partial one counts as on. */
    fun remembered(): List<String> =
        groups.filter { if (it.dimmed != null) it.remembered else it.tick != PresetTick.Off }.map { it.section.id }

    /** The choice as the file and the helper take it. */
    fun selection(): JsonObject = buildJsonObject {
        for (group in groups) {
            when {
                group.section == PresetSection.Film -> {
                    put("film", group.rows[0].ticked)
                    put("paper", group.rows[1].ticked)
                }
                group.section == PresetSection.Border || group.tick == PresetTick.Off -> {}
                else -> put(group.section.id, buildJsonObject {
                    // "Everything else" lists what's left out, else what's taken.
                    putJsonArray(if (group.rest) "except" else "only") {
                        group.rows.filter { it.ticked != group.rest }.forEach { add(JsonPrimitive(it.entry)) }
                    }
                })
            }
        }
    }

    /** The helper's `preset_export` arguments for the settings as they were at New. */
    fun exportRequest(): JsonObject = buildJsonObject {
        put("film", film)
        put("paper", paper)
        put("params", Json.parseToJsonElement(params).jsonObject)
        put("selection", selection())
        if (group(PresetSection.Border).tick == PresetTick.On) put("border", Json.parseToJsonElement(border).jsonObject)
    }

    companion object {
        /** The key in `prefs` for [encodeGroups]. */
        const val GROUPS_PREF = "presetGroups"

        fun encodeGroups(groups: List<String>) = groups.joinToString(",")

        /** Null before the first preset. */
        fun decodeGroups(saved: String?): List<String>? = saved?.split(',')?.filter { it.isNotEmpty() }

        /**
         * The sheet as New opens it: [suggested] in the name field, the
         * [remembered] groups ticked (null before the first preset).
         */
        fun open(suggested: String, edit: Edit, border: BorderSettings, catalog: Catalog, remembered: List<String>?): PresetSheet {
            val changed = presetEdits(edit, catalog)
            val negative = edit.isNegative
            val film = catalog.stock(edit.film)?.name ?: edit.film
            // What the film is shown on: a lab scanner, a paper or neither.
            val shownOn = when {
                edit.params.at("lab_scan.active").bool() == true -> when (edit.params.at("lab_scan.scanner").text()) {
                    "noritsu" -> "Noritsu"
                    "neutral" -> tr("Neutral")
                    else -> "Frontier"
                }
                edit.params.at("io.scan_film").bool() == true -> null
                else -> catalog.stock(edit.paper)?.name ?: edit.paper
            }
            val groups = PresetSection.entries.map { section ->
                val on = remembered?.contains(section.id) ?: section.onAtFirst
                var group = PresetGroup(
                    section, changed.filter { it.group == section.id }.map { PresetRow(it.title, it.value, it.entry) }, remembered = on,
                )
                when (section) {
                    PresetSection.Film -> group = group.copy(
                        rows = listOf(PresetRow(tr("Film"), film, ""), PresetRow(tr("Paper"), shownOn ?: tr("not printed"), "")),
                        summary = if (shownOn == null) tr("{film}, not printed", "film" to film)
                        else tr("{film} on {paper}", "film" to film, "paper" to shownOn),
                    )
                    PresetSection.Prep -> if (negative) group = group.copy(rows = emptyList(), dimmed = tr("not on a negative"))
                    else if (group.rows.isEmpty()) group = group.copy(dimmed = tr("nothing set"))
                    PresetSection.Border -> group =
                        if (border.enabled) group.copy(summary = border.summary()) else group.copy(dimmed = tr("no border"))
                    else -> {}
                }
                group.withAll(on)
            }
            return PresetSheet(
                suggested, null, groups, edit.film, edit.paper, edit.params.toString(), border.toPreset().toString(),
            )
        }
    }
}

/** "Solid, white, 3%". */
fun BorderSettings.summary(): String {
    val parts = mutableListOf(tr(style.title))
    if (style == BorderStyle.Solid || style == BorderStyle.Keyline) {
        parts += when (color) {
            0xFFFFFF -> tr("white")
            0x000000 -> tr("black")
            else -> BorderSettings.hex(color)
        }
    }
    val fraction = when (style) {
        BorderStyle.Solid, BorderStyle.Keyline -> width
        BorderStyle.Film -> filmWidth
        BorderStyle.Strip35 -> 0.0
    }
    if (fraction > 0) parts += "${Controls.format(fraction * 100, 0.01)}%"
    return parts.joinToString(tr(", "))
}
