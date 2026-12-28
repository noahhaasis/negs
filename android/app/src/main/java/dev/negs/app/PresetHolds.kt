package dev.negs.app

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/**
 * What a preset saved from a choice says it holds, from its file's
 * `negs_includes` (negs-app preset_sheet.rs `Holds`), for its tile.
 */
data class PresetHolds(
    val film: Boolean,
    val paper: Boolean,
    val prep: Boolean,
    val border: Boolean,
    /** One phrase for each group it includes, in the sheet's order. */
    val names: List<String>,
) {
    /** The names as one line: "Grain only", "Lab, Prep". */
    fun summary(): String {
        val text = names.joinToString(", ").replaceFirstChar { it.uppercase() }
        return if (names.size == 1) tr("{name} only", "name" to text) else text
    }

    /** All of it, for a tile's description. */
    fun description() = tr("Saves {names}", "names" to names.joinToString("; "))

    /** The line under the summary of a preset that leaves the photograph's film or paper. */
    fun keeps(): String? = when {
        !film -> tr("keeps the photo’s film")
        !paper -> tr("keeps the photo’s paper")
        else -> null
    }

    companion object {
        fun of(includes: JsonObject, table: PresetTable): PresetHolds {
            fun flag(key: String) = includes[key].bool() == true
            fun entries(value: JsonElement?) = (value as? JsonArray)?.mapNotNull { it.text() }
            // "Grain · Amount" is the module's main setting: "Grain".
            fun named(path: String) = presetTitle(path, table).removeSuffix(" · ${tr("Amount")}")
            val film = flag("film")
            val paper = flag("paper")
            val border = includes["border"] is JsonObject
            val names = mutableListOf<String>()
            for (section in PresetSection.entries) {
                val short = when (section) {
                    PresetSection.Film -> ""
                    PresetSection.Lab -> tr("Lab")
                    PresetSection.Scan -> tr("Scan")
                    PresetSection.WhiteBalance -> tr("white balance")
                    PresetSection.Prep -> tr("Prep")
                    PresetSection.Vignette -> tr("vignette")
                    PresetSection.Border -> tr("border")
                }
                when (section) {
                    PresetSection.Film -> if (film && paper) names += tr("film and paper")
                    else if (film) names += tr("film") else if (paper) names += tr("paper")
                    PresetSection.Border -> if (border) names += short
                    else -> {
                        val pick = includes[section.id] as? JsonObject ?: continue
                        val only = entries(pick["only"]).orEmpty().map(::named)
                        val without = entries(pick["except"])?.map(::named)
                        if (only.isNotEmpty()) names += only.joinToString(", ")
                        else if (without != null) {
                            names += if (without.isEmpty()) short
                            else tr("{group} without {settings}", "group" to short, "settings" to without.joinToString(", "))
                        }
                    }
                }
            }
            return PresetHolds(film, paper, includes["prep"] is JsonObject, border, names)
        }
    }
}

/**
 * The tag in a tile's corner: Prep and Border come with it. Not for one that
 * holds nothing else, which its lines already say. [holds] is null for a
 * preset that holds everything, which may carry [prep] sliders.
 */
fun presetTag(holds: PresetHolds?, prep: Boolean): String? {
    if (holds == null) return if (prep) tr("Prep") else null
    val tags = listOfNotNull(tr("Prep").takeIf { holds.prep }, tr("Border").takeIf { holds.border })
    return tags.joinToString(" · ").takeIf { holds.names.size > 1 && tags.isNotEmpty() }
}
