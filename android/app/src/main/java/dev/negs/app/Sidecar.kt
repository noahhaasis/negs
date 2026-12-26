package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import java.io.File
import java.security.SecureRandom

/** Pick/reject flag stored independently from 0–5 star rating (docs/sidecar-format.md). */
enum class PhotoFlag(val id: String?) {
    None(null),
    Pick("pick"),
    Reject("reject");

    companion object {
        fun of(id: String?): PhotoFlag = when (id) {
            "pick" -> Pick
            "reject" -> Reject
            else -> None
        }
    }
}

/** One variant (the photo itself first, then any duplicates/virtual copies). */
data class SidecarVariant(
    val id: String,
    val rating: Int = 0,
    val flag: PhotoFlag = PhotoFlag.None,
    val edits: JsonObject? = null,
    /** Unknown keys retained verbatim so newer builds never lose data. */
    val extra: Map<String, JsonElement> = emptyMap(),
)

/** Parsed `.negs` sidecar document (schema 1). */
data class Sidecar(
    val schema: Int = SCHEMA_VERSION,
    val app: String = APP_VERSION,
    val defaultsVersion: Int = DEFAULTS_VERSION,
    val variants: List<SidecarVariant>,
    val extra: Map<String, JsonElement> = emptyMap(),
) {
    val primary: SidecarVariant
        get() = variants.firstOrNull() ?: SidecarVariant(id = newVariantId())

    val isEmpty: Boolean
        get() = variants.size <= 1 &&
            extra.isEmpty() &&
            primary.rating == 0 &&
            primary.flag == PhotoFlag.None &&
            primary.edits == null &&
            primary.extra.isEmpty()

    companion object {
        const val SCHEMA_VERSION = 1
        const val DEFAULTS_VERSION = 1
        const val APP_VERSION = "0.22.1"
        const val MAX_BYTES = 1_048_576L
        private val random = SecureRandom()

        fun sidecarFile(photoFile: File): File = File(photoFile.parentFile, "${photoFile.name}.negs")

        fun newVariantId(): String {
            val bytes = ByteArray(4)
            random.nextBytes(bytes)
            return bytes.joinToString("") { "%02x".format(it) }
        }

        /**
         * Reads a `.negs` file. Returns `null` when absent. Throws [IllegalStateException]
         * on invalid JSON, oversized files, newer `negs` schemas, or unsupported
         * `defaultsVersion` so callers never overwrite a file they cannot understand.
         */
        fun read(photoFile: File): Sidecar? {
            val file = sidecarFile(photoFile)
            if (!file.isFile) return null
            if (file.length() > MAX_BYTES) error("Sidecar exceeds 1 MB; leaving untouched")
            val text = file.readText(Charsets.UTF_8)
            return parse(text)
        }

        fun parse(text: String): Sidecar {
            val obj = Json.parseToJsonElement(text).jsonObject
            val schema = obj["negs"].number()?.toInt() ?: error("Missing negs schema version")
            if (schema > SCHEMA_VERSION) error("Sidecar schema $schema is newer than this build supports ($SCHEMA_VERSION)")
            if (schema != SCHEMA_VERSION) error("Unsupported sidecar schema $schema")
            val defaultsVersion = obj["defaultsVersion"].number()?.toInt() ?: 1
            if (defaultsVersion > DEFAULTS_VERSION) error("Sidecar defaultsVersion $defaultsVersion is newer than supported ($DEFAULTS_VERSION)")
            val app = obj["app"].text() ?: APP_VERSION
            val knownTop = setOf("negs", "app", "defaultsVersion", "variants")
            val extra = obj.filterKeys { it !in knownTop }
            val variantsArr = obj["variants"] as? JsonArray ?: JsonArray(emptyList())
            val knownVar = setOf("id", "rating", "flag", "edits")
            val variants = variantsArr.mapNotNull { el ->
                val v = el as? JsonObject ?: return@mapNotNull null
                val id = v["id"].text()?.takeIf { it.isNotEmpty() } ?: newVariantId()
                val rating = (v["rating"].number()?.toInt() ?: 0).coerceIn(0, 5)
                val flag = PhotoFlag.of(v["flag"].text())
                val edits = v["edits"] as? JsonObject
                SidecarVariant(id, rating, flag, edits, v.filterKeys { it !in knownVar })
            }
            return Sidecar(schema, app, defaultsVersion, variants.ifEmpty { listOf(SidecarVariant(newVariantId())) }, extra)
        }

        /** Writes sorted, 2-space indented JSON atomically via hidden `.tmp` rename; deletes when empty. */
        fun write(photoFile: File, sidecar: Sidecar) {
            val target = sidecarFile(photoFile)
            if (sidecar.isEmpty) {
                if (target.exists()) target.delete()
                return
            }
            // Refuse to overwrite a file we cannot read (newer schema / corrupted).
            if (target.isFile) {
                read(photoFile)
            }
            val tmp = File(target.parentFile, ".${target.name}.tmp")
            tmp.writeText(format(sidecar), Charsets.UTF_8)
            if (!tmp.renameTo(target)) {
                tmp.copyTo(target, overwrite = true)
                tmp.delete()
            }
        }

        fun format(sidecar: Sidecar): String {
            val root = buildJsonObject {
                sidecar.extra.forEach { (k, v) -> put(k, v) }
                put("app", JsonPrimitive(sidecar.app))
                put("defaultsVersion", JsonPrimitive(sidecar.defaultsVersion))
                put("negs", JsonPrimitive(sidecar.schema))
                put("variants", buildJsonArray {
                    sidecar.variants.forEach { v ->
                        add(buildJsonObject {
                            v.extra.forEach { (k, el) -> put(k, el) }
                            put("id", JsonPrimitive(v.id))
                            if (v.rating > 0) put("rating", JsonPrimitive(v.rating.coerceIn(0, 5)))
                            v.flag.id?.let { put("flag", JsonPrimitive(it)) }
                            v.edits?.let { put("edits", it) }
                        })
                    }
                })
            }
            return prettySorted(root) + "\n"
        }

        /** Build an `edits` object matching `docs/sidecar-format.md`. */
        fun encodeEdits(
            edit: Edit,
            crop: CropSettings,
            rotation: Int,
            flip: Boolean,
            border: BorderSettings,
            repairs: List<Repair> = emptyList(),
            dodgeBurn: List<DodgeBurnAdjustment> = emptyList(),
            brightnessMatch: Editor.Match? = null,
            extra: Map<String, JsonElement> = emptyMap(),
        ): JsonObject = buildJsonObject {
            extra.forEach { (k, v) -> put(k, v) }
            put("film", JsonPrimitive(edit.film))
            put("paper", JsonPrimitive(edit.paper))
            val paramsWithOrientation = edit.params.with("io.rotate_cw", JsonPrimitive(Crop.turns(rotation)))
                .with("io.flip", JsonPrimitive(flip))
            put("params", paramsWithOrientation)
            if (crop != CropSettings.Full) {
                put("crop", buildJsonObject {
                    put("rect", buildJsonArray {
                        add(buildJsonArray { add(JsonPrimitive(crop.x)); add(JsonPrimitive(crop.y)) })
                        add(buildJsonArray { add(JsonPrimitive(crop.width)); add(JsonPrimitive(crop.height)) })
                    })
                    put("aspect", JsonPrimitive(crop.aspect))
                    if (crop.aspect == "custom") {
                        put("custom", buildJsonArray {
                            add(JsonPrimitive(crop.custom.first))
                            add(JsonPrimitive(crop.custom.second))
                        })
                    }
                    if (kotlin.math.abs(crop.angle) > 1e-6) put("angle", JsonPrimitive(crop.angle))
                })
            }
            if (border != BorderSettings()) {
                put("border", buildJsonObject {
                    put("enabled", JsonPrimitive(border.enabled))
                    put("style", JsonPrimitive(if (border.style == BorderStyle.Solid) "white" else border.style.id))
                    put("export", JsonPrimitive(border.export))
                    put("instagram", JsonPrimitive(border.instagram))
                    put("width", JsonPrimitive(border.width))
                    put("filmWidth", JsonPrimitive(border.filmWidth))
                    put("line", JsonPrimitive(border.line))
                    put("color", JsonPrimitive(BorderSettings.hex(border.color)))
                    put("lineColor", JsonPrimitive(BorderSettings.hex(border.lineColor)))
                })
            }
            if (brightnessMatch != null) {
                put("brightnessMatch", buildJsonObject {
                    brightnessMatch.ev?.let { put("ev", JsonPrimitive(it)) }
                    put("highlightLimited", JsonPrimitive(brightnessMatch.limited))
                    if (brightnessMatch.ev == null || brightnessMatch.inputs == null) {
                        put("solved", JsonPrimitive(false))
                    }
                })
            }
            if (repairs.isNotEmpty()) {
                put("repairs", buildJsonArray { repairs.forEach { add(it.toSidecarJson()) } })
            }
            if (dodgeBurn.isNotEmpty()) {
                put("dodgeBurn", buildJsonArray { dodgeBurn.forEach { add(it.toJson()) } })
            }
        }

        /** Decode `edits.crop` matching `docs/sidecar-format.md`. */
        fun decodeCrop(obj: JsonObject?): CropSettings {
            if (obj == null) return CropSettings.Full
            val rectArr = obj["rect"] as? JsonArray
            val pos = rectArr?.getOrNull(0) as? JsonArray
            val sz = rectArr?.getOrNull(1) as? JsonArray
            val x = pos?.getOrNull(0)?.number()?.coerceIn(0.0, 1.0) ?: 0.0
            val y = pos?.getOrNull(1)?.number()?.coerceIn(0.0, 1.0) ?: 0.0
            val w = sz?.getOrNull(0)?.number()?.coerceIn(1e-4, 1.0) ?: (1.0 - x).coerceAtLeast(1e-4)
            val h = sz?.getOrNull(1)?.number()?.coerceIn(1e-4, 1.0) ?: (1.0 - y).coerceAtLeast(1e-4)
            val aspect = obj["aspect"].text()?.takeIf { it.isNotEmpty() } ?: "original"
            val customArr = obj["custom"] as? JsonArray
            val customW = customArr?.getOrNull(0)?.number()?.takeIf { it > 0.0 } ?: 5.0
            val customH = customArr?.getOrNull(1)?.number()?.takeIf { it > 0.0 } ?: 4.0
            val angle = obj["angle"].number()?.coerceIn(-45.0, 45.0) ?: 0.0
            return CropSettings(x = x, y = y, width = w, height = h, angle = angle, aspect = aspect, custom = customW to customH)
        }

        /** Decode `edits.border` matching `docs/sidecar-format.md`. */
        fun decodeBorder(obj: JsonObject?): BorderSettings {
            if (obj == null) return BorderSettings()
            val default = BorderSettings()
            fun colour(key: String, fallback: Int) =
                obj[key].text()?.removePrefix("#")?.toIntOrNull(16) ?: obj[key].number()?.toInt() ?: fallback
            val styleId = obj["style"].text()
            val style = when (styleId) {
                "solid", "white" -> BorderStyle.Solid
                "film35", "35mm" -> BorderStyle.Strip35
                else -> BorderStyle.entries.firstOrNull { it.id == styleId } ?: default.style
            }
            return BorderSettings(
                enabled = obj["enabled"].bool() ?: default.enabled,
                style = style,
                export = obj["export"].bool() ?: default.export,
                instagram = obj["instagram"].bool() ?: default.instagram,
                width = obj["width"].number() ?: default.width,
                filmWidth = obj["filmWidth"].number() ?: default.filmWidth,
                line = obj["line"].number() ?: default.line,
                color = colour("color", default.color),
                lineColor = colour("lineColor", default.lineColor),
            )
        }

        /** Decode `edits.brightnessMatch` matching `docs/sidecar-format.md`. */
        fun decodeBrightnessMatch(obj: JsonObject?): Editor.Match? {
            if (obj == null) return null
            val ev = obj["ev"].number()?.takeIf { it.isFinite() }
            val limited = obj["highlightLimited"].bool() ?: false
            val solved = obj["solved"].bool() ?: (ev != null)
            return Editor.Match(
                ev = ev,
                inputs = if (solved && ev != null) "sidecar" else null,
                limited = limited,
            )
        }

        private fun prettySorted(el: JsonElement, indent: Int = 0): String = when (el) {
            is JsonObject -> {
                if (el.isEmpty()) "{}" else {
                    val pad = "  ".repeat(indent + 1)
                    val end = "  ".repeat(indent)
                    el.keys.sorted().joinToString(",\n", "{\n", "\n$end}") { k ->
                        "$pad${JsonPrimitive(k)}: ${prettySorted(el[k]!!, indent + 1)}"
                    }
                }
            }
            is JsonArray -> {
                if (el.isEmpty()) "[]" else {
                    el.joinToString(", ", "[", "]") { prettySorted(it, indent) }
                }
            }
            else -> el.toString()
        }
    }
}
