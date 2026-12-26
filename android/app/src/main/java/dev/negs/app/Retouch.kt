package dev.negs.app

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sin

// ---- Heal / Spot Removal (docs/heal.md) ------------------------------------

/** One candidate source offset returned by the engine's `heal_sources` command. */
data class HealCandidate(val dx: Double, val dy: Double, val misfit: Double)

/**
 * One dust/hair repair in unrotated, uncropped photo fractions (`0..1`).
 * Matches `spektrafilm_core::heal::Repair` and `.negs` sidecar `repairs[]`.
 */
data class Repair(
    val points: List<Pair<Double, Double>>,
    val radius: Double,
    val sourceDx: Double,
    val sourceDy: Double,
    val candidates: List<HealCandidate> = emptyList(),
    val candidateIndex: Int = 0,
    /** Whether embedded lens corrections were enabled when this repair was placed. */
    val lens: Boolean = false,
) {
    fun toEngineJson(): JsonObject = buildJsonObject {
        put("points", buildJsonArray {
            points.forEach { (x, y) ->
                add(buildJsonArray {
                    add(JsonPrimitive(x))
                    add(JsonPrimitive(y))
                })
            }
        })
        put("radius", radius.coerceIn(MIN_RADIUS, MAX_RADIUS))
        put("source", buildJsonArray {
            add(JsonPrimitive(sourceDx))
            add(JsonPrimitive(sourceDy))
        })
    }

    fun toSidecarJson(): JsonObject = buildJsonObject {
        put("points", toEngineJson()["points"]!!)
        put("radius", radius.coerceIn(MIN_RADIUS, MAX_RADIUS))
        put("source", toEngineJson()["source"]!!)
        if (lens) put("lens", true)
    }

    fun cycleSource(): Repair {
        if (candidates.size < 2) return this
        val next = (candidateIndex + 1) % candidates.size
        val c = candidates[next]
        return copy(sourceDx = c.dx, sourceDy = c.dy, candidateIndex = next)
    }

    companion object {
        const val MIN_RADIUS = 0.001
        const val MAX_RADIUS = 0.1
        const val MAX_POINTS = 2000

        fun fromJson(obj: JsonObject): Repair? {
            val pts = (obj["points"] as? JsonArray)?.mapNotNull { el ->
                val pair = el as? JsonArray ?: return@mapNotNull null
                if (pair.size < 2) return@mapNotNull null
                val x = pair[0].number() ?: return@mapNotNull null
                val y = pair[1].number() ?: return@mapNotNull null
                if (!x.isFinite() || !y.isFinite()) return@mapNotNull null
                x.coerceIn(-0.5, 1.5) to y.coerceIn(-0.5, 1.5)
            }?.take(MAX_POINTS).orEmpty()
            if (pts.isEmpty()) return null
            val radius = (obj["radius"].number() ?: return null).takeIf { it.isFinite() && it > 0.0 }?.coerceIn(MIN_RADIUS, MAX_RADIUS) ?: return null
            val src = obj["source"] as? JsonArray
            val dx = src?.getOrNull(0)?.number()?.takeIf { it.isFinite() } ?: 0.0
            val dy = src?.getOrNull(1)?.number()?.takeIf { it.isFinite() } ?: 0.0
            val lens = obj["lens"].bool() ?: false
            return Repair(pts, radius, dx, dy, lens = lens)
        }

        fun parseCandidates(answer: JsonObject): List<HealCandidate> {
            val arr = answer["sources"] as? JsonArray ?: return emptyList()
            return arr.mapNotNull { el ->
                val o = el as? JsonObject ?: return@mapNotNull null
                val src = o["source"] as? JsonArray ?: return@mapNotNull null
                if (src.size < 2) return@mapNotNull null
                val dx = src[0].number() ?: return@mapNotNull null
                val dy = src[1].number() ?: return@mapNotNull null
                val misfit = o["misfit"].number() ?: 0.0
                if (!dx.isFinite() || !dy.isFinite()) return@mapNotNull null
                HealCandidate(dx, dy, misfit)
            }
        }
    }
}

