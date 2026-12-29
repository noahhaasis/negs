package dev.negs.app.ui

import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.os.Build
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.nativeCanvas
import dev.negs.app.BorderLayout
import dev.negs.app.BorderSettings
import dev.negs.app.CropRect
import dev.negs.app.Crop
import dev.negs.app.CropSession
import dev.negs.app.CropSettings
import dev.negs.app.Pt
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sqrt

private val filtered = Paint(Paint.FILTER_BITMAP_FLAG or Paint.ANTI_ALIAS_FLAG)
private fun fill(rgb: Int) = Paint().apply { color = 0xFF000000.toInt() or rgb; style = Paint.Style.FILL }

// Exact linear-light post-crop vignette shader (AGSL, Android 13+ / API 33+),
// matching spektrafilm-io/vignette.rs and display_present.wgsl.
private const val VIGNETTE_AGSL = """
uniform shader src;
uniform float4 photoRect;
uniform float4 vig;

float decodeSrgb(float c) {
    return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
}
float encodeSrgb(float c) {
    float x = clamp(c, 0.0, 1.0);
    return x <= 0.0031308 ? x * 12.92 : 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}
half4 main(float2 coord) {
    half4 px = src.eval(coord);
    float2 uv = (coord - photoRect.xy) / max(photoRect.zw, float2(1.0));
    float nx = uv.x * 2.0 - 1.0;
    float ny = uv.y * 2.0 - 1.0;
    float amount = clamp(vig.x / 100.0, -1.0, 1.0);
    float mid = clamp(vig.y / 100.0, 0.0, 1.0);
    float rnd = clamp(vig.z / 100.0, -1.0, 1.0);
    float fth = clamp(vig.w / 100.0, 0.0, 1.0);
    float d;
    if (rnd >= 0.0) {
        float longS = max(photoRect.z, photoRect.w);
        float sx = 1.0 + (photoRect.z / longS - 1.0) * rnd;
        float sy = 1.0 + (photoRect.w / longS - 1.0) * rnd;
        float dx = nx * sx;
        float dy = ny * sy;
        d = sqrt(dx * dx + dy * dy) / sqrt(sx * sx + sy * sy);
    } else {
        float rt = -rnd;
        float p = 2.0 + 14.0 * rt * rt;
        float invP = 1.0 / p;
        float ax = abs(nx);
        float ay = abs(ny);
        d = (ax == 0.0 && ay == 0.0) ? 0.0 : pow(pow(ax, p) + pow(ay, p), invP) * pow(2.0, -invP);
    }
    float rMid = 0.25 + 0.71 * mid;
    float rIn = rMid * (1.0 - fth);
    float rOut = max(rMid + 0.75 * fth, rIn + 0.001);
    float mt = clamp((d - rIn) / (rOut - rIn), 0.0, 1.0);
    float mask = mt * mt * (3.0 - 2.0 * mt);
    float vt = clamp(abs(amount) * mask, 0.0, 1.0);
    float3 lin = float3(decodeSrgb(px.r), decodeSrgb(px.g), decodeSrgb(px.b));
    if (amount < 0.0) {
        lin *= pow(1.0 - vt, 2.4);
    } else {
        lin += (float3(1.0) - lin) * pow(vt, 2.4);
    }
    return half4(encodeSrgb(lin.r), encodeSrgb(lin.g), encodeSrgb(lin.b), px.a);
}
"""

