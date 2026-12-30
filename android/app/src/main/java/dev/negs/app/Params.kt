package dev.negs.app

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlin.math.abs
import kotlin.math.max

/**
 * RuntimeParams as the engine's JSON, edited by dotted paths as the web app
 * does (`film_render.grain.active`, `scanner.unsharp_mask.1`): numbers after
 * a dot index arrays.
 */
fun JsonElement?.at(path: String): JsonElement? =
    path.split('.').fold(this) { node, key ->
        when (node) {
            is JsonObject -> node[key]
            is JsonArray -> key.toIntOrNull()?.let { node.getOrNull(it) }
            else -> null
        }
    }?.takeUnless { it is JsonNull }

fun JsonObject.with(path: String, value: JsonElement): JsonObject = set(this, path.split('.'), value) as JsonObject

private fun set(node: JsonElement?, keys: List<String>, value: JsonElement): JsonElement {
    if (keys.isEmpty()) return value
    val key = keys.first()
    val rest = keys.drop(1)
    return when {
        node is JsonArray && key.toIntOrNull() != null -> {
            val index = key.toInt()
            JsonArray(node.mapIndexed { i, child -> if (i == index) set(child, rest, value) else child })
        }
        else -> {
            val map = (node as? JsonObject)?.toMutableMap() ?: mutableMapOf()
            map[key] = set(map[key], rest, value)
            JsonObject(map)
        }
    }
}

/** Lens corrections for a RAW: on for each newly opened photograph and after Reset. */
const val LENS_CORRECTION = "io.lens_correction.enabled"
/** Whether they may come from the lens database, where the camera recorded none. */
const val LENS_DATABASE = "io.lens_correction.database"

fun JsonObject.withLensCorrection(on: Boolean): JsonObject {
    val params = with(LENS_CORRECTION, on.json())
    return if (on) params.with(LENS_DATABASE, true.json()) else params
}

/**
 * A saved edit's params, with the defaults for what it lacks. One from before
 * lens corrections was developed without them, so they stay off.
 */
fun restoredParams(defaults: JsonObject, saved: JsonObject): JsonObject {
    val params = merged(defaults, saved)
    return if (saved.at(LENS_DATABASE) == null) params.withLensCorrection(false) else params
}

private fun merged(defaults: JsonObject, saved: JsonObject): JsonObject {
    val merged = defaults.toMutableMap()
    for ((k, v) in saved) {
        val def = defaults[k]
        merged[k] = if (def is JsonObject && v is JsonObject) merged(def, v) else v
    }
    return JsonObject(merged)
}

fun JsonElement?.number(): Double? = (this as? JsonPrimitive)?.takeUnless { it.isString }?.doubleOrNull
fun JsonElement?.bool(): Boolean? = (this as? JsonPrimitive)?.booleanOrNull
fun JsonElement?.text(): String? = (this as? JsonPrimitive)?.takeIf { it.isString }?.content

/**
 * Whole floating-point numbers serialize without a fraction (like macOS
 * JSONEncoder, web JSON.stringify and desktop `json::num`), so integer
 * RuntimeParams fields such as `film_render.halation.halation_n_bounces`
 * accept them.
 */
fun Number.json(): JsonPrimitive {
    if (this is Double || this is Float) {
        val v = toDouble()
        if (v.isFinite() && v % 1.0 == 0.0 && abs(v) < 9.0e15) return JsonPrimitive(v.toLong())
    }
    return JsonPrimitive(this)
}
fun Boolean.json() = JsonPrimitive(this)
fun String.json() = JsonPrimitive(this)

/** Rust defaults arrive as widened f32 values; slider edits are decimal. */
fun near(a: Double, b: Double) = abs(a - b) <= 1e-6 * max(1.0, abs(b))

fun sameValue(a: JsonElement?, b: JsonElement?): Boolean {
    val x = a.number()
    val y = b.number()
    if (x != null && y != null) return near(x, y)
    return (a ?: JsonNull) == (b ?: JsonNull)
}

fun JsonElement?.numbers(): List<Double> = (this as? JsonArray)?.mapNotNull { it.number() } ?: emptyList()

fun List<Double>.json() = JsonArray(map { it.json() })

fun JsonElement.primitiveText(): String = (this as? JsonPrimitive)?.content ?: toString()

@Suppress("unused")
private fun JsonElement.debug() = jsonPrimitive.content