// ---- Dodge & Burn (docs/dodge-burn.md) -------------------------------------

enum class DodgeBurnLight(val id: String, val label: String, val defaultStops: Double) {
    Dodge("dodge", "Dodge", -0.5),
    Burn("burn", "Burn", 0.5),
}

enum class DodgeBurnKind(val id: String, val label: String) {
    Brush("brush", "Brush"),
    Gradient("gradient", "Gradient"),
    Ellipse("ellipse", "Ellipse"),
}

data class BrushStroke(
    val points: List<Pair<Double, Double>>,
    val radius: Double,
    val softness: Double = 0.85,
    val erase: Boolean = false,
) {
    fun toJson(): JsonObject = buildJsonObject {
        put("points", buildJsonArray {
            points.forEach { (x, y) ->
                add(buildJsonArray {
                    add(JsonPrimitive(x))
                    add(JsonPrimitive(y))
                })
            }
        })
        put("radius", radius.coerceIn(MIN_RADIUS, MAX_RADIUS))
        put("softness", softness.coerceIn(0.0, 1.0))
        if (erase) put("erase", true)
    }

    companion object {
        const val MIN_RADIUS = 0.005
        const val MAX_RADIUS = 0.25

        fun fromJson(obj: JsonObject): BrushStroke? {
            val pts = (obj["points"] as? JsonArray)?.mapNotNull { el ->
                val pair = el as? JsonArray ?: return@mapNotNull null
                if (pair.size < 2) return@mapNotNull null
                val x = pair[0].number() ?: return@mapNotNull null
                val y = pair[1].number() ?: return@mapNotNull null
                if (!x.isFinite() || !y.isFinite()) return@mapNotNull null
                x.coerceIn(-0.5, 1.5) to y.coerceIn(-0.5, 1.5)
            }?.take(Repair.MAX_POINTS).orEmpty()
            if (pts.isEmpty()) return null
            val radius = (obj["radius"].number() ?: return null).coerceIn(MIN_RADIUS, MAX_RADIUS)
            val softness = (obj["softness"].number() ?: 0.85).coerceIn(0.0, 1.0)
            val erase = obj["erase"].bool() ?: false
            return BrushStroke(pts, radius, softness, erase)
        }
    }
}

sealed interface DodgeBurnShape {
    val kind: DodgeBurnKind
    fun toJson(): JsonObject

    data class Brush(val strokes: List<BrushStroke>) : DodgeBurnShape {
        override val kind: DodgeBurnKind get() = DodgeBurnKind.Brush
        override fun toJson(): JsonObject = buildJsonObject {
            put("kind", "brush")
            put("strokes", buildJsonArray { strokes.forEach { add(it.toJson()) } })
        }
    }

    data class Gradient(
        val full: Pair<Double, Double>,
        val none: Pair<Double, Double>,
    ) : DodgeBurnShape {
        override val kind: DodgeBurnKind get() = DodgeBurnKind.Gradient
        override fun toJson(): JsonObject = buildJsonObject {
            put("kind", "gradient")
            put("full", buildJsonArray { add(JsonPrimitive(full.first)); add(JsonPrimitive(full.second)) })
            put("none", buildJsonArray { add(JsonPrimitive(none.first)); add(JsonPrimitive(none.second)) })
        }
    }

    data class Ellipse(
        val centre: Pair<Double, Double>,
        val radii: Pair<Double, Double>,
        val angleDeg: Double = 0.0,
        val softness: Double = 0.6,
        val outside: Boolean = false,
    ) : DodgeBurnShape {
        override val kind: DodgeBurnKind get() = DodgeBurnKind.Ellipse
        override fun toJson(): JsonObject = buildJsonObject {
            put("kind", "ellipse")
            put("centre", buildJsonArray { add(JsonPrimitive(centre.first)); add(JsonPrimitive(centre.second)) })
            put("radii", buildJsonArray {
                add(JsonPrimitive(radii.first.coerceIn(0.01, 2.0)))
                add(JsonPrimitive(radii.second.coerceIn(0.01, 2.0)))
            })
            put("angle", angleDeg)
            put("softness", softness.coerceIn(0.0, 1.0))
            if (outside) put("outside", true)
        }
    }