private fun vignetteFallbackMask(w: Float, h: Float, vignette: FloatArray): Bitmap {
    val size = 64
    val pixels = IntArray(size * size)
    val amount = (vignette[0] / 100f).coerceIn(-1f, 1f)
    val mid = (vignette[1] / 100f).coerceIn(0f, 1f)
    val rnd = (vignette[2] / 100f).coerceIn(-1f, 1f)
    val fth = (vignette[3] / 100f).coerceIn(0f, 1f)
    val rMid = 0.25f + 0.71f * mid
    val rIn = rMid * (1f - fth)
    val rOut = max(rMid + 0.75f * fth, rIn + 0.001f)
    val invSpan = 1f / (rOut - rIn)
    val absA = abs(amount)
    val darken = amount < 0f
    val rgb = if (darken) 0x000000 else 0xFFFFFF
    var sx = 1f; var sy = 1f; var invNorm = 1f; var superP = 0f; var invP = 0f
    if (rnd >= 0f) {
        val longS = max(w, h).coerceAtLeast(1f)
        sx = 1f + (w / longS - 1f) * rnd
        sy = 1f + (h / longS - 1f) * rnd
        invNorm = 1f / hypot(sx.toDouble(), sy.toDouble()).toFloat()
    } else {
        val t = -rnd
        superP = 2f + 14f * t * t
        invP = 1f / superP
        invNorm = 2.0.pow(-invP.toDouble()).toFloat()
    }
    for (y in 0 until size) {
        val ny = ((y + 0.5f) / size) * 2f - 1f
        val yt = if (superP > 0f) abs(ny).toDouble().pow(superP.toDouble()).toFloat() else (ny * sy) * (ny * sy)
        for (x in 0 until size) {
            val nx = ((x + 0.5f) / size) * 2f - 1f
            val xt = if (superP > 0f) abs(nx).toDouble().pow(superP.toDouble()).toFloat() else (nx * sx) * (nx * sx)
            val sum = xt + yt
            val d = if (sum <= 0f) 0f else (if (superP > 0f) sum.toDouble().pow(invP.toDouble()).toFloat() else sqrt(sum)) * invNorm
            val mt = ((d - rIn) * invSpan).coerceIn(0f, 1f)
            val mask = mt * mt * (3f - 2f * mt)
            val t = (absA * mask).coerceIn(0f, 1f)
            // Match mid-grey linear-light attenuation/lift in sRGB alpha blend on API 29-32.
            val alpha = if (darken) {
                1f - (1f - t).toDouble().pow(2.4 / 2.2).toFloat()
            } else {
                t.toDouble().pow(2.4).toFloat()
            }
            pixels[y * size + x] = ((alpha * 255f).roundToInt().coerceIn(0, 255) shl 24) or rgb
        }
    }
    return Bitmap.createBitmap(pixels, size, size, Bitmap.Config.ARGB_8888)
}

/**
 * Rectangle (in canvas view pixels) occupied by the presented photograph
 * inside a container of size ([canvasWidth], [canvasHeight]), matching the
 * exact layout math of [drawPresented].
 */
fun presentedPhotoRect(
    canvasWidth: Float,
    canvasHeight: Float,
    out: Pair<Int, Int>,
    border: BorderSettings,
    textureSize: Pair<Int, Int>?,
): RectF {
    val (w, h) = out
    val layout = if (border.shown(w, h)) BorderLayout.of(border, w, h, textureSize) else null
    val cw = layout?.width ?: w
    val ch = layout?.height ?: h
    val fit = min(canvasWidth / cw, canvasHeight / ch)
    val left = (canvasWidth - cw * fit) / 2
    val top = (canvasHeight - ch * fit) / 2
    val x = layout?.x ?: 0
    val y = layout?.y ?: 0
    return RectF(left + x * fit, top + y * fit, left + (x + w) * fit, top + (y + h) * fit)
}

/**
 * The photograph as it exports (web/app.js showView, border.js paintUnder
 * and paintOver): the frame `bitmap` (the whole photograph, developed)
 * straightened, cropped and turned to the output's `out` size, inside its
 * border, fitted to the view. Rectangles follow border.rs to the pixel at
 * the output's size.
 */
