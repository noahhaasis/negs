package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import java.io.File

/**
 * Active editing session persisted across process death (in `filesDir`,
 * outside `cacheDir` so Android storage pressure does not drop the edit).
 */
data class SavedSession(
    val photoPath: String,
    val photoName: String,
    val raw: Boolean,
    val film: String,
    val paper: String,
    val params: JsonObject,
    val crop: CropSettings,
    val rotation: Int,
    val flip: Boolean,
    val border: BorderSettings,
    val matchEnabled: Boolean,
    val matchOffset: Double,
    val repairs: List<Repair> = emptyList(),
    val dodgeBurn: List<DodgeBurnAdjustment> = emptyList(),
)

class SessionStore(private val dir: File) {
    private val file get() = File(dir, FILE_NAME)
    private val tempFile get() = File(dir, "$FILE_NAME.tmp")

    fun save(session: SavedSession) {
        dir.mkdirs()
        val json = toJson(session).toString()
        val tmp = tempFile
        tmp.writeText(json, Charsets.UTF_8)
        if (!tmp.renameTo(file)) {
            tmp.copyTo(file, overwrite = true)
            tmp.delete()
        }
    }

    fun load(): SavedSession? {
        val target = file
        if (!target.isFile) return null
        return runCatching {
            val obj = Json.parseToJsonElement(target.readText(Charsets.UTF_8)).jsonObject
            fromJson(obj)
        }.getOrNull()
    }

    fun clear() {
        runCatching { file.delete() }
        runCatching { tempFile.delete() }
    }

    companion object {
        private const val FILE_NAME = "session.json"

        fun toJson(s: SavedSession): JsonObject = buildJsonObject {
            put("photoPath", s.photoPath)
            put("photoName", s.photoName)
            put("raw", s.raw)
            put("film", s.film)
            put("paper", s.paper)
            put("params", s.params)
            put("crop", buildJsonObject {
                put("x", s.crop.x)
                put("y", s.crop.y)
                put("width", s.crop.width)
                put("height", s.crop.height)
                put("angle", s.crop.angle)
                put("aspect", s.crop.aspect)
                put("customW", s.crop.custom.first)
                put("customH", s.crop.custom.second)
            })
            put("rotation", Crop.turns(s.rotation))
            put("flip", s.flip)
            put("border", buildJsonObject {
                put("enabled", s.border.enabled)
                put("style", s.border.style.id)
                put("width", s.border.width)
                put("line", s.border.line)
                put("color", s.border.color)
                put("lineColor", s.border.lineColor)
                put("filmWidth", s.border.filmWidth)
                put("instagram", s.border.instagram)
                put("export", s.border.export)
            })
            put("matchEnabled", s.matchEnabled)
            put("matchOffset", s.matchOffset)
            if (s.repairs.isNotEmpty()) {
                put("repairs", s.repairs.toEngineJsonArray())
            }
            if (s.dodgeBurn.isNotEmpty()) {
                put("dodgeBurn", s.dodgeBurn.toEngineJsonArray())
            }
        }

        fun fromJson(obj: JsonObject): SavedSession? {
            val photoPath = obj["photoPath"].text()?.takeIf { it.isNotEmpty() } ?: return null
            val photoName = obj["photoName"].text()?.takeIf { it.isNotEmpty() } ?: File(photoPath).name
            val film = obj["film"].text()?.takeIf { it.isNotEmpty() } ?: return null
            val paper = obj["paper"].text()?.takeIf { it.isNotEmpty() } ?: return null
            val params = obj["params"] as? JsonObject ?: return null

            val cropObj = obj["crop"] as? JsonObject
            val crop = if (cropObj != null) {
                CropSettings(
                    x = cropObj["x"].number() ?: 0.0,
                    y = cropObj["y"].number() ?: 0.0,
                    width = cropObj["width"].number() ?: 1.0,
                    height = cropObj["height"].number() ?: 1.0,
                    angle = cropObj["angle"].number() ?: 0.0,
                    aspect = cropObj["aspect"].text() ?: "original",
                    custom = (cropObj["customW"].number() ?: 5.0) to (cropObj["customH"].number() ?: 4.0),
                )
            } else {
                CropSettings.Full
            }

            val borderObj = obj["border"] as? JsonObject
            val border = if (borderObj != null) {
                val styleId = borderObj["style"].text()
                val style = BorderStyle.entries.firstOrNull { it.id == styleId } ?: BorderStyle.Solid
                BorderSettings(
                    enabled = borderObj["enabled"].bool() ?: false,
                    style = style,
                    export = borderObj["export"].bool() ?: true,
                    instagram = borderObj["instagram"].bool() ?: false,
                    width = borderObj["width"].number() ?: 0.03,
                    filmWidth = borderObj["filmWidth"].number() ?: 0.0,
                    line = borderObj["line"].number() ?: 0.004,
                    color = borderObj["color"].number()?.toInt() ?: 0xFFFFFF,
                    lineColor = borderObj["lineColor"].number()?.toInt() ?: 0x000000,
                )
            } else {
                BorderSettings()
            }

            return SavedSession(
                photoPath = photoPath,
                photoName = photoName,
                raw = obj["raw"].bool() ?: false,
                film = film,
                paper = paper,
                params = params,
                crop = crop,
                rotation = Crop.turns(obj["rotation"].number()?.toInt() ?: 0),
                flip = obj["flip"].bool() ?: false,
                border = border,
                matchEnabled = obj["matchEnabled"].bool() ?: false,
                matchOffset = obj["matchOffset"].number() ?: 0.0,
                repairs = obj["repairs"].toRepairs(),
                dodgeBurn = obj["dodgeBurn"].toDodgeBurn(),
            )
        }
    }
}