    companion object {
        fun fromJson(obj: JsonObject): DodgeBurnShape? = when (obj["kind"].text()) {
            "brush" -> {
                val strokes = (obj["strokes"] as? JsonArray)?.mapNotNull {
                    (it as? JsonObject)?.let(BrushStroke::fromJson)
                }.orEmpty()
                if (strokes.isEmpty()) null else Brush(strokes)
            }
            "gradient" -> {
                val full = (obj["full"] as? JsonArray)?.let { pairOf(it) } ?: return null
                val none = (obj["none"] as? JsonArray)?.let { pairOf(it) } ?: return null
                Gradient(full, none)
            }
            "ellipse" -> {
                val centre = (obj["centre"] as? JsonArray)?.let { pairOf(it) } ?: return null
                val radii = (obj["radii"] as? JsonArray)?.let { pairOf(it) } ?: return null
                val angle = obj["angle"].number() ?: 0.0
                val softness = (obj["softness"].number() ?: 0.6).coerceIn(0.0, 1.0)
                val outside = obj["outside"].bool() ?: false
                Ellipse(centre, radii, angle, softness, outside)
            }
            else -> null
        }

        private fun pairOf(arr: JsonArray): Pair<Double, Double>? {
            if (arr.size < 2) return null
            val a = arr[0].number() ?: return null
            val b = arr[1].number() ?: return null
            return if (a.isFinite() && b.isFinite()) a to b else null
        }
    }
}

/** One dodge/burn adjustment matching `spektrafilm_core::dodge_burn::Adjustment`. */
data class DodgeBurnAdjustment(
    val stops: Double,
    val on: Boolean = true,
    val acts: String = "print",
    val edges: Boolean = false,
    val shape: DodgeBurnShape,
) {
    val label: String
        get() = if (stops < 0) "Dodge" else "Burn"

    fun toJson(): JsonObject = buildJsonObject {
        put("stops", stops.coerceIn(MIN_STOPS, MAX_STOPS))
        put("on", on)
        put("acts", acts)
        if (edges && shape is DodgeBurnShape.Brush) put("edges", true)
        put("shape", shape.toJson())
    }

    companion object {
        const val MIN_STOPS = -2.0
        const val MAX_STOPS = 2.0

        fun fromJson(obj: JsonObject): DodgeBurnAdjustment? {
            val stops = obj["stops"].number()?.takeIf { it.isFinite() }?.coerceIn(MIN_STOPS, MAX_STOPS) ?: return null
            val on = obj["on"].bool() ?: true
            val acts = obj["acts"].text() ?: "print"
            val edges = obj["edges"].bool() ?: false
            val shape = (obj["shape"] as? JsonObject)?.let(DodgeBurnShape::fromJson) ?: return null
            return DodgeBurnAdjustment(stops, on, acts, edges, shape)
        }
    }
}

enum class RetouchTool { Heal, DodgeBurn }

/**
 * Single canonical fitted-photo rectangle shared by `drawPresented` and
 * `RetouchOverlay` (zero duplicated layout math). Coordinates are in view
 * pixels; [toShown] and [toScreen] map normalized `(0..1)` coordinates of the
 * cropped, flipped, rotated photo directly to/from pointer/canvas space.
 */
