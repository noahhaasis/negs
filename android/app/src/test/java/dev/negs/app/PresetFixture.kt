package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject

/** The engine's catalog, trimmed (../../../preset-fixture.py writes it). */
object PresetFixture {
    private val file = Json.parseToJsonElement(javaClass.getResource("/preset_catalog.json")!!.readText()).jsonObject
    val catalog = Catalog.parse(file)

    fun edit(film: String = "kodak_portra_400", paper: String = "kodak_portra_endura", vararg changes: Pair<String, JsonElement>) =
        Edit(film, paper, changes.fold(catalog.defaults) { params, (path, value) -> params.with(path, value) })

    fun edit(vararg changes: Pair<String, JsonElement>) = edit("kodak_portra_400", "kodak_portra_endura", *changes)

    /** What the engine saves of each change on some photographs (`saves`). */
    val saves = file["saves"]!!.jsonObject

    /** [film] as a preset of the defaults leaves it: the engine's own answer. */
    fun applied(film: String, paper: String) = Edit(film, paper, file["applied"]!!.jsonObject[film] as JsonObject)
}