fun DrawScope.drawPresented(
    bitmap: Bitmap, crop: CropSettings, rotation: Int, out: Pair<Int, Int>,
    border: BorderSettings, texture: Bitmap?,
    vignette: FloatArray? = null,
    flip: Boolean = false,
) {
    val (w, h) = out
    val layout = if (border.shown(w, h)) BorderLayout.of(border, w, h, texture?.let { it.width to it.height }) else null
    val cw = layout?.width ?: w
    val ch = layout?.height ?: h
    val fit = min(size.width / cw, size.height / ch)
    val left = (size.width - cw * fit) / 2
    val top = (size.height - ch * fit) / 2
    val canvas = drawContext.canvas.nativeCanvas
    fun rect(x: Int, y: Int, rw: Int, rh: Int) = RectF(left + x * fit, top + y * fit, left + (x + rw) * fit, top + (y + rh) * fit)
    if (layout != null) {
        canvas.drawRect(rect(0, 0, cw, ch), fill(layout.fill))
        layout.frame.let { canvas.drawRect(rect(it.x, it.y, it.width, it.height), fill(layout.mat)) }
        layout.line?.let { canvas.drawRect(rect(it.x, it.y, it.width, it.height), fill(layout.lineColor)) }
    }
    val photo = presentedPhotoRect(size.width, size.height, out, border, texture?.let { it.width to it.height })
    val (shown, matrix) = Crop.displayMatrix(crop, rotation, bitmap.width, bitmap.height, editing = false, flip = flip)
    matrix.postScale(photo.width() / shown.first, photo.height() / shown.second)
    matrix.postTranslate(photo.left, photo.top)
    canvas.save()
    canvas.clipRect(photo)
    val hasVignette = vignette != null && vignette.size == 4 && abs(vignette[0]) > 1e-6f
    if (hasVignette && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        val srcShader = BitmapShader(bitmap, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP).apply {
            setLocalMatrix(matrix)
        }
        val shader = RuntimeShader(VIGNETTE_AGSL).apply {
            setInputShader("src", srcShader)
            setFloatUniform("photoRect", photo.left, photo.top, photo.width(), photo.height())
            setFloatUniform("vig", vignette!![0], vignette[1], vignette[2], vignette[3])
        }
        val paint = Paint(Paint.FILTER_BITMAP_FLAG or Paint.ANTI_ALIAS_FLAG).apply {
            this.shader = shader
        }
        canvas.drawRect(photo, paint)
    } else {
        canvas.drawBitmap(bitmap, matrix, filtered)
        if (hasVignette) {
            val mask = vignetteFallbackMask(photo.width(), photo.height(), vignette!!)
            canvas.drawBitmap(mask, null, photo, filtered)
            mask.recycle()
        }
    }
    canvas.restore()
    val patch = layout?.patch
    if (patch != null && texture != null) {
        val r = rect(patch.rect.x, patch.rect.y, patch.rect.width, patch.rect.height)
        canvas.save()
        canvas.translate(r.left, r.top)
        var dw = r.width()
        var dh = r.height()
        // Turned: a quarter anticlockwise, as film35.rs's Renderer turns it.
        if (patch.turned) {
            canvas.translate(0f, r.height())
            canvas.rotate(-90f)
            dw = r.height(); dh = r.width()
        }
        if (patch.kind == 2) {
            canvas.drawBitmap(texture, null, RectF(0f, 0f, dw, dh), filtered)
        } else {
            // Nine patches: corners `pad` output pixels, edges and centre stretched.
            val tw = texture.width.toFloat()
            val th = texture.height.toFloat()
            val pad = patch.pad * fit
            val tp = (patch.pad / patch.scale).toFloat()
            val xs = listOf(floatArrayOf(0f, tp, 0f, pad), floatArrayOf(tp, tw - 2 * tp, pad, dw - 2 * pad), floatArrayOf(tw - tp, tp, dw - pad, pad))
            val ys = listOf(floatArrayOf(0f, tp, 0f, pad), floatArrayOf(tp, th - 2 * tp, pad, dh - 2 * pad), floatArrayOf(th - tp, tp, dh - pad, pad))
            for (x in xs) for (y in ys) {
                if (x[1] > 0 && y[1] > 0 && x[3] > 0 && y[3] > 0) {
                    val src = Rect(x[0].roundToInt(), y[0].roundToInt(), (x[0] + x[1]).roundToInt(), (y[0] + y[1]).roundToInt())
                    canvas.drawBitmap(texture, src, RectF(x[2], y[2], x[2] + x[3], y[2] + y[3]), filtered)
                }
            }
        }
        canvas.restore()
    }
}