data class PresentedBounds(
    val left: Double,
    val top: Double,
    val width: Double,
    val height: Double,
    val fit: Double,
    val canvasLeft: Double,
    val canvasTop: Double,
    val canvasWidth: Double,
    val canvasHeight: Double,
) {
    fun contains(sx: Double, sy: Double): Boolean =
        sx >= left && sx <= left + width && sy >= top && sy <= top + height

    fun toShown(sx: Double, sy: Double, clamp: Boolean = true): Pair<Double, Double> {
        val u = if (width > 1e-9) (sx - left) / width else 0.5
        val v = if (height > 1e-9) (sy - top) / height else 0.5
        return if (clamp) u.coerceIn(0.0, 1.0) to v.coerceIn(0.0, 1.0) else u to v
    }

    fun toScreen(u: Double, v: Double): Pair<Double, Double> =
        (left + u * width) to (top + v * height)

    companion object {
        /**
         * Computes the photo rect inside a `[viewW] × [viewH]` viewport,
         * optionally framed inside a border canvas (`[borderW] × [borderH]` with
         * photo at `([borderX], [borderY])`) and transformed by Compose's
         * center-pivoted `graphicsLayer(scale = zoom, translation = pan)`.
         */
        fun compute(
            viewW: Double,
            viewH: Double,
            photoW: Double,
            photoH: Double,
            borderW: Double = photoW,
            borderH: Double = photoH,
            borderX: Double = 0.0,
            borderY: Double = 0.0,
            zoom: Double = 1.0,
            panX: Double = 0.0,
            panY: Double = 0.0,
        ): PresentedBounds {
            val cw = borderW.coerceAtLeast(1.0)
            val ch = borderH.coerceAtLeast(1.0)
            val baseFit = min(viewW / cw, viewH / ch)
            val baseLeft = (viewW - cw * baseFit) / 2.0
            val baseTop = (viewH - ch * baseFit) / 2.0
            val cx = viewW / 2.0
            val cy = viewH / 2.0
            val s = zoom.coerceAtLeast(1.0)
            fun tx(x: Double) = cx + (x - cx) * s + panX
            fun ty(y: Double) = cy + (y - cy) * s + panY
            val pLeft = tx(baseLeft + borderX * baseFit)
            val pTop = ty(baseTop + borderY * baseFit)
            val cLeft = tx(baseLeft)
            val cTop = ty(baseTop)
            return PresentedBounds(
                left = pLeft,
                top = pTop,
                width = (photoW * baseFit * s).coerceAtLeast(1.0),
                height = (photoH * baseFit * s).coerceAtLeast(1.0),
                fit = baseFit * s,
                canvasLeft = cLeft,
                canvasTop = cTop,
                canvasWidth = (cw * baseFit * s).coerceAtLeast(1.0),
                canvasHeight = (ch * baseFit * s).coerceAtLeast(1.0),
            )
        }
    }
}

/** Shared stroke thinning and coordinate conversion between displayed view and unrotated photo. */
object RetouchMath {
    /** Thin a dense touch stroke while keeping start, end and points spaced by at least [minDist]. */
    fun thinPoints(
        points: List<Pair<Double, Double>>,
        minDist: Double = 0.004,
        maxPoints: Int = Repair.MAX_POINTS,
    ): List<Pair<Double, Double>> {
        if (points.size <= 2) return points
        val out = ArrayList<Pair<Double, Double>>(min(points.size, maxPoints))
        out.add(points.first())
        for (i in 1 until points.lastIndex) {
            val prev = out.last()
            val cur = points[i]
            if (hypot(cur.first - prev.first, cur.second - prev.second) >= minDist) {
                out.add(cur)
                if (out.size >= maxPoints - 1) break
            }
        }
        out.add(points.last())
        return out
    }

    /**
     * Map normalized coordinates `(u, v)` on the displayed (cropped, flipped, rotated) photo
     * back into unrotated, uncropped photo fractions `(px, py)` in `0..1`.
     */
    fun shownToPhoto(
        u: Double,
        v: Double,
        crop: CropSettings,
        rotation: Int,
        flip: Boolean,
    ): Pair<Double, Double> {
        // 1. Undo clockwise quarter turns.
        val t = Crop.turns(rotation)
        var (x, y) = when (t) {
            1 -> v to (1.0 - u)
            2 -> (1.0 - u) to (1.0 - v)
            3 -> (1.0 - v) to u
            else -> u to v
        }
        // 2. Undo horizontal flip.
        if (flip) x = 1.0 - x
        // 3. Map from crop rectangle to unrotated photo frame.
        val cx = crop.x + crop.width * 0.5
        val cy = crop.y + crop.height * 0.5
        var dx = (x - 0.5) * crop.width
        var dy = (y - 0.5) * crop.height
        if (kotlin.math.abs(crop.angle) > 1e-6) {
            val rad = -crop.angle * PI / 180.0
            val c = cos(rad)
            val s = sin(rad)
            val rx = dx * c - dy * s
            val ry = dx * s + dy * c
            dx = rx
            dy = ry
        }
        return (cx + dx).coerceIn(0.0, 1.0) to (cy + dy).coerceIn(0.0, 1.0)
    }

    /**
     * Map unrotated, uncropped photo fractions `(px, py)` into normalized `(u, v)` coordinates
     * on the displayed (cropped, flipped, rotated) photo for overlay drawing.
     */
    fun photoToShown(
        px: Double,
        py: Double,
        crop: CropSettings,
        rotation: Int,
        flip: Boolean,
    ): Pair<Double, Double> {
        val cx = crop.x + crop.width * 0.5
        val cy = crop.y + crop.height * 0.5
        var dx = px - cx
        var dy = py - cy
        if (kotlin.math.abs(crop.angle) > 1e-6) {
            val rad = crop.angle * PI / 180.0
            val c = cos(rad)
            val s = sin(rad)
            val rx = dx * c - dy * s
            val ry = dx * s + dy * c
            dx = rx
            dy = ry
        }
        var x = if (crop.width > 1e-9) dx / crop.width + 0.5 else 0.5
        var y = if (crop.height > 1e-9) dy / crop.height + 0.5 else 0.5
        if (flip) x = 1.0 - x
        return when (Crop.turns(rotation)) {
            1 -> (1.0 - y) to x
            2 -> (1.0 - x) to (1.0 - y)
            3 -> y to (1.0 - x)
            else -> x to y
        }
    }

    /** Convert engine `dodge_burn_mask` raw little-endian f32 stops buffer into ARGB overlay pixels. */
    fun stopsMaskToArgb(bytes: ByteArray, width: Int, height: Int): IntArray {
        val count = width * height
        val out = IntArray(count)
        if (bytes.size < count * 4) return out
        val buf = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asFloatBuffer()
        for (i in 0 until count) {
            val stops = buf.get(i)
            val strength = (kotlin.math.abs(stops) / 2.0f).coerceIn(0f, 1f)
            if (strength < 0.01f) continue
            val alpha = (strength * 150f).roundToInt().coerceIn(0, 180)
            // Burning = warm red, dodging = cool blue (desktop convention, docs/dodge-burn.md).
            out[i] = if (stops >= 0f) {
                (alpha shl 24) or (0xE5 shl 16) or (0x53 shl 8) or 0x4B
            } else {
                (alpha shl 24) or (0x4A shl 16) or (0x90 shl 8) or 0xE2
            }
        }
        return out
    }
}

@JvmName("repairsToEngineJsonArray")
fun List<Repair>.toEngineJsonArray(): JsonArray = buildJsonArray { forEach { add(it.toEngineJson()) } }
@JvmName("dodgeBurnToEngineJsonArray")
fun List<DodgeBurnAdjustment>.toEngineJsonArray(): JsonArray = buildJsonArray { forEach { add(it.toJson()) } }

fun JsonElement?.toRepairs(): List<Repair> = (this as? JsonArray)?.mapNotNull { (it as? JsonObject)?.let(Repair::fromJson) }.orEmpty()
fun JsonElement?.toDodgeBurn(): List<DodgeBurnAdjustment> = (this as? JsonArray)?.mapNotNull { (it as? JsonObject)?.let(DodgeBurnAdjustment::fromJson) }.orEmpty()