/**
 * Where crop mode puts the whole photograph in a view: inside [area]
 * (view pixels), the turned photograph fitted. [scale] is view pixels per
 * photograph pixel, the session's frame.
 */
data class CropFrame(val left: Float, val top: Float, val width: Float, val height: Float, val scale: Double) {
    fun toView(p: Pt) = Pt(left + p.x * scale, top + p.y * scale)
    fun toView(r: CropRect) = CropRect(left + r.x * scale, top + r.y * scale, r.width * scale, r.height * scale)

    companion object {
        fun of(area: RectF, session: CropSession): CropFrame {
            val (pw, ph) = session.photo
            val fit = min(area.width() / pw, area.height() / ph)
            val w = (pw * fit).toFloat()
            val h = (ph * fit).toFloat()
            return CropFrame(area.left + (area.width() - w) / 2, area.top + (area.height() - h) / 2, w, h, fit)
        }
    }
}

/**
 * Crop mode (crop-editor.js refresh): the whole photograph straightened
 * and turned, darkened outside the crop, with the crop's frame, corners and
 * thirds while dragging (ninths while straightening).
 */
fun DrawScope.drawCropping(bitmap: Bitmap, session: CropSession, frame: CropFrame, density: Float) {
    val canvas = drawContext.canvas.nativeCanvas
    val settings = session.settings
    val (shown, matrix) = Crop.displayMatrix(settings, session.rotation, bitmap.width, bitmap.height, editing = true, flip = session.flip)
    matrix.postScale(frame.width / shown.first, frame.height / shown.second)
    matrix.postTranslate(frame.left, frame.top)
    canvas.drawBitmap(bitmap, matrix, filtered)

    val (pw, ph) = session.photo
    val polygon = CropRect(0.0, 0.0, pw, ph).corners.map { frame.toView(Crop.turn(it, session.displayAngle, Pt(pw / 2, ph / 2))) }
    val c = frame.toView(session.shown)
    val shade = Path().apply {
        fillType = Path.FillType.EVEN_ODD
        polygon.forEachIndexed { i, p -> if (i == 0) moveTo(p.x.toFloat(), p.y.toFloat()) else lineTo(p.x.toFloat(), p.y.toFloat()) }
        close()
        addRect(c.x.toFloat(), c.y.toFloat(), c.right.toFloat(), c.bottom.toFloat(), Path.Direction.CW)
    }
    canvas.drawPath(shade, Paint().apply { color = 0x8C000000.toInt() })
    val lines = if (session.intended != null) 9 else if (session.dragging) 3 else 0
    val thin = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0x80FFFFFF.toInt(); strokeWidth = 0.5f * density; style = Paint.Style.STROKE }
    for (i in 1 until lines) {
        val x = (c.x + c.width * i / lines).toFloat()
        val y = (c.y + c.height * i / lines).toFloat()
        canvas.drawLine(x, c.y.toFloat(), x, c.bottom.toFloat(), thin)
        canvas.drawLine(c.x.toFloat(), y, c.right.toFloat(), y, thin)
    }
    val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFFFFFFFF.toInt(); strokeWidth = density; style = Paint.Style.STROKE }
    canvas.drawRect(c.x.toFloat(), c.y.toFloat(), c.right.toFloat(), c.bottom.toFloat(), edge)
    val length = minOf(22 * density.toDouble(), c.width / 2, c.height / 2).toFloat()
    val corner = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFFFFFF.toInt(); strokeWidth = 3 * density; style = Paint.Style.STROKE
        setShadowLayer(3 * density, 0f, 0f, 0xFF000000.toInt())
    }
    for ((x, y, dx, dy) in listOf(
        listOf(c.x, c.y, 1.0, 1.0), listOf(c.right, c.y, -1.0, 1.0), listOf(c.x, c.bottom, 1.0, -1.0), listOf(c.right, c.bottom, -1.0, -1.0),
    )) {
        val path = Path().apply {
            moveTo((x + dx * length).toFloat(), y.toFloat())
            lineTo(x.toFloat(), y.toFloat())
            lineTo(x.toFloat(), (y + dy * length).toFloat())
        }
        canvas.drawPath(path, corner)
    }
}
